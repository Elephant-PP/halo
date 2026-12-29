//! 托盤圖示、Halo 選單、快捷欄、各種快捷鍵、自動隱藏。
//! 都在自己的執行緒裡，取色器最小化或隱藏時照樣能用。

mod bar;
mod canvas;
mod chord;
mod dialog;
mod keys;

use crate::{app::TITLE, color::{Lch, Rgb}, config::{data_dir, Ini, SETTINGS}, filter::Filter, lang::{t, Lang}, link::Mode, palette::Swatch, quickbar, win::{wide, Window}};
use bar::Do;
use dialog::Dialog;
pub use keys::{ours, passable, Combo};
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
/// 兩鍵一起按的快捷鍵觸發了
const WM_CHORD: u32 = WM_APP + 3;
/// 主介面要求修改快捷鍵或錄製按鍵
const WM_ASK: u32 = WM_APP + 4;
/// 主視窗用不到的按鍵，轉交給繪畫軟體：wParam 是按鍵與修飾鍵，lParam 是對方的視窗
const WM_PASS: u32 = WM_APP + 5;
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
const BAR: i32 = 13;
const OPEN_BAR: i32 = 14;
const EDIT_BAR: i32 = 15;
const MODES: i32 = 100;
const VIEWS: i32 = 200;
/// 後面依序是跟隨系統、深色、淺色
const THEMES: i32 = 300;
/// 後面依序是跟隨系統、各種語言
const LANGS: i32 = 400;

/// 選單與快捷欄要交給主介面處理的項目。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Mode(Mode),
    /// 切換一個介面開關，內容是 Config.ini 的鍵名
    View(&'static str),
    /// 深色或淺色；`None` 跟隨系統
    Theme(Option<bool>),
    /// 介面語言；`None` 跟隨系統
    Language(Option<Lang>),
    Connect,
    Fallback,
    Csp5,
    Import,
    Export,
    Settings,
    /// 選定一個顏色
    Pick { lch: Lch, rgb: Rgb, rebase: bool },
    /// 正在拖曳選色
    Drag(Lch),
    /// 小幅調整，連按時合併
    Step(Lch),
    /// 拖曳結束
    Commit,
    Save,
    /// 打開下方面板的第幾個分頁
    Tab(u8),
    /// 打開自訂快捷欄的頁面
    EditBar,
    /// 錄到了快捷欄按鈕要代按的鍵
    Recorded(Combo),
    /// 只是請主介面更新狀態
    Refresh,
}

