//! 自己繪製的對話框：配色與取色器一致，用來錄製快捷鍵與顯示提示。

use super::{icon, key_label, mod_labels, to_text, usable};
use crate::win::wide;
use std::{cell::RefCell, mem, ptr};
use windows_sys::Win32::{
    Foundation::*, Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::WM_MOUSELEAVE, HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const W: i32 = 340;
const PAD: i32 = 18;
const HINT: &str = "直接在键盘上按下想用的组合键";
const MODS: [(u32, &str); 4] = [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Close, Mod(u32), Ok, Cancel }

type Check = Box<dyn Fn(&str) -> Result<(), String>>;

pub struct Dialog {
    title: String,
    /// 提示框的內文；錄製快捷鍵時為 None
    body: Option<String>,
    mods: u32,
    key: u32,
    /// 正按著的修飾鍵；放開前還沒按其他鍵時，畫面先顯示它們
    held: u32,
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

struct Theme { bg: u8, raised: u8, hover: u8, edge: u8, text: u8, strong: u8, muted: u8, deep: u8, warn: [u8; 3] }

impl Dialog {
    pub fn hotkey(title: &str, (mods, key): (u32, u32), dark: bool, check: Check) -> Self {
        Self { title: title.into(), body: None, mods, key, held: 0, recorded: false, error: String::new(), check, hover: None, down: None, dark, dpi: 96, body_h: 0, done: None }
    }

    pub fn message(text: &str, dark: bool) -> Self {
        Self { body: Some(text.into()), ..Self::hotkey("Halo 提示", (0, 0), dark, Box::new(|_| Ok(()))) }
    }

    fn theme(&self) -> Theme {
        if self.dark {
            Theme { bg: 32, raised: 50, hover: 66, edge: 74, text: 206, strong: 244, muted: 150, deep: 22, warn: [226, 176, 104] }
        } else {
            Theme { bg: 236, raised: 218, hover: 204, edge: 176, text: 52, strong: 12, muted: 96, deep: 250, warn: [140, 82, 10] }
        }
    }

    fn height(&self) -> i32 {
        if self.body.is_some() { 48 + self.body_h + 20 + 32 + PAD } else { 262 }
    }

    fn areas(&self) -> Vec<(Hit, [i32; 4])> {
        let y = self.height() - PAD - 32;
        let mut a = vec![(Hit::Close, [W - 40, 6, 32, 28]), (Hit::Ok, [W - PAD - 88, y, 88, 32])];
        if self.body.is_none() {
            a.push((Hit::Cancel, [W - PAD - 88 * 2 - 8, y, 88, 32]));
            let w = (W - 2 * PAD - 3 * 8) / 4;
            a.extend(MODS.iter().enumerate().map(|(i, m)| (Hit::Mod(m.0), [PAD + i as i32 * (w + 8), 146, w, 30])));
        }
        a
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = (x * 96 / self.dpi, y * 96 / self.dpi);
        self.areas().into_iter().find(|(_, [l, t, w, h])| (*l..l + w).contains(&x) && (*t..t + h).contains(&y)).map(|a| a.0)
    }

    fn ready(&self) -> bool {
        self.body.is_some() || usable(self.mods, self.key)
    }

    pub fn press(&mut self, h: Hit) {
        match h {
            Hit::Close | Hit::Cancel => self.done = Some(false),
            Hit::Mod(m) => {
                self.mods ^= m;
                self.error.clear();
            }
            Hit::Ok if self.body.is_some() => self.done = Some(true),
            Hit::Ok if self.ready() => match (self.check)(&to_text(self.mods, self.key)) {
                Ok(()) => self.done = Some(true),
                Err(e) => self.error = e,
            },
            Hit::Ok => {}
        }
    }

    pub fn key(&mut self, vk: u32, held: u32, down: bool) {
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
            (self.mods, self.key, self.recorded) = (held, vk, true);
            self.error.clear();
        } else {
            self.error = "这个键不能用作快捷键，请换一个".into();
        }
    }

    /// 欄位裡要顯示的鍵帽，以及是否還在等主按鍵。
    fn caps(&self) -> (Vec<&'static str>, bool) {
        if self.held != 0 && !self.recorded {
            return (mod_labels(self.held), true);
        }
        let mut v = mod_labels(self.mods);
        v.extend(key_label(self.key));
        (v, self.key == 0)
    }

    fn status(&self) -> (&str, bool) {
        if !self.error.is_empty() {
            (&self.error, true)
        } else if self.key != 0 && !self.ready() {
            ("单独一个键会影响打字，请加上 Ctrl 或 Alt", true)
        } else {
            ("Win 键请用上面的按钮选择", false)
        }
    }

    fn paint(&self, c: &mut Canvas) {
        let t = self.theme();
        let g = |v: u8| [v; 3];
        c.fill(g(t.bg));
        c.ring(PAD, 12, 16);
        c.text(&self.title, [PAD + 24, 0, W - 90, 40], 14, true, g(t.strong), DT_LEFT);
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
                    let on = self.mods & m != 0;
                    let fill = if on { if self.dark { 96 } else { 172 } } else if hot { t.hover } else { t.raised };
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
                    c.text("确定", r, 14, true, g(ink), DT_CENTER);
                }
                Hit::Cancel => {
                    c.rounded(r, 6, g(if hot && !sunk { t.hover } else { t.raised }), None);
                    c.text("取消", r, 14, false, g(t.text), DT_CENTER);
                }
            }
        }
        if let Some(b) = &self.body {
            c.paragraph(b, [PAD, 48, W - 2 * PAD, self.body_h], g(t.text));
            return;
        }
        c.text(HINT, [PAD, 44, W - 2 * PAD, 22], 13, false, g(t.muted), DT_LEFT);
        let field = [PAD, 74, W - 2 * PAD, 62];
        c.rounded(field, 8, g(t.deep), Some(g(if self.held != 0 { t.muted } else { t.edge })));
        let (caps, waiting) = self.caps();
        if caps.is_empty() {
            c.text("等待按键…", field, 14, false, g(t.muted), DT_CENTER);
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
            let mut x = (W - total) / 2;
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
        c.text(s, [PAD, 182, W - 2 * PAD, 22], 12, false, if bad { t.warn } else { g(t.muted) }, DT_LEFT);
    }
}

