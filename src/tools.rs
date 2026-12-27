//! 托盤圖示、Halo 選單、顯示／隱藏與黑白濾鏡快捷鍵、自動隱藏。
//! 都在自己的執行緒裡，取色器最小化或隱藏時照樣能用。

mod dialog;

use crate::{app::TITLE, config::{data_dir, Ini, SETTINGS}, filter::Filter, link::Mode, win::{wide, Window}};
use dialog::Dialog;
use std::{
    cell::RefCell, mem, ptr,
    sync::{atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed}, mpsc::{self, Receiver}, Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*, Graphics::Gdi::*, System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
    System::Threading::CreateMutexW,
    UI::{Input::{Ime::ImmDisableIME, KeyboardAndMouse::*}, Shell::*, WindowsAndMessaging::*},
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_MENU: u32 = WM_APP + 2;
const SHOW: i32 = 1;
const GRAY: i32 = 2;
const HIDE: i32 = 3;
const QUIT: i32 = 4;
const TOGGLE: i32 = 5;
const FILTER: i32 = 6;
const CONNECT: i32 = 7;
const FALLBACK: i32 = 8;
const CSP5: i32 = 9;
const IMPORT: i32 = 10;
const EXPORT: i32 = 11;
const SETUP: i32 = 12;
const MODES: i32 = 100;
const VIEWS: i32 = 200;

/// 選單裡要交給主介面處理的項目。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Mode(Mode),
    /// 切換一個介面開關，內容是 Config.ini 的鍵名
    View(&'static str),
    Connect,
    Fallback,
    Csp5,
    Import,
    Export,
    Settings,
}

/// 選單要顯示的狀態，由主介面更新。
#[derive(Clone, PartialEq, Default)]
pub struct Look {
    pub mode: Option<Mode>,
    pub ready: bool,
    pub status: String,
    pub fallback: bool,
    pub csp5: bool,
    pub view: Vec<(&'static str, bool)>,
}

/// 「界面」子選單，順序就是顯示順序；空字串是分隔線。
const VIEW_ITEMS: [(&str, &str); 12] = [
    ("embed_csp", "嵌入绘画软件窗口"), ("show_palette", "展开色板与配色"), ("", ""),
    ("simple_ui", "简化界面"), ("slider_only", "仅显示滑动条"), ("vertical_pickers", "纵向排列"),
    ("enable_color_wheel", "色轮"), ("dynamic_colorwheel_color", "色轮跟随当前颜色"), ("", ""),
    ("dark_theme", "深色模式"), ("square_window", "方形窗口"), ("edge_hide", "自动贴边隐藏"),
];

#[derive(Default)]
struct Shared {
    window: AtomicIsize,
    look: Mutex<Look>,
    filter: Mutex<Option<Filter>>,
    gray: Arc<AtomicBool>,
}

/// 主介面這一端。`Default` 沒有背景執行緒，給測試用。
pub struct Tools {
    shared: Arc<Shared>,
    pub acts: Receiver<Act>,
    #[cfg(test)]
    pub test: mpsc::Sender<Act>,
}

impl Default for Tools {
    fn default() -> Self {
        let (_tx, acts) = mpsc::channel();
        Self { shared: Default::default(), acts, #[cfg(test)] test: _tx }
    }
}

impl Tools {
    pub fn start(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, acts) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let (s, t) = (shared.clone(), tx.clone());
        std::thread::spawn(move || run(s, Box::new(move |a| {
            let _ = t.send(a);
            wake();
        })));
        drop(tx);
        #[cfg(test)]
        let test = mpsc::channel().0;
        Self { shared, acts, #[cfg(test)] test }
    }

    pub fn gray(&self) -> bool {
        self.shared.gray.load(Relaxed)
    }

    pub fn publish(&self, look: Look) {
        let mut l = self.shared.look.lock().unwrap();
        if *l != look {
            *l = look;
        }
    }

    /// 在螢幕座標處打開 Halo 選單。
    pub fn open_menu(&self, (x, y): (i32, i32)) {
        unsafe { PostMessageW(self.shared.window.load(Relaxed) as HWND, WM_MENU, x as usize, y as isize) };
    }

    /// 結束前收掉托盤圖示與濾鏡。不等背景執行緒，它可能正在等我們。
    pub fn stop(&self) {
        let h = self.shared.window.swap(0, Relaxed) as HWND;
        if !h.is_null() {
            tray(h, NIM_DELETE);
        }
        let f = self.shared.filter.lock().unwrap().take();
        drop(f);
    }
}

/// 同一個資料夾的 Halo 已經開著時，把它叫出來並回傳 true。
pub fn already_running() -> bool {
    let id = data_dir().to_string_lossy().to_lowercase().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    unsafe {
        CreateMutexW(ptr::null(), 0, wide(&format!("Halo-{id:016x}")).as_ptr());
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
    }
    if let Some(w) = Window::titled(TITLE, |w| w.exe() == "halo.exe" && w.pid() != std::process::id()) {
        w.show(if w.minimized() { SW_RESTORE } else { SW_SHOW });
        w.focus();
    }
    true
}

struct State {
    ini: Ini,
    window: HWND,
    shared: Arc<Shared>,
    send: Box<dyn Fn(Act)>,
    auto_hide: bool,
    /// 是我們自動收起的才自動還原，使用者自己最小化的不管
    hidden_by_us: bool,
    changed: Instant,
    /// 選單上次沒選就關閉的時間
    dismissed: Option<Instant>,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });
fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

const HOTKEYS: [(i32, &str, &str); 2] =
    [(SHOW, "toggle_minimize_hotkey", "切换窗口"), (GRAY, "toggle_filter_hotkey", "黑白滤镜")];

/// （設定檔裡的名稱, 顯示名稱, 按鍵碼）；字母和數字另外處理。
const KEYS: &[(&str, &str, VIRTUAL_KEY)] = &[
    ("Space", "空格", VK_SPACE), ("Tab", "Tab", VK_TAB), ("Enter", "Enter", VK_RETURN),
    ("Insert", "Insert", VK_INSERT), ("Delete", "Delete", VK_DELETE), ("Home", "Home", VK_HOME), ("End", "End", VK_END),
    ("PgUp", "PageUp", VK_PRIOR), ("PgDn", "PageDown", VK_NEXT),
    ("Up", "↑", VK_UP), ("Down", "↓", VK_DOWN), ("Left", "←", VK_LEFT), ("Right", "→", VK_RIGHT),
    ("F1", "F1", VK_F1), ("F2", "F2", VK_F2), ("F3", "F3", VK_F3), ("F4", "F4", VK_F4), ("F5", "F5", VK_F5), ("F6", "F6", VK_F6), 
    ("F7", "F7", VK_F7), ("F8", "F8", VK_F8), ("F9", "F9", VK_F9), ("F10", "F10", VK_F10), ("F11", "F11", VK_F11), ("F12", "F12", VK_F12), 
    ("F13", "F13", VK_F13), ("F14", "F14", VK_F14), ("F15", "F15", VK_F15), ("F16", "F16", VK_F16), ("F17", "F17", VK_F17), ("F18", "F18", VK_F18), 
    ("F19", "F19", VK_F19), ("F20", "F20", VK_F20), ("F21", "F21", VK_F21), ("F22", "F22", VK_F22), ("F23", "F23", VK_F23), ("F24", "F24", VK_F24), 
    ("Numpad0", "小键盘 0", VK_NUMPAD0), ("Numpad1", "小键盘 1", VK_NUMPAD1), ("Numpad2", "小键盘 2", VK_NUMPAD2), 
    ("Numpad3", "小键盘 3", VK_NUMPAD3), ("Numpad4", "小键盘 4", VK_NUMPAD4), ("Numpad5", "小键盘 5", VK_NUMPAD5), 
    ("Numpad6", "小键盘 6", VK_NUMPAD6), ("Numpad7", "小键盘 7", VK_NUMPAD7), ("Numpad8", "小键盘 8", VK_NUMPAD8), 
    ("Numpad9", "小键盘 9", VK_NUMPAD9),
];

/// 解析原版的快捷鍵寫法：`^` Ctrl、`!` Alt、`+` Shift、`#` Win，加上按鍵名稱。
fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let s = s.trim();
    let key = s.trim_start_matches(['^', '!', '+', '#']);
    // `^+` 這種只有符號的寫法，最後一個符號其實不是按鍵
    let mods = s[..s.len() - key.len()].chars().fold(0, |m, c| m | match c {
        '^' => MOD_CONTROL,
        '!' => MOD_ALT,
        '+' => MOD_SHIFT,
        _ => MOD_WIN,
    });
    let up = key.to_ascii_uppercase();
    let vk = match up.as_str() {
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0] as u32,
        "INS" => VK_INSERT as u32,
        "DEL" => VK_DELETE as u32,
        k => KEYS.iter().find(|n| n.0.eq_ignore_ascii_case(k))?.2 as u32,
    };
    usable(mods, vk).then_some((mods, vk))
}