/// 選單與快捷欄要顯示的狀態，由主介面更新。
#[derive(Clone, PartialEq, Default)]
pub struct Look {
    pub mode: Option<Mode>,
    pub ready: bool,
    pub status: String,
    pub fallback: bool,
    pub csp5: bool,
    pub view: Vec<(&'static str, bool)>,
    pub theme: Option<bool>,
    pub lang: Option<Lang>,
    pub color: Option<Lch>,
    pub rgb: Rgb,
    pub prev: Rgb,
    /// 配色與明暗的基準
    pub base: Option<Lch>,
    pub recent: Vec<Rgb>,
    pub palette: Vec<Swatch>,
    pub palette_name: String,
    /// 下方面板開著的分頁
    pub tab: Option<u8>,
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
    bar: Mutex<quickbar::Config>,
    /// 呼出快捷欄的快捷鍵，給主介面顯示
    bar_key: Mutex<Option<Combo>>,
    keys: Arc<chord::Control>,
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
    pub fn start(bar: quickbar::Config, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, acts) = mpsc::channel();
        let shared = Arc::new(Shared { bar: Mutex::new(bar.clone()), ..Default::default() });
        shared.keys.everywhere.store(bar.everywhere, Relaxed);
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

    fn post(&self, msg: u32, w: usize, l: isize) {
        unsafe { PostMessageW(self.shared.window.load(Relaxed) as HWND, msg, w, l) };
    }

    /// 在螢幕座標處打開 Halo 選單。
    pub fn open_menu(&self, (x, y): (i32, i32)) {
        self.post(WM_MENU, x as usize, y as isize);
    }

    /// 更換快捷欄的內容。
    pub fn set_bar(&self, cfg: quickbar::Config) {
        self.shared.keys.everywhere.store(cfg.everywhere, Relaxed);
        *self.shared.bar.lock().unwrap() = cfg;
        self.shared.keys.refresh();
    }

    pub fn bar_key(&self) -> Option<Combo> {
        *self.shared.bar_key.lock().unwrap()
    }

    /// 打開修改快捷欄快捷鍵的視窗。
    pub fn ask_bar_key(&self) {
        self.post(WM_ASK, BAR as usize, 0);
    }

    /// 打開錄製按鍵的視窗，結果用 `Act::Recorded` 回報。
    pub fn record(&self) {
        self.post(WM_ASK, 0, 0);
    }

    /// 把主視窗用不到的按鍵交給繪畫軟體的視窗 `to`，例如 Ctrl+S。
    pub fn pass_on(&self, to: Window, key: u32, mods: u32) {
        self.post(WM_PASS, (mods as usize) << 16 | key as usize, to.0 as isize);
    }

    /// 告訴鍵盤監聽：是不是正在輸入框打字、另外綁定了哪個繪畫軟體。
    pub fn set_focus(&self, typing: bool, app: Option<&str>) {
        self.shared.keys.typing.store(typing, Relaxed);
        let mut a = self.shared.keys.app.lock().unwrap();
        if *a != app.unwrap_or_default() {
            *a = app.unwrap_or_default().to_owned();
            self.shared.keys.refresh();
        }
    }

    /// 結束前收掉托盤圖示與濾鏡。不等背景執行緒，它可能正在等我們。
    pub fn stop(&self) {
        let h = self.shared.window.swap(0, Relaxed) as HWND;
        self.shared.keys.stop();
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
    /// 兩鍵一起按的快捷鍵依序對應的編號
    pairs: Vec<i32>,
    /// 選單上次沒選就關閉的時間
    dismissed: Option<Instant>,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });
fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with_borrow_mut(|s| s.as_mut().map(f))
}

const HOTKEYS: [(i32, &str, &str); 3] =
    [(SHOW, "toggle_minimize_hotkey", "切换窗口"), (GRAY, "toggle_filter_hotkey", "黑白滤镜"), (BAR, "quick_bar_hotkey", "快捷栏")];

static DARK: AtomicBool = AtomicBool::new(true);

/// 選單、對話框跟著主介面的深淺色。
pub fn set_dark(on: bool) {
    DARK.store(on, Relaxed);
}

fn dark() -> bool {
    DARK.load(Relaxed)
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
        message(tr!("无法启用黑白滤镜。"));
    }
}

fn is_painting_app(exe: &str, title: &str) -> bool {
    matches!(exe, "clipstudiopaint.exe" | "sai2.exe" | "sai.exe" | "photoshop.exe")
        || ["PaintTool SAI", "CLIP STUDIO PAINT", "优动漫"].iter().any(|k| title.contains(k))
}

/// 是不是繪畫軟體的視窗；`bound` 是使用者另外綁定的程式。
pub fn is_painting(w: Window, bound: Option<&str>) -> bool {
    let exe = w.exe();
    is_painting_app(&exe, &w.title()) || !exe.is_empty() && bound == Some(&exe)
}

/// 開著而且沒有最小化的繪畫軟體。
pub fn painting_window(bound: Option<&str>) -> Option<Window> {
    Window::largest(|w| !w.minimized() && is_painting(w, bound))
}

/// 把焦點交給 `w`，等它真的到了最前面。
fn hand_over(w: Window) -> bool {
    w.focus();
    let there = (0..30).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        Window::foreground().is_some_and(|f| f.pid() == w.pid())
    });
    std::thread::sleep(Duration::from_millis(30)); // 讓它處理完切換視窗的訊息
    there
}

