//! 自己繪製的對話框：配色與取色器一致，用來錄製快捷鍵與顯示提示。

use super::{canvas::{Canvas, Theme}, icon, keys::{key_label, mod_labels, Combo}};
use crate::{lang::{self, Lang}, win::{held, wide, Window}};
use std::{cell::RefCell, mem, ptr};
use windows_sys::Win32::{
    Foundation::*, Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::WM_MOUSELEAVE, HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const PAD: i32 = 18;
const MODS: [(u32, &str); 4] = [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Close, Mod(u32), Ok, Cancel, Clear }

type Check = Box<dyn Fn(&str) -> Result<(), String>>;

/// 中文以外的句子比較長：視窗寬一點，下面的提示可以寫兩行。
fn width() -> i32 {
    if lines() == 1 { 340 } else { 410 }
}
fn lines() -> i32 {
    if matches!(lang::now(), Lang::Hans | Lang::Hant) { 1 } else { 2 }
}

pub struct Dialog {
    title: String,
    /// 提示框的內文；錄製快捷鍵時為 None
    body: Option<String>,
    combo: Combo,
    /// 原本就有快捷鍵，可以清除
    old: bool,
    /// 錄的是按鈕要代按的鍵：單獨一個字母也可以，但不能兩個鍵一起
    single: bool,
    /// 正按著的普通鍵，用來認出「兩個鍵一起按」
    pressed: Vec<u32>,
    /// 正按著的修飾鍵；放開前還沒按其他鍵時，畫面先顯示它們
    held: u32,
    /// 用按鈕點亮的修飾鍵；一直算數，直到再點一次
    latched: u32,
    recorded: bool,
    error: String,
    check: Check,
    hover: Option<Hit>,
    down: Option<Hit>,
    dark: bool,
    dpi: i32,
    body_h: i32,
    done: Option<bool>,
}

impl Dialog {
    pub fn hotkey(title: &str, combo: Combo, dark: bool, check: Check) -> Self {
        Self { title: title.into(), body: None, combo, old: combo.key != 0, single: false, pressed: vec![], held: 0, latched: 0, recorded: false, error: String::new(), check, hover: None, down: None, dark, dpi: 96, body_h: 0, done: None }
    }

    pub fn message(text: &str, dark: bool) -> Self {
        Self { body: Some(text.into()), ..Self::hotkey(tr!("Halo 提示"), Combo::default(), dark, Box::new(|_| Ok(()))) }
    }

    /// 錄製快捷欄按鈕要代按的鍵。
    pub fn button(dark: bool, check: Check) -> Self {
        Self { single: true, ..Self::hotkey(tr!("录制按键"), Combo::default(), dark, check) }
    }

    fn hint(&self) -> &'static str {
        if self.single { tr!("按下这个按钮要代替的键，例如 Ctrl+Z 或 B") } else { tr!("直接按下组合键，也可以同时按住两个普通键") }
    }

    fn height(&self) -> i32 {
        if self.body.is_some() { 48 + self.body_h + 20 + 32 + PAD } else { 246 + 16 * lines() }
    }

    fn areas(&self) -> Vec<(Hit, [i32; 4])> {
        let w = width();
        let y = self.height() - PAD - 32;
        let mut a = vec![(Hit::Close, [w - 40, 6, 32, 28]), (Hit::Ok, [w - PAD - 88, y, 88, 32])];
        if self.body.is_none() {
            a.push((Hit::Cancel, [w - PAD - 88 * 2 - 8, y, 88, 32]));
            if self.old {
                a.push((Hit::Clear, [PAD, y, 80, 32]));
            }
            let w = (w - 2 * PAD - 3 * 8) / 4;
            a.extend(MODS.iter().enumerate().map(|(i, m)| (Hit::Mod(m.0), [PAD + i as i32 * (w + 8), 146, w, 30])));
        }
        a
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x * 96 / self.dpi, y * 96 / self.dpi);
        self.areas().into_iter().find(|(_, [l, t, w, h])| (*l..l + w).contains(&x) && (*t..t + h).contains(&y)).map(|a| a.0)
    }

    fn ready(&self) -> bool {
        self.body.is_some() || self.combo.usable() || self.single && self.combo.key != 0
    }

    pub fn press(&mut self, h: Hit) {
        match h {
            Hit::Close | Hit::Cancel => self.done = Some(false),
            Hit::Mod(m) => {
                self.combo.mods ^= m;
                self.latched = self.latched & !m | self.combo.mods & m;
                self.error.clear();
            }
            Hit::Ok if self.body.is_some() => self.done = Some(true),
            Hit::Ok if self.ready() => match (self.check)(&self.combo.to_text()) {
                Ok(()) => self.done = Some(true),
                Err(e) => self.error = e,
            },
            Hit::Ok => {}
            // 空白表示不要快捷鍵
            Hit::Clear => match (self.check)("") {
                Ok(()) => self.done = Some(true),
                Err(e) => self.error = e,
            },
        }
    }

    pub fn key(&mut self, vk: u32, held: u32, down: bool) {
        let repeat = self.pressed.contains(&vk);
        self.pressed.retain(|k| *k != vk);
        if held == 0 {
            self.recorded = false;
        }
        self.held = held;
        let modifier = matches!(vk as u16, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN);
        if !down || modifier {
            return;
        }
        match vk as u16 {
            VK_ESCAPE => return self.press(Hit::Cancel),
            VK_RETURN if held == 0 => return self.press(Hit::Ok),
            VK_F4 if held == MOD_ALT => return self.press(Hit::Cancel),
            _ if self.body.is_some() => return,
            _ => {}
        }
        if key_label(vk).is_some() {
            self.pressed.push(vk);
            if repeat {
                return;
            }
            let mods = held | self.latched;
            self.combo = match self.pressed[..] {
                // 前一個鍵還沒放開：兩個鍵一起按
                [first, _] if !self.single => Combo { mods, key: first, also: vk },
                _ => Combo::new(mods, vk),
            };
            self.recorded = true;
            self.error.clear();
        } else {
            self.error = tr!("这个键不能用作快捷键，请换一个").into();
        }
    }

    /// 欄位裡要顯示的鍵帽，以及是否還在等主按鍵。
    fn caps(&self) -> (Vec<&'static str>, bool) {
        if self.held != 0 && !self.recorded {
            return (mod_labels(self.held | self.latched), true);
        }
        (self.combo.labels(), self.combo.key == 0)
    }

    fn status(&self) -> (&str, bool) {
        if !self.error.is_empty() {
            (&self.error, true)
        } else if self.combo.key != 0 && !self.ready() {
            (tr!("单独一个键会影响打字，请加 Ctrl 或同时按两个键"), true)
        } else {
            (tr!("Win 键请用上面的按钮选择"), false)
        }
    }

    fn paint(&self, c: &mut Canvas) {
        let (t, w) = (Theme::of(self.dark), width());
        let g = |v: u8| [v; 3];
        c.fill(g(t.bg));
        c.ring(PAD, 12, 16);
        c.text(&self.title, [PAD + 24, 0, w - 90, 40], 14, true, g(t.strong), DT_LEFT);
        for (hit, r) in self.areas() {
            let hot = self.hover == Some(hit);
            let sunk = hot && self.down == Some(hit);
            match hit {
                Hit::Close => {
                    if hot {
                        c.rounded(r, 5, g(if sunk { t.raised } else { t.hover }), None);
                    }
                    c.cross(r, g(if hot { t.strong } else { t.muted }));
                }
                Hit::Mod(m) => {
                    let on = self.combo.mods & m != 0;
                    let fill = if on { t.on } else if hot { t.hover } else { t.raised };
                    c.rounded(r, 6, g(fill), on.then_some(g(t.muted)));
                    let label = MODS.iter().find(|x| x.0 == m).unwrap().1;
                    c.text(label, r, 13, false, g(if on { t.strong } else { t.text }), DT_CENTER);
                }
                Hit::Ok => {
                    let (fill, ink) = match (self.ready(), self.dark) {
                        (false, _) => (t.raised, t.muted),
                        (_, true) => (if sunk { 190 } else if hot { 244 } else { 222 }, 20),
                        (_, false) => (if sunk { 80 } else if hot { 28 } else { 52 }, 250),
                    };
                    c.rounded(r, 6, g(fill), None);
                    c.text(tr!("确定"), r, 14, true, g(ink), DT_CENTER);
                }
                Hit::Cancel | Hit::Clear => {
                    c.rounded(r, 6, g(if hot && !sunk { t.hover } else { t.raised }), None);
                    c.text(if hit == Hit::Clear { tr!("清除") } else { tr!("取消") }, r, 14, false, g(t.text), DT_CENTER);
                }
            }
        }
        if let Some(b) = &self.body {
            c.paragraph(b, [PAD, 48, w - 2 * PAD, self.body_h], 14, g(t.text));
            return;
        }
        c.text(self.hint(), [PAD, 44, w - 2 * PAD, 22], 14 - lines(), false, g(t.muted), DT_LEFT);
        let field = [PAD, 74, w - 2 * PAD, 62];
        c.rounded(field, 8, g(t.deep), Some(g(if self.held != 0 { t.muted } else { t.edge })));
        let (caps, waiting) = self.caps();
        if caps.is_empty() {
            c.text(tr!("等待按键…"), field, 14, false, g(t.muted), DT_CENTER);
        } else {
            let measure = |size: i32, pad: i32, gap: i32| {
                let widths: Vec<i32> = caps.iter().map(|s| (c.width(s, size) + pad).max(size * 2 + 4)).collect();
                let total = widths.iter().sum::<i32>() + gap * (caps.len() as i32 - 1 + waiting as i32) + if waiting { 14 } else { 0 };
                (size, gap, widths, total)
            };
            // 鍵太多時縮小一號
            let mut m = measure(15, 22, 18);
            if m.3 > field[2] - 16 {
                m = measure(12, 12, 12);
            }
            let (size, gap, widths, total) = m;
            debug_assert!(total <= field[2] - 8, "鍵帽超出欄位：{total}");
            let mut x = (w - total) / 2;
            for (i, (s, w)) in caps.iter().zip(&widths).enumerate() {
                if i > 0 {
                    c.text("+", [x - gap, 74, gap, 62], 14, false, g(t.muted), DT_CENTER);
                }
                // 下緣較深，看起來像鍵帽
                c.rounded([x, 89, *w, 34], 6, g(t.edge), None);
                c.rounded([x, 88, *w, 32], 6, g(t.raised), Some(g(t.edge)));
                c.text(s, [x, 88, *w, 32], size, true, g(t.strong), DT_CENTER);
                x += w + gap;
            }
            if waiting {
                c.text("+", [x - gap, 74, gap, 62], 14, false, g(t.muted), DT_CENTER);
                c.text("…", [x, 74, 14, 62], 14, false, g(t.muted), DT_CENTER);
            }
        }
        let (s, bad) = self.status();
        c.paragraph(s, [PAD, 185, w - 2 * PAD, 18 * lines()], 12, if bad { t.warn } else { g(t.muted) });
    }
}