/// 單獨一個字母當全域快捷鍵會讓人無法打字。
fn usable(mods: u32, vk: u32) -> bool {
    key_label(vk).is_some() && (mods != 0 || matches!(vk as u16, VK_F1..=VK_F24 | VK_NUMPAD0..=VK_NUMPAD9))
}

fn key_label(vk: u32) -> Option<&'static str> {
    const CHARS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    KEYS.iter().find(|k| k.2 as u32 == vk).map(|k| k.1)
        .or_else(|| CHARS.bytes().position(|c| c as u32 == vk).map(|i| &CHARS[i..=i]))
}

fn mod_labels(mods: u32) -> Vec<&'static str> {
    [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")].iter().filter(|m| mods & m.0 != 0).map(|m| m.1).collect()
}

/// 轉回設定檔的寫法，與原版相容。
fn to_text(mods: u32, vk: u32) -> String {
    let mut s: String = [(MOD_CONTROL, '^'), (MOD_ALT, '!'), (MOD_SHIFT, '+'), (MOD_WIN, '#')].iter().filter(|m| mods & m.0 != 0).map(|m| m.1).collect();
    match KEYS.iter().find(|k| k.2 as u32 == vk) {
        Some(k) => s += k.0,
        None => s += &key_label(vk).unwrap_or_default().to_ascii_lowercase(),
    }
    s
}