/// 只有開著自動隱藏時，才需要定時看最前面是哪個程式。
fn watch_front() {
    if let Some((h, on)) = with(|s| (s.window, s.auto_hide)) {
        unsafe { if on { SetTimer(h, 1, 100, None); } else { KillTimer(h, 1); } }
    }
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
        message(&tr!("无法写入 hotkey.ini：{0}", e));
    }
}

/// 設定檔裡的快捷鍵。快捷欄沒設定過時用 X + C，清除過則是空白。
fn hotkey_text(id: i32) -> Option<String> {
    let key = HOTKEYS.iter().find(|h| h.0 == id)?.1;
    let text = with(|s| s.ini.get(SETTINGS, key).map(str::to_owned)).flatten();
    text.or((id == BAR).then(|| "x&c".to_owned())).filter(|s| !s.is_empty())
}

fn hotkey(id: i32) -> Option<Combo> {
    hotkey_text(id).and_then(|s| Combo::parse(&s))
}

fn main_window() -> HWND {
    with(|s| s.window).unwrap_or(ptr::null_mut())
}

/// 向系統登記一組快捷鍵。
fn register(id: i32, c: Combo) -> Result<(), String> {
    unsafe {
        UnregisterHotKey(main_window(), id);
        if RegisterHotKey(main_window(), id, c.mods | MOD_NOREPEAT, c.key) == 0 {
            return Err(tr!("“{0}”已被其他程序占用", c.pretty()));
        }
    }
    Ok(())
}

/// 依設定登記所有快捷鍵，回傳無效的說明。兩鍵一起按的交給鍵盤監聽。
fn register_all() -> Vec<String> {
    let (mut pairs, mut errors) = (vec![], vec![]);
    for (id, _, name) in HOTKEYS {
        unsafe { UnregisterHotKey(main_window(), id) };
        let Some(text) = hotkey_text(id) else { continue };
        match Combo::parse(&text).filter(|c| c.usable()) {
            None => errors.push(tr!("{0}快捷键无效：无法识别“{1}”。请从 Halo 菜单重新设置。", t(name), text)),
            Some(c) if c.is_pair() => pairs.push((id, c)),
            Some(c) => if let Err(e) = register(id, c) {
                errors.push(tr!("{0}快捷键无效：{1}。请从 Halo 菜单重新设置。", t(name), e));
            },
        }
    }
    let label = hotkey(BAR);
    with(|s| {
        s.pairs = pairs.iter().map(|p| p.0).collect();
        *s.shared.keys.chords.lock().unwrap() = pairs.into_iter().map(|p| p.1).collect();
        *s.shared.bar_key.lock().unwrap() = label;
        s.shared.keys.refresh();
        (s.send)(Act::Refresh);
    });
    errors
}

/// 錄製按鍵、開著選單時，暫停監聽快捷鍵。
fn paused<T>(f: impl FnOnce() -> T) -> T {
    let set = |on| with(|s| {
        s.shared.keys.paused.store(on, Relaxed);
        s.shared.keys.refresh();
    });
    set(true);
    let out = f();
    set(false);
    out
}

fn ask_hotkey(id: i32) {
    let (_, key, name) = *HOTKEYS.iter().find(|h| h.0 == id).expect("只會傳入表中的編號");
    let others: Vec<_> = HOTKEYS.iter().filter(|h| h.0 != id).filter_map(|h| Some((hotkey(h.0)?, t(h.2)))).collect();
    // 錄製時先停用現有的快捷鍵，不然按下去會被攔走
    for k in HOTKEYS {
        unsafe { UnregisterHotKey(main_window(), k.0) };
    }
    let check = move |text: &str| {
        if let Some(c) = Combo::parse(text) {
            if let Some(o) = others.iter().find(|o| o.0.same(c)) {
                return Err(tr!("“{0}”已经用于{1}", c.pretty(), o.1));
            }
            if !c.is_pair() {
                register(id, c)?;
            }
        }
        with(|s| s.ini.set(SETTINGS, key, text));
        Ok(())
    };
    let old = hotkey(id).unwrap_or_default();
    let changed = paused(|| dialog::run(Dialog::hotkey(&tr!("{0}快捷键", t(name)), old, dark(), Box::new(check))));
    register_all();
    if changed {
        save();
    }
}