thread_local!(static OPEN: RefCell<Option<(HWND, Dialog)>> = const { RefCell::new(None) });

fn with<T>(f: impl FnOnce(&mut Dialog) -> T) -> Option<T> {
    OPEN.with(|o| o.try_borrow_mut().ok()?.as_mut().map(|d| f(&mut d.1)))
}

/// 已經有對話框開著時把它叫到前面。
pub fn focus_open() -> bool {
    let h = OPEN.with(|o| o.try_borrow().ok()?.as_ref().map(|d| d.0));
    if let Some(h) = h {
        unsafe { SetForegroundWindow(h) };
    }
    h.is_some()
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            with(|d| {
                let mut c = Canvas::new(width(), d.height(), d.dpi);
                d.paint(&mut c);
                BitBlt(dc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY);
            });
            EndPaint(h, &ps);
            return 0;
        }
        WM_NCHITTEST => {
            let mut p = POINT { x, y };
            ScreenToClient(h, &mut p);
            let title = with(|d| p.y < 40 * d.dpi / 96 && d.hit(p.x, p.y).is_none()) == Some(true);
            return if title { HTCAPTION as _ } else { HTCLIENT as _ };
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            with(|d| d.hover = d.hit(x, y));
        }
        WM_MOUSELEAVE => { with(|d| d.hover = None); }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => { with(|d| { d.hover = d.hit(x, y); d.down = d.hover; }); }
        WM_LBUTTONUP => {
            with(|d| {
                let hit = d.hit(x, y);
                if let Some(p) = d.down.take().filter(|p| Some(*p) == hit) {
                    d.press(p);
                }
            });
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
            with(|d| d.key(w as u32, held(), down));
        }
        WM_KILLFOCUS => { with(|d| { (d.held, d.recorded) = (0, false); d.pressed.clear(); }); }
        WM_CHAR | WM_SYSCHAR => return 0,
        WM_CLOSE => { with(|d| d.done = Some(false)); }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    InvalidateRect(h, ptr::null(), 0);
    0
}