/// 32 位元點陣圖。圓角自己算反鋸齒，文字交給 GDI。座標都是 96 DPI 的邏輯單位。
struct Canvas { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, px: *mut u32, w: i32, h: i32, dpi: i32 }

impl Canvas {
    fn new(w: i32, h: i32, dpi: i32) -> Self {
        let (w, h) = (w * dpi / 96, h * dpi / 96);
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            let mut bi: BITMAPINFO = mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..mem::zeroed() };
            let mut bits = ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            assert!(!bits.is_null(), "無法建立點陣圖");
            let old = SelectObject(dc, bmp as _);
            SetBkMode(dc, TRANSPARENT as i32);
            Self { dc, bmp, old, px: bits as _, w, h, dpi }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // GDI 可能還有沒畫完的文字
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.px, (self.w * self.h) as usize)
        }
    }

    fn s(&self, v: i32) -> f32 {
        v as f32 * self.dpi as f32 / 96.0
    }

    fn fill(&mut self, c: [u8; 3]) {
        self.pixels().fill(u32::from_be_bytes([0, c[0], c[1], c[2]]));
    }

    fn blend(&mut self, x: i32, y: i32, c: [u8; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let p = unsafe { &mut *self.px.add((y * self.w + x) as usize) };
        let [_, r, g, b] = p.to_be_bytes();
        let m = |old: u8, new: u8| (old as f32 + (new as f32 - old as f32) * a.min(1.0)).round() as u8;
        *p = u32::from_be_bytes([0, m(r, c[0]), m(g, c[1]), m(b, c[2])]);
    }

    /// 依「到圖形邊緣的距離」上色，負值在裡面。
    fn shape(&mut self, [l, t, r, b]: [f32; 4], c: [u8; 3], dist: impl Fn(f32, f32) -> f32) {
        unsafe { GdiFlush() };
        for y in t.floor() as i32 - 1..=b.ceil() as i32 {
            for x in l.floor() as i32 - 1..=r.ceil() as i32 {
                self.blend(x, y, c, 0.5 - dist(x as f32 + 0.5, y as f32 + 0.5));
            }
        }
    }

    fn rounded(&mut self, [x, y, w, h]: [i32; 4], radius: i32, fill: [u8; 3], edge: Option<[u8; 3]>) {
        let (l, t, r, b) = (self.s(x).round(), self.s(y).round(), self.s(x + w).round(), self.s(y + h).round());
        let rad = self.s(radius);
        let dist = move |inset: f32| move |px: f32, py: f32| {
            let (hw, hh, k) = ((r - l) / 2.0 - inset, (b - t) / 2.0 - inset, (rad - inset).max(0.0));
            let dx = (px - (l + r) / 2.0).abs() - hw + k;
            let dy = (py - (t + b) / 2.0).abs() - hh + k;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - k
        };
        if let Some(e) = edge {
            self.shape([l, t, r, b], e, dist(0.0));
        }
        let line = if edge.is_some() { self.s(1).round().max(1.0) } else { 0.0 };
        self.shape([l, t, r, b], fill, dist(line));
    }

    fn cross(&mut self, [x, y, w, h]: [i32; 4], c: [u8; 3]) {
        let (cx, cy) = (self.s(2 * x + w) / 2.0, self.s(2 * y + h) / 2.0);
        let (arm, half) = (self.s(5), self.dpi as f32 / 96.0 * 0.65);
        self.shape([cx - arm - 1.0, cy - arm - 1.0, cx + arm + 1.0, cy + arm + 1.0], c, |px, py| {
            let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
            let along = ((dx + dy) / 2.0).min(arm);
            (dx - along).hypot(dy - along) - half
        });
    }

    fn ring(&mut self, x: i32, y: i32, n: i32) {
        let (x, y, n) = (self.s(x) as i32, self.s(y) as i32, self.s(n) as i32);
        for (i, p) in crate::icon::ring(n as u32).chunks_exact(4).enumerate() {
            self.blend(x + i as i32 % n, y + i as i32 / n, [p[0], p[1], p[2]], p[3] as f32 / 255.0);
        }
    }

    fn with_font<T>(&self, size: i32, bold: bool, f: impl FnOnce(HDC) -> T) -> T {
        unsafe {
            let font = CreateFontW(-(size * self.dpi / 96), 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as _,
                OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, CLEARTYPE_QUALITY as _, 0, wide("Microsoft YaHei UI").as_ptr());
            let old = SelectObject(self.dc, font as _);
            let out = f(self.dc);
            SelectObject(self.dc, old);
            DeleteObject(font as _);
            out
        }
    }

    fn draw(&self, s: &str, [x, y, w, h]: [i32; 4], size: i32, bold: bool, c: [u8; 3], flags: u32) -> i32 {
        let mut r = RECT { left: self.s(x) as i32, top: self.s(y) as i32, right: self.s(x + w) as i32, bottom: self.s(y + h) as i32 };
        let top = r.top;
        self.with_font(size, bold, |dc| unsafe {
            SetTextColor(dc, u32::from_le_bytes([c[0], c[1], c[2], 0]));
            DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, flags | DT_NOPREFIX);
        });
        r.bottom - top
    }

    fn text(&self, s: &str, r: [i32; 4], size: i32, bold: bool, c: [u8; 3], align: u32) {
        self.draw(s, r, size, bold, c, align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    }

    fn paragraph(&self, s: &str, r: [i32; 4], c: [u8; 3]) {
        self.draw(s, r, 14, false, c, DT_WORDBREAK);
    }

    /// 折行後的高度（邏輯單位）
    fn measure(&self, s: &str) -> i32 {
        (self.draw(s, [PAD, 0, W - 2 * PAD, 0], 14, false, [0; 3], DT_WORDBREAK | DT_CALCRECT) * 96 + self.dpi - 1) / self.dpi
    }

    fn width(&self, s: &str, size: i32) -> i32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut z = SIZE { cx: 0, cy: 0 };
        self.with_font(size, true, |dc| unsafe { GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut z) });
        (z.cx * 96 + self.dpi - 1) / self.dpi
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp as _);
            DeleteDC(self.dc);
        }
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