/// 錄製快捷欄按鈕要代按的鍵，結果交給主介面。
fn record_button() {
    let got = std::rc::Rc::new(std::cell::Cell::new(None));
    let g = got.clone();
    let ok = paused(|| dialog::run(Dialog::button(dark(), Box::new(move |t| { g.set(Combo::parse(t)); Ok(()) }))));
    if let Some(c) = got.get().filter(|_| ok) {
        tell(Act::Recorded(c));
    }
}

// ---------------------------------------------------------------- 快捷欄

fn tell(a: Act) {
    with(|s| (s.send)(a));
}

fn snapshot() -> (Look, bool, bool) {
    with(|s| (s.shared.look.lock().unwrap().clone(), s.shared.gray.load(Relaxed), s.auto_hide)).unwrap_or_default()
}

/// 快捷欄開著而且會自動關閉時，Esc 也可以關掉它。
fn bar_state(esc: bool) {
    with(|s| {
        s.shared.keys.esc.store(esc, Relaxed);
        s.shared.keys.refresh();
    });
}

/// 在 `at` 呼出快捷欄；已經開著而且滑鼠就在上面時關閉。
fn toggle_bar(at: (i32, i32)) {
    if with(|s| s.shared.keys.paused.load(Relaxed)) != Some(false) {
        return;
    }
    if bar::covers(at) {
        return bar::close();
    }
    let Some(cfg) = with(|s| s.shared.bar.lock().unwrap().clone()) else { return };
    tell(Act::Refresh); // 視窗隱藏時也更新一次狀態
    let (look, gray, hide) = snapshot();
    bar::open(at, cfg, look, gray, hide);
}

fn tab_of(id: &str) -> Option<u8> {
    ["tab_palette", "tab_harmony", "tab_ramp", "tab_oil", "tab_water"].iter().position(|t| *t == id).map(|i| i as u8)
}

fn mode_of(id: &str) -> Option<Mode> {
    ["mode_csp", "mode_pick", "mode_udm", "mode_sai2", "mode_sai1", "mode_ps"].iter().position(|t| *t == id).map(|i| Mode::ALL[i])
}

/// 交給主介面處理的功能。
fn item_act(id: &'static str) -> Option<Act> {
    Some(match id {
        "save" => Act::Save,
        "import" => Act::Import,
        "export" => Act::Export,
        "settings" => Act::Settings,
        "connect" => Act::Connect,
        "fallback" => Act::Fallback,
        "csp5" => Act::Csp5,
        _ => return tab_of(id).map(Act::Tab).or(mode_of(id).map(Act::Mode))
            .or((id == "global_hotkeys" || VIEW_ITEMS.iter().any(|v| v.0 == id)).then_some(Act::View(id))),
    })
}

#[cfg(test)]
fn item_known(id: &'static str) -> bool {
    matches!(id, "gray" | "window" | "auto_hide" | "menu") || item_act(id).is_some()
}

/// 執行快捷欄上點到的功能。
fn perform(d: Do) {
    match d {
        Do::Act(a) => tell(a),
        Do::Customize => {
            wake_window();
            tell(Act::EditBar);
        }
        Do::Keys(c) => press_keys(c),
        Do::Item("gray") => toggle_filter(),
        Do::Item("window") => toggle_window(),
        Do::Item("auto_hide") => choose(HIDE),
        Do::Item("menu") => menu(main_window(), Some(crate::win::cursor())),
        Do::Item(id) => if let Some(a) = item_act(id) {
            // 要看得到主視窗才有意義的功能；其餘的隱藏著也能處理
            if matches!(a, Act::Tab(_) | Act::Settings | Act::Import | Act::Export | Act::View("embed_csp" | "show_palette")) {
                wake_window();
            }
            tell(a);
        },
    }
}