/// 顯示對話框直到關閉；按「确定」時回傳 true。
pub fn run(mut d: Dialog) -> bool {
    if focus_open() {
        return false;
    }
    unsafe {
        let inst = GetModuleHandleW(ptr::null());
        let class = wide("HaloDialog");
        let ico = icon();
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), hIcon: ico, hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW), ..mem::zeroed() };
        RegisterClassW(&wc);
        d.dpi = GetDpiForSystem() as i32;
        if let Some(b) = &d.body {
            d.body_h = Canvas::new(1, 1, d.dpi).measure(b, width() - 2 * PAD, 14);
        }
        let (w, h) = (width() * d.dpi / 96, d.height() * d.dpi / 96);
        let edge = Theme::of(d.dark).edge;
        let hwnd = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), wide(&d.title).as_ptr(), WS_POPUP,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2, w, h, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        // Windows 11 的圓角（33）與邊框顏色（34）；舊系統會忽略
        for (attr, v) in [(33, 2u32), (34, u32::from_le_bytes([edge, edge, edge, 0]))] {
            DwmSetWindowAttribute(hwnd, attr, &v as *const _ as _, 4);
        }
        OPEN.set(Some((hwnd, d)));
        let front = Window::foreground();
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let mut m: MSG = mem::zeroed();
        while with(|d| d.done.is_none()) == Some(true) {
            if GetMessageW(&mut m, ptr::null_mut(), 0, 0) <= 0 {
                PostQuitMessage(0); // 留給外層的迴圈
                break;
            }
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let ok = OPEN.take().and_then(|d| d.1.done) == Some(true);
        // 鍵盤還給原本在最前面的程式；使用者已經點到別處就不要搶
        if let Some(f) = front.filter(|f| f.visible() && Window::foreground() == Some(Window(hwnd))) {
            f.focus();
        }
        DestroyWindow(hwnd);
        UnregisterClassW(class.as_ptr(), inst);
        DestroyIcon(ico);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> Dialog {
        Dialog::hotkey("切换窗口快捷键", Combo::default(), true, Box::new(|s| if s == "^q" { Err("已被占用".into()) } else { Ok(()) }))
    }

    #[test]
    fn recording_keys() {
        let mut d = dialog();
        d.key(VK_CONTROL as u32, MOD_CONTROL, true);
        assert_eq!(d.caps(), (vec!["Ctrl"], true));
        d.key(b'Q' as u32, MOD_CONTROL, true);
        d.key(VK_CONTROL as u32, 0, false);
        assert_eq!(d.caps(), (vec!["Ctrl", "Q"], false));
        d.key(VK_RETURN as u32, 0, true);
        assert_eq!((d.done, d.error.as_str()), (None, "已被占用"));
        // 只碰一下修飾鍵不會弄丟已經錄好的
        d.key(VK_SHIFT as u32, MOD_SHIFT, true);
        d.key(VK_SHIFT as u32, 0, false);
        assert_eq!(d.caps().0, ["Ctrl", "Q"]);
        d.press(Hit::Mod(MOD_WIN));
        d.press(Hit::Ok);
        assert_eq!(d.done, Some(true));
        // 原本沒有快捷鍵就不用清除
        assert!(!dialog().areas().iter().any(|a| a.0 == Hit::Clear));
        let mut d = Dialog::hotkey("快捷栏快捷键", Combo::parse("x&c").unwrap(), true, Box::new(|s| if s.is_empty() { Ok(()) } else { Err(s.into()) }));
        assert!(d.areas().iter().any(|a| a.0 == Hit::Clear));
        d.press(Hit::Clear);
        assert_eq!(d.done, Some(true));
    }

    #[test]
    fn two_keys_held_together_are_recorded_as_a_pair() {
        let mut d = dialog();
        d.key(b'X' as u32, 0, true);
        d.key(b'X' as u32, 0, true); // 按住時的重複訊號
        d.key(b'C' as u32, 0, true);
        assert_eq!(d.caps(), (vec!["X", "C"], false));
        d.key(b'C' as u32, 0, false);
        d.key(b'X' as u32, 0, false);
        assert_eq!((d.combo.to_text().as_str(), d.ready()), ("x&c", true));
        // 先後各按一次不算一起按
        d.key(b'X' as u32, 0, true);
        d.key(b'X' as u32, 0, false);
        d.key(b'V' as u32, 0, true);
        assert_eq!((d.caps().0, d.ready()), (vec!["V"], false));
        // 錄按鈕的鍵時，單獨一個字母就可以
        let mut d = Dialog::button(true, Box::new(|_| Ok(())));
        assert!(!d.ready());
        d.key(b'X' as u32, 0, true);
        d.key(b'B' as u32, 0, true);
        assert_eq!((d.combo.to_text().as_str(), d.ready()), ("b", true));
    }

    /// 用筆操作時會先點按鈕、再按鍵。
    #[test]
    fn modifiers_picked_with_the_buttons_stay_until_clicked_again() {
        let mut d = Dialog::button(true, Box::new(|_| Ok(())));
        d.press(Hit::Mod(MOD_CONTROL));
        d.key(b'Z' as u32, 0, true);
        d.key(b'Z' as u32, 0, false);
        assert_eq!(d.caps().0, ["Ctrl", "Z"]);
        d.key(VK_SHIFT as u32, MOD_SHIFT, true);
        assert_eq!(d.caps(), (vec!["Ctrl", "Shift"], true));
        d.key(b'B' as u32, MOD_SHIFT, true);
        d.key(b'B' as u32, 0, false);
        assert_eq!(d.caps().0, ["Ctrl", "Shift", "B"]);
        // 實際按住的只算一次；按鈕點亮的要再點一次才取消
        d.press(Hit::Mod(MOD_CONTROL));
        assert_eq!(d.caps().0, ["Shift", "B"]);
        d.key(b'B' as u32, 0, true);
        assert_eq!(d.combo.to_text(), "b");
    }

    #[test]
    fn a_bare_letter_is_refused_and_escape_cancels() {
        let mut d = dialog();
        d.key(b'K' as u32, 0, true);
        d.press(Hit::Ok);
        assert_eq!(d.done, None);
        assert!(d.status().1);
        d.key(VK_ESCAPE as u32, 0, true);
        assert_eq!(d.done, Some(false));
    }

    #[test]
    fn texts_fit_in_every_language() {
        let mut long = vec![];
        for l in Lang::ALL {
            lang::set(l);
            let c = Canvas::new(1, 1, 144);
            let inner = width() - 2 * PAD;
            let mut fits = |s: &str, size, max: i32| {
                let (w, h) = (c.width(s, size), c.measure(s, inner, size));
                if if max > 0 { w > max } else { h > 17 * lines() } {
                    long.push(format!("{l:?} {s}：寬 {w}、高 {h}，最多 {max}"));
                }
            };
            for s in [tr!("切换窗口"), tr!("黑白滤镜"), tr!("快捷栏")] {
                fits(&tr!("{0}快捷键", s), 14, width() - 90);
            }
            fits(tr!("录制按键"), 14, width() - 90);
            fits(tr!("按下这个按钮要代替的键，例如 Ctrl+Z 或 B"), 14 - lines(), inner);
            fits(tr!("直接按下组合键，也可以同时按住两个普通键"), 14 - lines(), inner);
            fits(tr!("确定"), 14, 76);
            fits(tr!("取消"), 14, 76);
            fits(tr!("清除"), 14, 70);
            fits(tr!("等待按键…"), 14, inner - 20);
            for s in [tr!("这个键不能用作快捷键，请换一个"), tr!("单独一个键会影响打字，请加 Ctrl 或同时按两个键"), tr!("Win 键请用上面的按钮选择")] {
                fits(s, 12, 0);
            }
            fits(&tr!("“{0}”已被其他程序占用", "Ctrl+Alt+Shift+PageDown"), 12, 0);
            fits(&tr!("“{0}”已经用于{1}", "Ctrl+Alt+K", tr!("切换窗口")), 12, 0);
            for key in [VK_SPACE, VK_BACK, VK_NEXT, VK_NUMPAD9] {
                let d = Dialog::hotkey("x", Combo::new(15, key as u32), true, Box::new(|_| Ok(())));
                d.paint(&mut Canvas::new(width(), d.height(), 96));
            }
        }
        lang::set(Lang::Hans);
        assert!(long.is_empty(), "放不下：{long:#?}");
    }

    /// 設定 HALO_SHOT 時把各種狀態畫成 PPM，供人檢查外觀；HALO_LANG 選語言。
    #[test]
    fn every_state_paints() {
        lang::set(std::env::var("HALO_LANG").ok().and_then(|l| Lang::from_code(&l)).unwrap_or(Lang::Hans));
        let mut list = vec![];
        for dark in [true, false] {
            let mk = |m, k| Dialog::hotkey(&tr!("{0}快捷键", tr!("显示 / 隐藏窗口")), Combo::new(m, k), dark, Box::new(|_| Ok(())));
            list.push(mk(0, 0));
            list.push(Dialog::hotkey(&tr!("{0}快捷键", tr!("快捷栏")), Combo::parse("x&c").unwrap(), dark, Box::new(|_| Ok(()))));
            list.push(Dialog { combo: Combo::new(0, b'B' as u32), ..Dialog::button(dark, Box::new(|_| Ok(()))) });
            list.push(Dialog { hover: Some(Hit::Ok), ..mk(MOD_CONTROL | MOD_ALT, b'K' as u32) });
            list.push(Dialog { held: MOD_CONTROL | MOD_SHIFT, hover: Some(Hit::Close), ..mk(0, 0) });
            list.push(Dialog { error: tr!("“{0}”已被其他程序占用", "Ctrl+Alt+Shift+Win+PageDown"), ..mk(15, VK_NEXT as u32) });
            list.push(Dialog::message(&tr!("{0}快捷键无效：无法识别“{1}”。请从 Halo 菜单重新设置。", tr!("快捷栏"), "Ctrl+？"), dark));
        }
        for (i, mut d) in list.into_iter().enumerate() {
            d.dpi = 144;
            if let Some(b) = &d.body {
                d.body_h = Canvas::new(1, 1, d.dpi).measure(b, width() - 2 * PAD, 14);
                assert!(d.body_h > 30, "兩行");
            }
            let mut c = Canvas::new(width(), d.height(), d.dpi);
            d.paint(&mut c);
            let (w, h) = (c.w, c.h);
            let px = c.pixels();
            assert!(px.iter().any(|p| *p != px[0]));
            if let Ok(dir) = std::env::var("HALO_SHOT") {
                let mut o = format!("P6 {w} {h} 255\n").into_bytes();
                px.iter().for_each(|p| o.extend(&p.to_be_bytes()[1..]));
                std::fs::write(format!("{dir}/dlg_{i}.ppm"), o).unwrap();
            }
        }
    }

    /// 開啟真的視窗，供外部腳本操作：cargo test --lib -- --ignored live
    #[test]
    #[ignore]
    fn live() {
        let d = Dialog::hotkey("切换窗口快捷键", Combo::default(), true, Box::new(|s| { println!("CHECK {s}"); if s == "^q" { Err("“Ctrl+Q”已被其他程序占用".into()) } else { Ok(()) } }));
        println!("RESULT {}", run(d));
    }
}