/// 給人看的寫法，例如 Ctrl+Alt+K。
fn pretty(text: &str) -> String {
    parse_hotkey(text).map_or(text.to_owned(), |(m, k)| {
        let mut v = mod_labels(m);
        v.extend(key_label(k));
        v.join("+")
    })
}

fn dark() -> bool {
    Ini::load(data_dir().join("Config.ini")).map_or(true, |i| i.flag("dark_theme", true))
}

fn message(text: &str) {
    dialog::run(Dialog::message(text, dark()));
}

fn halo() -> Option<Window> {
    Window::own(TITLE)
}

fn toggle_window() {
    if let Some(w) = halo() {
        // 不搶走繪畫軟體的焦點
        // 嵌入中的面板沒有工作列按鈕，用隱藏代替最小化
        if w.has_ex_style(WS_EX_TOOLWINDOW) {
            return w.show(if w.visible() { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        w.show(if w.minimized() { SW_SHOWNOACTIVATE } else { SW_SHOWMINNOACTIVE });
        with(|s| s.hidden_by_us = false);
    }
}

fn toggle_filter() {
    let Some(s) = with(|s| s.shared.clone()) else { return };
    let mut f = s.filter.lock().unwrap();
    if f.is_none() {
        *f = Filter::start(s.gray.clone());
    }
    let ok = f.as_ref().map(Filter::toggle).is_some();
    drop(f);
    if !ok {
        message("无法启用黑白滤镜。");
    }
}

fn is_painting_app(exe: &str, title: &str) -> bool {
    matches!(exe, "clipstudiopaint.exe" | "sai2.exe" | "sai.exe" | "photoshop.exe")
        || ["PaintTool SAI", "CLIP STUDIO PAINT", "优动漫"].iter().any(|k| title.contains(k))
}

/// 切到別的程式時收起取色器，回到繪畫軟體時還原。
fn auto_hide_tick() {
    let Some((true, hidden, recent)) = with(|s| (s.auto_hide, s.hidden_by_us, s.changed.elapsed() < Duration::from_millis(500))) else { return };
    if recent {
        return;
    }
    let (Some(front), Some(k)) = (Window::foreground(), halo()) else { return };
    let exe = front.exe();
    let ours = front.pid() == std::process::id();
    let shell = matches!(front.class().as_str(), "Shell_TrayWnd" | "TaskListThumbnailWnd" | "XamlExplorerHostIslandWindow" | "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland");
    if ours || shell || exe.is_empty() {
        return;
    }
    let painting = is_painting_app(&exe, &front.title());
    if k.has_ex_style(WS_EX_TOOLWINDOW) {
        return; // 嵌入中本來就跟著繪畫軟體
    }
    let next = if !painting && !k.minimized() {
        k.show(SW_SHOWMINNOACTIVE);
        true
    } else if painting && hidden && k.minimized() {
        k.show(SW_SHOWNOACTIVATE);
        false
    } else {
        return;
    };
    with(|s| (s.hidden_by_us, s.changed) = (next, Instant::now()));
}

fn save() {
    if let Some(Err(e)) = with(|s| s.ini.save()) {
        message(&format!("无法写入 hotkey.ini：{e}"));
    }
}

fn register(id: i32, text: &str) -> Result<(), String> {
    let (mods, vk) = parse_hotkey(text).ok_or_else(|| format!("无法识别“{text}”"))?;
    let h = with(|s| s.window).unwrap_or(ptr::null_mut());
    unsafe {
        UnregisterHotKey(h, id);
        if RegisterHotKey(h, id, mods | MOD_NOREPEAT, vk) == 0 {
            return Err(format!("“{}”已被其他程序占用", pretty(text)));
        }
    }
    Ok(())
}

fn saved(key: &str) -> Option<String> {
    with(|s| s.ini.get(SETTINGS, key).map(str::to_owned)).flatten().filter(|s| !s.is_empty())
}

fn ask_hotkey(id: i32) {
    let (_, key, name) = *HOTKEYS.iter().find(|h| h.0 == id).expect("只會傳入表中的編號");
    let (_, other_key, other_name) = *HOTKEYS.iter().find(|h| h.0 != id).expect("只會傳入表中的編號");
    let old = saved(key).and_then(|s| parse_hotkey(&s)).unwrap_or_default();
    let other = saved(other_key).and_then(|s| parse_hotkey(&s));
    // 錄製時先停用現有的快捷鍵，不然按下去會被攔走
    let h = with(|s| s.window).unwrap_or(ptr::null_mut());
    for k in HOTKEYS {
        unsafe { UnregisterHotKey(h, k.0) };
    }
    let check = move |text: &str| {
        if parse_hotkey(text) == other {
            return Err(format!("“{}”已经用于{other_name}", pretty(text)));
        }
        register(id, text)?;
        with(|s| s.ini.set(SETTINGS, key, text));
        Ok(())
    };
    let changed = dialog::run(Dialog::hotkey(&format!("{name}快捷键"), old, dark(), Box::new(check)));
    for (i, k, _) in HOTKEYS {
        if !(changed && i == id) {
            if let Some(s) = saved(k) {
                let _ = register(i, &s);
            }
        }
    }
    if changed {
        save();
    }
}

/// 讓系統選單跟著取色器的深淺色。這是 uxtheme 未公開的功能（135、136 號），找不到就維持原樣。
fn theme_menus() {
    unsafe {
        let lib = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if lib.is_null() {
            return;
        }
        if let (Some(mode), Some(flush)) = (GetProcAddress(lib, 135 as _), GetProcAddress(lib, 136 as _)) {
            let mode: unsafe extern "system" fn(i32) -> i32 = mem::transmute(mode);
            let flush: unsafe extern "system" fn() = mem::transmute(flush);
            mode(if dark() { 2 } else { 3 });
            flush();
        }
    }
}

/// 選單的一層。
struct Menu(HMENU);

impl Menu {
    fn new() -> Self {
        Self(unsafe { CreatePopupMenu() })
    }
    fn item(&self, id: i32, text: &str, checked: bool, enabled: bool) {
        let flags = if checked { MF_CHECKED } else { 0 } | if enabled { 0 } else { MF_GRAYED };
        unsafe { AppendMenuW(self.0, MF_STRING | flags, id as usize, wide(text).as_ptr()) };
    }
    fn line(&self) {
        unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, ptr::null()) };
    }
    fn sub(&self, text: &str, build: impl FnOnce(&Menu)) {
        let m = Menu::new();
        build(&m);
        unsafe { AppendMenuW(self.0, MF_POPUP, m.0 as usize, wide(text).as_ptr()) };
    }
}

fn build_menu(l: &Look, gray: bool) -> Menu {
    let hide = with(|s| s.auto_hide).unwrap_or(false);
    // 右側列出目前的快捷鍵
    let key = |i: usize| saved(HOTKEYS[i].1).map(|s| pretty(&s));
    let on = |k: &str| l.view.iter().any(|v| v.0 == k && v.1);
    let m = Menu::new();
    let name = l.mode.map_or("", Mode::name);
    m.item(0, &format!("{name}：{}", if l.ready { "已连接" } else { "未连接" }), false, false);
    m.line();
    m.sub("连接", |m| {
        for (i, x) in Mode::ALL.into_iter().enumerate() {
            m.item(MODES + i as i32, x.name(), l.mode == Some(x), true);
        }
        match l.mode {
            Some(Mode::CspDirect) => {
                m.line();
                m.item(CONNECT, if l.ready { "重新连接" } else { "立即连接" }, false, true);
                m.item(FALLBACK, "兼容模式", l.fallback, true);
            }
            Some(Mode::Pick) => {
                m.line();
                m.item(CSP5, "兼容 CSP 5.0", l.csp5, true);
            }
            _ => {}
        }
    });
    m.sub("界面", |m| {
        for (i, (k, label)) in VIEW_ITEMS.into_iter().enumerate() {
            let ok = match k {
                "" => { m.line(); continue }
                "embed_csp" => matches!(l.mode, Some(Mode::CspDirect | Mode::Pick)),
                "dynamic_colorwheel_color" => on("enable_color_wheel"),
                _ => true,
            };
            m.item(VIEWS + i as i32, label, on(k), ok);
        }
    });
    m.sub("色板", |m| {
        m.item(IMPORT, "导入…", false, true);
        m.item(EXPORT, "导出…", false, true);
    });
    m.sub("工具", |m| {
        let with_key = |t: &str, i| key(i).map_or(t.to_owned(), |k| format!("{t}\t{k}"));
        m.item(TOGGLE, &with_key("显示 / 隐藏窗口", 0), false, true);
        m.item(FILTER, &with_key("黑白滤镜", 1), gray, true);
        m.item(HIDE, "离开绘画软件时自动隐藏", hide, true);
    });
    m.sub("快捷键", |m| {
        for (i, h) in HOTKEYS.into_iter().enumerate() {
            m.item(h.0, &format!("{}…\t{}", h.2, key(i).unwrap_or("未设置".into())), false, true);
        }
        m.item(VIEWS + VIEW_ITEMS.len() as i32, "全局调色快捷键", on("global_hotkeys"), true);
    });
    m.line();
    m.item(SETUP, "设置与说明", false, true);
    m.item(QUIT, "退出", false, true);
    m
}

fn act_of(id: i32) -> Option<Act> {
    Some(match id {
        CONNECT => Act::Connect,
        FALLBACK => Act::Fallback,
        CSP5 => Act::Csp5,
        IMPORT => Act::Import,
        EXPORT => Act::Export,
        SETUP => Act::Settings,
        _ if id >= VIEWS => Act::View(VIEW_ITEMS.get((id - VIEWS) as usize).map_or("global_hotkeys", |v| v.0)),
        _ if id >= MODES => Act::Mode(*Mode::ALL.get((id - MODES) as usize)?),
        _ => return None,
    })
}

fn menu(h: HWND, at: Option<(i32, i32)>) {
    if dialog::focus_open() {
        return;
    }
    // 選單開著時再點徽標，是想關掉它
    if at.is_some() && with(|s| s.dismissed.is_some_and(|t| t.elapsed() < Duration::from_millis(300))) == Some(true) {
        return;
    }
    let Some(shared) = with(|s| s.shared.clone()) else { return };
    let look = shared.look.lock().unwrap().clone();
    theme_menus();
    let m = build_menu(&look, shared.gray.load(Relaxed));
    let (x, y) = at.unwrap_or_else(crate::win::cursor);
    let front = Window::foreground();
    let pick = unsafe {
        SetForegroundWindow(h); // 否則點選單外面不會關閉
        let pick = TrackPopupMenu(m.0, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, 0, h, ptr::null());
        DestroyMenu(m.0);
        pick
    };
    with(|s| s.dismissed = (pick == 0).then(Instant::now));
    // 把焦點還給繪畫軟體；使用者已經點到別的程式就不要搶
    let give_back = || {
        let ours = Window::foreground().is_none_or(|w| w.pid() == std::process::id());
        if let Some(f) = front.filter(|_| at.is_some() && ours) {
            f.focus();
        }
    };
    if matches!(pick, SHOW | GRAY) {
        choose(pick); // 先開對話框，交出焦點之後就拿不回來了
        give_back();
    } else {
        give_back();
        choose(pick);
    }
}

fn choose(pick: i32) {
    match pick {
        0 => {}
        SHOW | GRAY => ask_hotkey(pick),
        TOGGLE => toggle_window(),
        FILTER => toggle_filter(),
        HIDE => {
            let restore = with(|s| {
                s.auto_hide = !s.auto_hide;
                s.ini.set(SETTINGS, "auto_hide", s.auto_hide as u8);
                !s.auto_hide && mem::take(&mut s.hidden_by_us)
            });
            save();
            if restore == Some(true) {
                if let Some(k) = halo() {
                    k.show(SW_SHOWNOACTIVATE);
                }
            }
        }
        QUIT => {
            wake_window();
            if let Some(k) = halo() {
                unsafe { PostMessageW(k.0, WM_CLOSE, 0, 0) };
            }
        }
        _ => if let Some(a) = act_of(pick) {
            wake_window();
            with(|s| (s.send)(a));
        },
    }
}

/// 隱藏或最小化的視窗不會重畫，也就不會處理交代的事，先讓它顯示。
fn wake_window() {
    if let Some(k) = halo().filter(|k| !k.visible() || k.minimized()) {
        k.show(SW_SHOWNOACTIVATE);
        with(|s| s.hidden_by_us = false);
    }
}

fn tray(h: HWND, action: NOTIFY_ICON_MESSAGE) {
    unsafe {
        let mut n: NOTIFYICONDATAW = mem::zeroed();
        n.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
        n.hWnd = h;
        n.uID = 1;
        n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        n.uCallbackMessage = WM_TRAY;
        n.hIcon = icon();
        for (d, s) in n.szTip.iter_mut().zip("Halo".encode_utf16()) {
            *d = s;
        }
        Shell_NotifyIconW(action, &n);
        DestroyIcon(n.hIcon);
    }
}

fn icon() -> HICON {
    const N: u32 = 32;
    let mut px = crate::icon::ring(N);
    // GDI 要 BGRA
    px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    unsafe {
        let color = CreateBitmap(N as i32, N as i32, 1, 32, px.as_ptr() as _);
        let mask = CreateBitmap(N as i32, N as i32, 1, 1, ptr::null());
        let i = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color });
        DeleteObject(color as _);
        DeleteObject(mask as _);
        i
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY if l as u32 == WM_RBUTTONUP => menu(h, None),
        WM_TRAY if l as u32 == WM_LBUTTONUP => toggle_window(),
        WM_MENU => menu(h, Some((w as i32, l as i32))),
        WM_HOTKEY => match w as i32 {
            SHOW => toggle_window(),
            GRAY => toggle_filter(),
            _ => {}
        },
        WM_TIMER => auto_hide_tick(),
        // 檔案總管重新啟動後，托盤圖示要再放一次
        _ if msg != 0 && msg == RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) => tray(h, NIM_ADD),
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