/// 替使用者按下繪畫軟體的快捷鍵。
fn press_keys(c: Combo) {
    let ours = Window::foreground().is_none_or(|w| w.pid() == std::process::id());
    if ours {
        // Halo 自己在最前面：先把焦點交給繪畫軟體
        let bound = with(|s| s.shared.keys.app.lock().unwrap().clone()).unwrap_or_default();
        if !painting_window(Some(&bound)).is_some_and(hand_over) {
            return;
        }
    }
    crate::win::send_keys(c.mods, c.key);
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
    let key = |i: usize| hotkey(HOTKEYS[i].0).map(Combo::pretty);
    let on = |k: &str| l.view.iter().any(|v| v.0 == k && v.1);
    let m = Menu::new();
    let name = l.mode.map_or("", Mode::name);
    m.item(0, &tr!("{0}：{1}", name, if l.ready { tr!("已连接") } else { tr!("未连接") }), false, false);
    m.line();
    m.sub(tr!("连接"), |m| {
        for (i, x) in Mode::ALL.into_iter().enumerate() {
            m.item(MODES + i as i32, x.name(), l.mode == Some(x), true);
        }
        match l.mode {
            Some(Mode::CspDirect) => {
                m.line();
                m.item(CONNECT, if l.ready { tr!("检查连接") } else { tr!("立即连接") }, false, true);
                m.item(FALLBACK, tr!("兼容模式"), l.fallback, true);
            }
            Some(Mode::Pick) => {
                m.line();
                m.item(CSP5, tr!("兼容 CSP 5.0"), l.csp5, true);
            }
            _ => {}
        }
    });
    m.sub(tr!("界面"), |m| {
        for (i, (k, label)) in VIEW_ITEMS.into_iter().enumerate() {
            let ok = match k {
                "" => { m.line(); continue }
                "dark_theme" => {
                    let themes = [(None, tr!("跟随系统")), (Some(true), tr!("深色")), (Some(false), tr!("浅色"))];
                    m.sub(tr!("外观"), |m| for (n, (x, name)) in themes.into_iter().enumerate() {
                        m.item(THEMES + n as i32, name, l.theme == x, true);
                    });
                    m.sub(tr!("语言"), |m| {
                        m.item(LANGS, &tr!("跟随系统（{0}）", Lang::system().name()), l.lang.is_none(), true);
                        for x in Lang::ALL {
                            m.item(LANGS + 1 + x as i32, x.name(), l.lang == Some(x), true);
                        }
                    });
                    continue;
                }
                "embed_csp" => matches!(l.mode, Some(Mode::CspDirect | Mode::Pick)),
                "dynamic_colorwheel_color" => on("enable_color_wheel"),
                _ => true,
            };
            m.item(VIEWS + i as i32, t(label), on(k), ok);
        }
    });
    m.sub(tr!("色板"), |m| {
        m.item(IMPORT, tr!("导入…"), false, true);
        m.item(EXPORT, tr!("导出…"), false, true);
    });
    m.sub(tr!("工具"), |m| {
        let with_key = |s: &str, i| key(i).map_or(s.to_owned(), |k| format!("{s}\t{k}"));
        m.item(TOGGLE, &with_key(tr!("显示 / 隐藏窗口"), 0), false, true);
        m.item(FILTER, &with_key(tr!("黑白滤镜"), 1), gray, true);
        m.item(HIDE, tr!("离开绘画软件时自动隐藏"), hide, true);
        m.line();
        m.item(OPEN_BAR, &with_key(tr!("呼出快捷栏"), 2), false, true);
        m.item(EDIT_BAR, tr!("自定义快捷栏"), false, true);
    });
    m.sub(tr!("快捷键"), |m| {
        for (i, h) in HOTKEYS.into_iter().enumerate() {
            m.item(h.0, &format!("{}…\t{}", t(h.2), key(i).unwrap_or(tr!("未设置").into())), false, true);
        }
        m.item(VIEWS + VIEW_ITEMS.len() as i32, tr!("全局调色快捷键"), on("global_hotkeys"), true);
    });
    m.line();
    m.item(SETUP, tr!("设置与说明"), false, true);
    m.item(QUIT, tr!("退出"), false, true);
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
        EDIT_BAR => Act::EditBar,
        _ if id >= LANGS => Act::Language((id > LANGS).then(|| Lang::ALL.get((id - LANGS - 1) as usize).copied()).flatten()),
        _ if id >= THEMES => Act::Theme([None, Some(true), Some(false)].get((id - THEMES) as usize).copied().flatten()),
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
        let pick = paused(|| TrackPopupMenu(m.0, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, 0, h, ptr::null()));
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
    if matches!(pick, SHOW | GRAY | BAR) {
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
        SHOW | GRAY | BAR => ask_hotkey(pick),
        OPEN_BAR => toggle_bar(crate::win::cursor()),
        TOGGLE => toggle_window(),
        FILTER => toggle_filter(),
        HIDE => {
            let restore = with(|s| {
                s.auto_hide = !s.auto_hide;
                s.ini.set(SETTINGS, "auto_hide", s.auto_hide as u8);
                !s.auto_hide && mem::take(&mut s.hidden_by_us)
            });
            watch_front();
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

/// 按下了某個快捷鍵。
fn pressed(id: i32, at: (i32, i32)) {
    match id {
        SHOW => toggle_window(),
        GRAY => toggle_filter(),
        BAR => toggle_bar(at),
        _ => {}
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY if l as u32 == WM_RBUTTONUP => menu(h, None),
        WM_TRAY if l as u32 == WM_LBUTTONUP => toggle_window(),
        WM_MENU => menu(h, Some((w as i32, l as i32))),
        WM_HOTKEY => pressed(w as i32, crate::win::cursor()),
        WM_CHORD if w == chord::ESC => bar::close(),
        WM_CHORD => if let Some(id) = with(|s| s.pairs.get(w).copied()).flatten() { pressed(id, chord::unpack(l)) },
        WM_ASK if dialog::focus_open() => {}
        WM_ASK if w == 0 => record_button(),
        WM_ASK => ask_hotkey(w as i32),
        WM_PASS => if hand_over(Window(l as HWND)) { crate::win::repeat_keys((w >> 16) as u32, w as u16 as u32); },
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
        Err(e) => return message(&tr!("无法读取 hotkey.ini：{0}", e)),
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
    let keys = shared.keys.clone();
    STATE.set(Some(State { ini, window: h, shared, send, auto_hide, hidden_by_us: false, changed: Instant::now(), pairs: vec![], dismissed: None }));
    tray(h, NIM_ADD);
    watch_front();
    keys.start(h, WM_CHORD);
    for e in register_all() {
        message(&e);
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
    fn painting_apps() {
        assert!(is_painting_app("clipstudiopaint.exe", ""));
        assert!(is_painting_app("x.exe", "优动漫 PAINT"));
        assert!(!is_painting_app("chrome.exe", "新标签页"));
    }

    #[test]
    fn menu_covers_every_switch() {
        let ini = Ini::load(std::env::temp_dir().join("halo-no-such.ini")).unwrap();
        STATE.set(Some(State { ini, window: ptr::null_mut(), shared: Default::default(), send: Box::new(|_| {}), auto_hide: false, hidden_by_us: false, changed: Instant::now(), pairs: vec![], dismissed: None }));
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
        for id in [SHOW, GRAY, BAR, OPEN_BAR, EDIT_BAR, HIDE, QUIT, TOGGLE, FILTER, CONNECT, FALLBACK, IMPORT, EXPORT, SETUP] {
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