fn held() -> u32 {
    let on = |k: u16| unsafe { GetKeyState(k as i32) < 0 };
    let mut m = 0;
    for (k, b) in [(VK_CONTROL, MOD_CONTROL), (VK_MENU, MOD_ALT), (VK_SHIFT, MOD_SHIFT), (VK_LWIN, MOD_WIN), (VK_RWIN, MOD_WIN)] {
        if on(k) {
            m |= b;
        }
    }
    m
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            with(|d| {
                let mut c = Canvas::new(W, d.height(), d.dpi);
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
        WM_MOUSELEAVE => { with(|d| (d.hover, d.down) = (None, None)); }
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
        WM_KILLFOCUS => { with(|d| (d.held, d.recorded) = (0, false)); }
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
            d.body_h = Canvas::new(1, 1, d.dpi).measure(b);
        }
        let (w, h) = (W * d.dpi / 96, d.height() * d.dpi / 96);
        let edge = d.theme().edge;
        let hwnd = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), wide(&d.title).as_ptr(), WS_POPUP,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2, w, h, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        // Windows 11 的圓角（33）與邊框顏色（34）；舊系統會忽略
        for (attr, v) in [(33, 2u32), (34, u32::from_le_bytes([edge, edge, edge, 0]))] {
            DwmSetWindowAttribute(hwnd, attr, &v as *const _ as _, 4);
        }
        OPEN.set(Some((hwnd, d)));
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
        Dialog::hotkey("切换窗口快捷键", (0, 0), true, Box::new(|s| if s == "^q" { Err("已被占用".into()) } else { Ok(()) }))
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

    /// 設定 HALO_SHOT 時把各種狀態畫成 PPM，供人檢查外觀。
    #[test]
    fn every_state_paints() {
        let mut list = vec![];
        for dark in [true, false] {
            let mk = |m, k| Dialog { dark, ..Dialog::hotkey("切换窗口快捷键", (m, k), dark, Box::new(|_| Ok(()))) };
            list.push(mk(0, 0));
            list.push(Dialog { hover: Some(Hit::Ok), ..mk(MOD_CONTROL | MOD_ALT, b'K' as u32) });
            list.push(Dialog { held: MOD_CONTROL | MOD_SHIFT, hover: Some(Hit::Close), ..mk(0, 0) });
            list.push(Dialog { error: "“Ctrl+Alt+Shift+Win+PageDown”已被其他程序占用".into(), ..mk(15, VK_NEXT as u32) });
            list.push(Dialog::message("黑白滤镜还没有启用。请先在取色器的设置里勾选“启用黑白滤镜”。", dark));
        }
        for (i, mut d) in list.into_iter().enumerate() {
            d.dpi = 144;
            if let Some(b) = &d.body {
                d.body_h = Canvas::new(1, 1, d.dpi).measure(b);
                assert!(d.body_h > 30, "兩行");
            }
            let mut c = Canvas::new(W, d.height(), d.dpi);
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
        let d = Dialog::hotkey("切换窗口快捷键", (0, 0), true, Box::new(|s| { println!("CHECK {s}"); if s == "^q" { Err("“Ctrl+Q”已被其他程序占用".into()) } else { Ok(()) } }));
        println!("RESULT {}", run(d));
    }
}