fn run(shared: Arc<Shared>, send: Box<dyn Fn(Act)>) {
    // 這條執行緒沒有文字輸入；開著中文輸入法會收不到真正的按鍵
    unsafe { ImmDisableIME(0) };
    let ini = match Ini::load(data_dir().join("hotkey.ini")) {
        Ok(i) => i,
        Err(e) => return message(&format!("无法读取 hotkey.ini：{e}")),
    };
    let h = unsafe {
        let inst = GetModuleHandleW(ptr::null());
        let class = wide("HaloTools");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
        RegisterClassW(&wc);
        CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, ptr::null_mut(), ptr::null_mut(), inst, ptr::null())
    };
    let auto_hide = ini.flag("auto_hide", false);
    shared.window.store(h as isize, Relaxed);
    STATE.set(Some(State { ini, window: h, shared, send, auto_hide, hidden_by_us: false, changed: Instant::now(), dismissed: None }));
    tray(h, NIM_ADD);
    unsafe { SetTimer(h, 1, 100, None) };
    for (id, key, name) in HOTKEYS {
        if let Some(Err(e)) = saved(key).map(|s| register(id, &s)) {
            message(&format!("{name}快捷键无效：{e}。请从 Halo 菜单重新设置。"));
        }
    }
    unsafe {
        let mut m: MSG = mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_syntax_from_original() {
        assert_eq!(parse_hotkey("^!k"), Some((MOD_CONTROL | MOD_ALT, b'K' as u32)));
        assert_eq!(parse_hotkey(" ^+K "), Some((MOD_CONTROL | MOD_SHIFT, b'K' as u32)));
        assert_eq!(parse_hotkey("#Space"), Some((MOD_WIN, VK_SPACE as u32)));
        assert_eq!(parse_hotkey("F2"), Some((0, VK_F2 as u32)));
        assert_eq!(parse_hotkey("!Numpad3"), Some((MOD_ALT, VK_NUMPAD3 as u32)));
        for bad in ["", "k", "^", "^!", "^F25", "^键", "Ctrl+K"] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_key_survives_saving() {
        for vk in 0..256 {
            if key_label(vk).is_some() {
                let t = to_text(MOD_CONTROL | MOD_WIN, vk);
                assert_eq!(parse_hotkey(&t), Some((MOD_CONTROL | MOD_WIN, vk)), "{t}");
            }
        }
        assert_eq!(to_text(MOD_CONTROL | MOD_ALT, b'K' as u32), "^!k");
        assert_eq!(pretty("#Space"), "Win+空格");
    }

    #[test]
    fn painting_apps() {
        assert!(is_painting_app("clipstudiopaint.exe", ""));
        assert!(is_painting_app("x.exe", "优动漫 PAINT"));
        assert!(!is_painting_app("chrome.exe", "新标签页"));
    }

    #[test]
    fn menu_covers_every_switch() {
        let ini = Ini::load(std::env::temp_dir().join("halo-no-such.ini")).unwrap();
        STATE.set(Some(State { ini, window: ptr::null_mut(), shared: Default::default(), send: Box::new(|_| {}), auto_hide: false, hidden_by_us: false, changed: Instant::now(), dismissed: None }));
        let l = Look { mode: Some(Mode::CspDirect), ready: true, view: vec![("dark_theme", true)], ..Default::default() };
        let m = build_menu(&l, false);
        let mut ids = vec![];
        fn walk(m: HMENU, ids: &mut Vec<i32>) {
            unsafe {
                for i in 0..GetMenuItemCount(m) {
                    let sub = GetSubMenu(m, i);
                    if sub.is_null() { ids.push(GetMenuItemID(m, i) as i32) } else { walk(sub, ids) }
                }
            }
        }
        walk(m.0, &mut ids);
        ids.retain(|i| *i > 0);
        for id in [SHOW, GRAY, HIDE, QUIT, TOGGLE, FILTER, CONNECT, FALLBACK, IMPORT, EXPORT, SETUP] {
            assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "{id}");
        }
        let acts: Vec<Act> = ids.iter().filter_map(|i| act_of(*i)).collect();
        for x in Mode::ALL {
            assert!(acts.contains(&Act::Mode(x)));
        }
        assert!(acts.contains(&Act::View("global_hotkeys")) && acts.contains(&Act::View("edge_hide")));
        assert!(!acts.contains(&Act::View("")));
        let dark = VIEWS + VIEW_ITEMS.iter().position(|v| v.0 == "dark_theme").unwrap() as i32;
        assert!(unsafe { GetMenuState(m.0, dark as u32, MF_BYCOMMAND) } & MF_CHECKED != 0);
        unsafe { DestroyMenu(m.0) };
    }
}
