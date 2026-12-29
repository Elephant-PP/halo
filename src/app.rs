//! 主介面。

mod bar_page;
mod mix;

use crate::{
    color::{clamp_to_gamut, from_rgb, hex, l_to_lr, lr_to_l, parse_hex, to_rgb, Hue, Lch, Rgb, ACHROMATIC, CHROMA_MAX},
    config::{data_dir, Ini, SETTINGS},
    dock::Dock,
    embed::{self, Embed, Grab, Place},
    harmony::{ramp, SCHEMES},
    help,
    hotkeys::Hotkeys,
    lang::{self, t, Lang},
    link::{self, store::Store, Cmd, Event, Mode, Options, SharedIni, Status},
    palette::{self, Library, Palette, Swatch},
    quickbar,
    tools::{self, Act, Look, Tools},
    widgets::{self as w, icon_button, Icon, Tip},
    win::{self, Window},
};
use eframe::egui::{self, pos2, vec2, Align, Color32, Context, FontData, FontFamily, Key, Layout, Margin, Rect, RichText, Sense, Ui, UiBuilder, ViewportCommand};
use std::{
    cell::RefCell, path::PathBuf, rc::{Rc, Weak},
    sync::{atomic::{AtomicIsize, Ordering}, mpsc::{self, Receiver, Sender}, Arc, Mutex},
    time::{Duration, Instant},
};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_CONTROL;

pub const TITLE: &str = "Halo";
/// 視窗最小的寬與高（邏輯像素）。
pub const MIN_SIZE: [f32; 2] = [200.0, 170.0];
const ROW: f32 = 22.0;
/// 下方面板的預設與最小高度。
const PALETTE_H: f32 = 156.0;
const PALETTE_MIN: f32 = 74.0;
/// 混色要有地方塗，面板另外記一個高度。
const MIX_H: f32 = 232.0;
const GAP: f32 = 6.0;
/// 左右兩側與底部留給拉伸視窗的寬度
const SIDE: f32 = 8.0;
const GRIP: f32 = 14.0;
/// 標題列的下緣
const TITLE_END: f32 = 30.0;
const PLANE_MIN: f32 = 72.0;
/// 空間不夠時先壓低下方面板，取色面板盡量保有這個高度。
const PLANE_GOOD: f32 = 110.0;
const NOTICE: Duration = Duration::from_secs(8);
/// 顏色停留這麼久才算「用過」
const SETTLE: Duration = Duration::from_millis(1000);
const RECENT: usize = 16;

/// 主視窗，給其他執行緒通知用。
static MAIN: AtomicIsize = AtomicIsize::new(0);

/// 有新的事要處理。視窗看得到就重畫，隱藏時改用視窗訊息。
fn poke(ctx: &Context) {
    ctx.request_repaint();
    win::tick(MAIN.load(Ordering::Relaxed));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    Lc,
    Hc,
    L,
    C,
    H,
}
const AXES: [Axis; 5] = [Axis::Lc, Axis::Hc, Axis::L, Axis::C, Axis::H];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Palette,
    Harmony,
    Ramp,
    Oil,
    Water,
}

impl Tab {
    const ALL: [(Tab, &str); 5] = [(Tab::Palette, "色板"), (Tab::Harmony, "配色"), (Tab::Ramp, "明暗"), (Tab::Oil, "油彩"), (Tab::Water, "水彩")];
    fn mixes(self) -> bool {
        matches!(self, Tab::Oil | Tab::Water)
    }
}

/// 顯示相關的開關，鍵名與原版 Config.ini 相同（後五個是新的）。
#[derive(Clone, Debug, PartialEq)]
struct View {
    simple: bool,
    vertical: bool,
    slider_only: bool,
    wheel: bool,
    wheel_follow: bool,
    global_hotkeys: bool,
    /// 目前實際用的是不是深色，由 `theme` 決定
    dark: bool,
    square: bool,
    dock: bool,
    palette: bool,
    embed: bool,
    /// 使用者指定的深色或淺色、介面語言；`None` 跟隨系統
    theme: Option<bool>,
    lang: Option<Lang>,
}

impl View {
    fn fields(&mut self) -> [(&'static str, &mut bool); 11] {
        [
            ("simple_ui", &mut self.simple),
            ("vertical_pickers", &mut self.vertical),
            ("slider_only", &mut self.slider_only),
            ("enable_color_wheel", &mut self.wheel),
            ("dynamic_colorwheel_color", &mut self.wheel_follow),
            ("global_hotkeys", &mut self.global_hotkeys),
            ("dark_theme", &mut self.dark),
            ("square_window", &mut self.square),
            ("edge_hide", &mut self.dock),
            ("show_palette", &mut self.palette),
            ("embed_csp", &mut self.embed),
        ]
    }
    fn load(ini: &Ini) -> Self {
        let mut v = Self {
            simple: true, vertical: false, slider_only: false, wheel: false, wheel_follow: false, global_hotkeys: false,
            dark: true, square: false, dock: false, palette: true, embed: false, theme: None,
            lang: language(ini),
        };
        for (k, b) in v.fields() {
            *b = ini.flag(k, *b);
        }
        v.theme = match ini.get(SETTINGS, "theme") {
            Some("dark") => Some(true),
            Some("light") => Some(false),
            Some(_) => None,
            // 2.6 以前沒有「跟隨系統」，預設是深色；特地改成淺色的就照舊
            None => (!v.dark).then_some(false),
        };
        v.dark = v.is_dark();
        v
    }
    fn is_dark(&self) -> bool {
        self.theme.unwrap_or_else(win::system_dark)
    }
    fn language(&self) -> Lang {
        self.lang.unwrap_or_else(Lang::system)
    }
}

fn language(ini: &Ini) -> Option<Lang> {
    ini.get(SETTINGS, "language").and_then(Lang::from_code)
}

/// 目前顏色。`rgb` 是真正送出去的 8-bit 值，從軟體收到什麼就保留什麼，不會變成近似色。
#[derive(Clone, Copy, Debug)]
struct Current {
    lch: Lch,
    rgb: Rgb,
}

impl Current {
    fn from_rgb(rgb: Rgb) -> Self {
        Self { lch: from_rgb(rgb), rgb }
    }
    fn set(&mut self, c: Lch) {
        self.lch = clamp_to_gamut(c);
        self.rgb = to_rgb(self.lch);
    }
    fn adopt(&mut self, rgb: Rgb) {
        if rgb == self.rgb {
            return;
        }
        let mut c = from_rgb(rgb);
        if c.c < ACHROMATIC {
            c.h = self.lch.h; // 黑白灰沒有色相，記住原本的
        }
        *self = Self { lch: c, rgb };
    }
}

#[derive(PartialEq)]
enum EditKind {
    NewPalette,
    RenamePalette,
    RenameSwatch(usize),
    DeletePalette,
}
struct Edit {
    kind: EditKind,
    text: String,
    focus: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Dialog {
    Import,
    Export,
}

pub struct App {
    ini: SharedIni,
    link: Sender<Cmd>,
    events: Receiver<Event>,
    keys: (Sender<u8>, Receiver<u8>),
    view: View,
    opt: Options,
    cur: Current,
    prev: Rgb,
    /// 配色與明暗的基準；點選其中的色塊時不變，方便來回比較
    base: Lch,
    hex: String,
    focus: Axis,
    /// 拖曳開始時的彩度：經過色域較窄的地方會暫時降低，離開後恢復
    want_c: Option<f64>,
    commit_at: Option<Instant>,
    tab_key: Option<bool>,
    lib: Library,
    tab: Tab,
    edit: Option<Edit>,
    status: Status,
    notice: Option<(bool, String, Instant)>,
    settings: bool,
    dialog: Option<Dialog>,
    hotkeys: Option<Hotkeys>,
    tools: Tools,
    /// 左上角的徽標，依顯示比例產生
    logo: Option<egui::TextureHandle>,
    dock: Dock,
    embed: Embed,
    /// 嵌入時由我們自己處理的搬動與縮放
    grab: Option<Grab>,
    /// 嵌入時平常不拿焦點，需要打字時才拿
    typing: bool,
    /// 為了打字而拿走鍵盤時，原本在最前面的繪畫軟體
    lender: Option<Window>,
    placed_in: Option<Place>,
    mix: mix::Mixer,
    /// 下方面板想要的高度（混色分頁另計），與上一格實際顯示的高度
    panel_h: f32,
    mix_h: f32,
    panel: Option<f32>,
    /// 取色面板加下方面板的總高度
    room: f32,
    /// 為了展開面板而增加的高度、往上移的距離（像素），收起時還原
    fold: (i32, i32),
    /// 其中有多少是切到混色分頁時多加的，切回去時還原
    mix_grown: i32,
    /// 剛按下展開，幾格之內應該要看到面板
    expect_panel: u8,
    /// 正在拖曳排序的色塊
    moving: Option<usize>,
    /// 最近用過的顏色，新的在前面
    recent: Vec<Rgb>,
    /// 到這個時間還沒換色，就記進最近用過的顏色
    settle: Option<Instant>,
    bar: quickbar::Config,
    bar_path: PathBuf,
    page: bar_page::Page,
    undo: Option<Library>,
    window: Option<Window>,
    placed: Option<([i32; 4], Instant)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let dir = data_dir();
        let path = dir.join("Config.ini");
        let ini = Ini::load(&path);
        // 其他部分一啟動就會用到文字，語言要最先決定
        lang::set(ini.as_ref().ok().and_then(language).unwrap_or_else(Lang::system));
        let (lib, lib_notice) = Library::load(dir.join("palettes.json"));
        let notice = ini.as_ref().err().map(|e| tr!("无法读取 Config.ini：{0}", e)).or(lib_notice);
        // 讀取失敗時改用另一個檔名，不碰讀不懂的原檔
        let ini = ini.or_else(|_| Ini::load(dir.join("Config.new.ini"))).expect("不存在的檔案視為空白設定");
        let ini: SharedIni = Arc::new(Mutex::new(ini));
        let opt = options(&ini.lock().unwrap());
        let ctx = cc.egui_ctx.clone();
        let (tx, rx) = link::spawn(opt, ini.clone(), Store::new(&dir), Box::<link::door::Local>::default(), move || poke(&ctx));
        load_fonts(&cc.egui_ctx);
        let mut app = Self::build(ini, lib, tx, rx);
        let ctx = cc.egui_ctx.clone();
        let (bar, bar_notice) = quickbar::Config::load(&dir.join("quickbar.json"));
        (app.bar, app.bar_path) = (bar, dir.join("quickbar.json"));
        tools::set_dark(app.view.dark);
        app.tools = Tools::start(app.bar.clone(), move || poke(&ctx));
        if let Some(n) = notice.or(bar_notice) {
            app.say(false, n);
        }
        app.apply_view(&cc.egui_ctx);
        app
    }

    fn build(ini: SharedIni, lib: Library, link: Sender<Cmd>, events: Receiver<Event>) -> Self {
        let (view, opt) = {
            let i = ini.lock().unwrap();
            (View::load(&i), options(&i))
        };
        let (tab, panel_h, mix_h, fold, mix_grown) = {
            let i = ini.lock().unwrap();
            let n = |k| i.parse::<i32>("panel", k).unwrap_or(0).max(0);
            let h = |k, default| i.parse("panel", k).filter(|h| (PALETTE_MIN..=2000.0).contains(h)).unwrap_or(default);
            let tab = Tab::ALL[(n("tab") as usize).min(Tab::ALL.len() - 1)].0;
            (tab, h("height", PALETTE_H), h("mix_height", MIX_H), (n("grown"), n("raised")), n("mix_grown"))
        };
        let start = Current::from_rgb([200, 96, 72]);
        let recent = ini.lock().unwrap().get("recent", "colors").map(|s| s.split(',').filter_map(parse_hex).take(RECENT).collect()).unwrap_or_default();
        Self {
            ini, link, events, view, opt, lib,
            keys: mpsc::channel(),
            cur: start, prev: start.rgb, base: start.lch, hex: hex(start.rgb),
            focus: Axis::Lc, want_c: None, commit_at: None, tab_key: None,
            tab, edit: None, mix: Default::default(), panel_h, mix_h, panel: None, room: 0.0, fold, mix_grown, expect_panel: 0, moving: None, undo: None,
            recent, settle: None, bar: Default::default(), bar_path: PathBuf::new(), page: Default::default(),
            status: connecting(), notice: None, settings: false, dialog: None,
            hotkeys: None, tools: Default::default(), logo: None, dock: Default::default(),
            embed: Default::default(), grab: None, typing: false, lender: None, placed_in: None, window: None, placed: None,
        }
    }

    // ------------------------------------------------------------ 狀態

    fn say(&mut self, ok: bool, text: impl Into<String>) {
        self.notice = Some((ok, text.into(), Instant::now()));
        self.undo = None; // 撤銷只屬於它自己的那則訊息
    }

    fn send(&mut self, done: bool) {
        let _ = self.link.send(Cmd::Color { rgb: self.cur.rgb, done });
        if done {
            self.commit_at = None;
        }
    }

    fn refresh(&mut self, rebase: bool) {
        self.hex = hex(self.cur.rgb);
        self.settle = Some(Instant::now() + SETTLE);
        if rebase {
            self.base = self.cur.lch;
        }
    }

    /// 直接選定一個顏色（色板、配色、HEX）。
    fn choose(&mut self, c: Current, rebase: bool) {
        if c.rgb == self.cur.rgb {
            return;
        }
        self.prev = self.cur.rgb;
        let hue = self.cur.lch.h;
        self.cur = c;
        if self.cur.lch.c < ACHROMATIC {
            self.cur.lch.h = hue;
        }
        self.refresh(rebase);
        self.send(true);
    }

    /// 面板、滑桿、鍵盤的連續調整。
    fn adjust(&mut self, c: Lch) {
        if self.commit_at.is_none() && self.want_c.is_none() {
            self.prev = self.cur.rgb;
        }
        self.cur.set(c);
        self.refresh(true);
        self.send(false);
    }

    fn nudge(&mut self, dl: f64, dc: f64, dh: f64) {
        let c = self.cur.lch;
        let l = if dl == 0.0 { c.l } else { lr_to_l((l_to_lr(c.l) + dl).clamp(0.0, 1.0)) };
        self.adjust(Lch::new(l, c.c + dc, c.h + dh));
        // 連按時合併，停下來才算完成
        self.commit_at = Some(Instant::now() + Duration::from_millis(150));
    }

    fn key(&mut self, k: u8) {
        match k {
            b'A' => self.nudge(-0.01, 0.0, 0.0),
            b'D' => self.nudge(0.01, 0.0, 0.0),
            b'S' => self.nudge(0.0, -0.005, 0.0),
            b'W' => self.nudge(0.0, 0.005, 0.0),
            b'Q' => self.nudge(0.0, 0.0, -2.0),
            b'E' => self.nudge(0.0, 0.0, 2.0),
            _ => {}
        }
    }

    fn drain(&mut self) {
        if self.settle.is_some_and(|t| t <= Instant::now()) {
            self.settle = None;
            let c = self.cur.rgb;
            self.recent.retain(|r| *r != c);
            self.recent.insert(0, c);
            self.recent.truncate(RECENT);
        }
        while let Ok(k) = self.keys.1.try_recv() {
            self.key(k);
        }
        while let Ok(e) = self.events.try_recv() {
            match e {
                // 正在拖曳時忽略軟體回報，免得兩邊拉扯
                Event::Color(rgb) if self.want_c.is_none() && self.commit_at.is_none() => {
                    if rgb != self.cur.rgb {
                        self.prev = self.cur.rgb;
                        self.cur.adopt(rgb);
                        self.refresh(true);
                    }
                }
                Event::Color(_) => {}
                Event::Status(s) => self.status = s,
                Event::Notice { ok, text } => {
                    self.say(ok, text);
                    self.apply_embed(); // 可能剛綁定了另一個視窗
                }
            }
        }
        if self.commit_at.is_some_and(|t| t <= Instant::now()) {
            self.send(true);
        }
        if self.notice.as_ref().is_some_and(|n| n.2.elapsed() > NOTICE) {
            self.notice = None;
        }
        if self.notice.is_none() {
            self.undo = None;
        }
        let gray = self.tools.gray();
        if gray != self.opt.screen_untrusted {
            self.opt.screen_untrusted = gray;
            let _ = self.link.send(Cmd::Apply(self.opt));
        }
    }

    /// 把開關寫進設定檔並立即生效。
    fn apply_view(&mut self, ctx: &Context) {
        self.view.dark = self.view.is_dark();
        {
            let mut ini = self.ini.lock().unwrap();
            for (k, b) in self.view.fields() {
                ini.set(SETTINGS, k, *b);
            }
            ini.set(SETTINGS, "theme", self.view.theme.map_or("auto", |d| if d { "dark" } else { "light" }));
            ini.set(SETTINGS, "language", self.view.lang.map_or("auto", Lang::code));
        }
        self.save_ini();
        style(ctx, self.view.dark);
        tools::set_dark(self.view.dark);
        self.speak(ctx, self.view.language());
        if let Some(h) = self.window.filter(|_| self.embed.host().is_none()) {
            h.square_corners(self.view.square);
        }
        self.apply_embed();
        if self.view.global_hotkeys && self.hotkeys.is_none() {
            let (tx, ctx) = (self.keys.0.clone(), ctx.clone());
            let (h, failed) = Hotkeys::start(move |k| {
                let _ = tx.send(k);
                ctx.request_repaint();
            });
            self.hotkeys = Some(h);
            if !failed.is_empty() {
                let list = failed.chars().map(String::from).collect::<Vec<_>>().join(" / ");
                self.say(false, tr!("Ctrl+Alt+Shift+{0} 已被其他程序占用", list));
            }
        } else if !self.view.global_hotkeys {
            self.hotkeys = None;
        }
    }

    /// 換介面語言。
    fn speak(&mut self, ctx: &Context, new: Lang) {
        let old = lang::now();
        if new == old {
            return;
        }
        lang::set(new);
        load_fonts(ctx);
        // 連接狀態是之前寫好的文字，跟著換過來；訊息就不留了
        if let Some(s) = lang::again(&self.status.text, old) {
            self.status.text = s.into();
        }
        self.notice = None;
    }

    /// Windows 換了深淺色或顯示語言：沒有特別指定的就跟著換。
    fn follow_system(&mut self, ctx: &Context) {
        if self.view.is_dark() != self.view.dark || self.view.language() != lang::now() {
            self.apply_view(ctx);
            ctx.request_repaint();
        }
    }

    fn apply_options(&mut self) {
        {
            let mut ini = self.ini.lock().unwrap();
            self.opt.mode.to_ini(&mut ini);
            ini.set(SETTINGS, "support_csp5", self.opt.csp5);
            ini.set(SETTINGS, "companion_fallback_mode", self.opt.fallback);
            ini.set(SETTINGS, "custom_key", self.opt.key as char);
        }
        self.save_ini();
        self.apply_embed();
        let _ = self.link.send(Cmd::Apply(self.opt));
    }

    /// 可以嵌入的程式：CSP 直連固定是 CSP，通用模式是已綁定的那個。
    fn embed_target(&self) -> Option<String> {
        match self.opt.mode {
            Mode::CspDirect => Some(link::door::CSP.into()),
            Mode::Pick => self.ini.lock().unwrap().get("pick", "exe").map(str::to_owned),
            _ => None,
        }
    }

    fn apply_embed(&mut self) {
        let exe = if self.view.embed { self.embed_target() } else { None };
        // 貼邊隱藏會把視窗移出去，嵌入時不適用
        self.dock.set(self.view.dock && exe.is_none());
        self.embed.set(exe, self.view.square);
    }

    fn save_ini(&mut self) {
        let r = self.ini.lock().unwrap().save();
        if let Err(e) = r {
            self.say(false, tr!("无法写入 Config.ini：{0}", e));
        }
    }

    /// 目前分頁想要的面板高度。
    fn wish(&mut self) -> &mut f32 {
        if self.tab.mixes() { &mut self.mix_h } else { &mut self.panel_h }
    }

    /// 切換分頁。混色需要比較大的面板，視窗跟著加高，切回去時還原。
    fn switch_tab(&mut self, ctx: &Context, tab: Tab) {
        let old = std::mem::replace(&mut self.tab, tab);
        let k = ctx.pixels_per_point();
        match (self.panel, old.mixes(), tab.mixes()) {
            (Some(shown), false, true) => {
                let more = ((self.mix_h - shown) * k).round() as i32;
                if more > 0 {
                    let (dh, dy) = self.stretch_window(more, 0, k);
                    self.fold = (self.fold.0 + dh, self.fold.1 + dy);
                    self.mix_grown = dh;
                }
            }
            (Some(_), true, false) => {
                // 中途手動縮小過視窗：少縮一點，別把取色面板壓扁
                let spare = ((self.room - PLANE_GOOD - GAP - self.panel_h) * k) as i32;
                let dh = std::mem::take(&mut self.mix_grown).min(spare);
                if dh > 0 {
                    let dy = self.fold.1.min(dh);
                    self.stretch_window(-dh, dy, k);
                    self.fold = ((self.fold.0 - dh).max(0), self.fold.1 - dy);
                }
            }
            _ => {}
        }
        self.save_panel();
    }

    /// 直接打開某個分頁，不管面板現在是收起還是在設定頁。
    fn show_tab(&mut self, ctx: &Context, tab: Tab) {
        self.settings = false;
        if self.panel.is_some() {
            self.switch_tab(ctx, tab);
        } else {
            self.tab = tab;
            self.open_panel(ctx, true);
        }
    }

    /// 展開或收起下方面板。展開時把視窗加高，取色面板不會被壓小；收起時還原。
    fn open_panel(&mut self, ctx: &Context, open: bool) {
        self.view.palette = open;
        let k = ctx.pixels_per_point();
        if open && self.panel.is_none() {
            self.expect_panel = 3;
            let h = *self.wish();
            self.fold = self.stretch_window(((h + GAP) * k).round() as i32, 0, k);
            self.mix_grown = if self.tab.mixes() { (self.fold.0 - ((self.panel_h + GAP) * k) as i32).max(0) } else { 0 };
        } else if !open {
            self.mix_grown = 0;
            let (dh, dy) = std::mem::take(&mut self.fold);
            // 展開後又手動縮小過視窗：少縮一點，別把取色面板壓扁
            let dh = dh.min(((self.room - PLANE_GOOD) * k) as i32);
            if dh > 0 {
                self.stretch_window(-dh, dy, k);
            }
            self.panel = None;
        }
        self.save_panel();
        self.apply_view(ctx);
    }

    /// 回傳實際增加的高度與往上移的距離。
    fn stretch_window(&mut self, dh: i32, dy: i32, k: f32) -> (i32, i32) {
        let Some((me, r)) = self.window.and_then(|w| Some((w, w.rect()?))) else { return (0, 0) };
        let embedded = self.embed.area();
        let area = embedded.unwrap_or_else(|| win::work_area(me));
        let new = embed::stretch(&r, &area, dh, dy, (MIN_SIZE[1] * k) as i32);
        if embedded.is_some() {
            self.embed.put(me, &new, &area);
        } else {
            me.set_rect(&new, false);
        }
        ((new.bottom - new.top) - (r.bottom - r.top), r.top - new.top)
    }

    fn save_panel(&mut self) {
        {
            let mut ini = self.ini.lock().unwrap();
            ini.set("panel", "tab", self.tab as u8);
            ini.set("panel", "height", self.panel_h.round());
            ini.set("panel", "mix_height", self.mix_h.round());
            ini.set("panel", "grown", self.fold.0.max(0));
            ini.set("panel", "raised", self.fold.1.max(0));
            ini.set("panel", "mix_grown", self.mix_grown.max(0));
        }
        self.save_ini();
    }

    /// 改動色板之前留一份，訊息顯示期間可以撤銷。
    fn say_undoable(&mut self, before: Library, text: String) {
        self.save_lib();
        if self.notice.as_ref().is_none_or(|n| n.0) {
            self.say(true, text);
            self.undo = Some(before);
        }
    }

    fn save_lib(&mut self) {
        self.undo = None;
        if let Err(e) = self.lib.save() {
            self.say(false, tr!("无法保存色板：{0}", e));
        }
    }

    // ------------------------------------------------------------ 鍵盤

    /// 沒有在打字時，Tab 與方向鍵留給取色操作，不讓 egui 拿去切換按鈕焦點。
    fn hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        if ctx.wants_keyboard_input() || self.settings {
            return;
        }
        let tab = &mut self.tab_key;
        raw.events.retain(|e| match e {
            egui::Event::Key { key: Key::Tab, pressed, modifiers, .. } => {
                if *pressed {
                    *tab = Some(modifiers.shift);
                }
                false
            }
            _ => true,
        });
    }

    fn keyboard(&mut self, ctx: &Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (presses, mods) = ctx.input(|i| {
            let p: Vec<Key> = i.events.iter().filter_map(|e| match e {
                egui::Event::Key { key, pressed: true, .. } => Some(*key),
                _ => None,
            }).collect();
            (p, i.modifiers)
        });
        if mods.command_only() && presses.contains(&Key::Z) && self.tab.mixes() && self.panel.is_some() {
            self.mix.undo(self.tab == Tab::Water);
        }
        if mods.ctrl || mods.alt {
            return;
        }
        for k in presses {
            match k {
                Key::Escape => {
                    (self.settings, self.page.open) = (false, false);
                    self.edit = None;
                }
                Key::H => { let _ = self.link.send(Cmd::BindWindow(win::cursor())); }
                Key::M => { let _ = self.link.send(Cmd::BindSwatch(win::cursor())); }
                _ if self.settings => {}
                Key::A | Key::D | Key::S | Key::W | Key::Q | Key::E => self.key(k.name().as_bytes()[0]),
                Key::Num1 => self.focus = Axis::Lc,
                Key::Num2 => self.focus = Axis::Hc,
                Key::Num3 => self.focus = Axis::L,
                Key::Num4 => self.focus = Axis::C,
                Key::Num5 => self.focus = Axis::H,
                Key::ArrowLeft => self.arrow(-1.0, 0.0),
                Key::ArrowRight => self.arrow(1.0, 0.0),
                Key::ArrowUp => self.arrow(0.0, 1.0),
                Key::ArrowDown => self.arrow(0.0, -1.0),
                _ => {}
            }
        }
        if let Some(back) = self.tab_key.take() {
            let n = AXES.len();
            let i = AXES.iter().position(|a| *a == self.focus).unwrap_or(0);
            self.focus = AXES[(i + if back { n - 1 } else { 1 }) % n];
            if self.view.slider_only && matches!(self.focus, Axis::Lc | Axis::Hc) {
                self.focus = if back { Axis::H } else { Axis::L };
            }
        }
    }

    fn arrow(&mut self, x: f64, y: f64) {
        match self.focus {
            Axis::Lc => self.nudge(x * 0.01, y * 0.005, 0.0),
            Axis::Hc => self.nudge(0.0, y * 0.005, x * 2.0),
            Axis::L => self.nudge((x + y) * 0.01, 0.0, 0.0),
            Axis::C => self.nudge(0.0, (x + y) * 0.005, 0.0),
            Axis::H => self.nudge(0.0, 0.0, (x + y) * 2.0),
        }
    }

    // ------------------------------------------------------------ 畫面

    /// Halo 選單選到的項目。
    fn act(&mut self, ctx: &Context, a: Act) {
        match a {
            Act::Mode(m) => if m != self.opt.mode { self.set_mode(m) },
            Act::View("embed_csp") => self.toggle_embed(ctx),
            Act::View("show_palette") => {
                self.settings = false;
                self.open_panel(ctx, !self.view.palette);
            }
            // 換到和系統一樣的那一邊，就恢復成跟隨系統
            Act::View("dark_theme") => {
                let dark = !self.view.dark;
                self.view.theme = (dark != win::system_dark()).then_some(dark);
                self.apply_view(ctx);
            }
            Act::Theme(x) => {
                self.view.theme = x;
                self.apply_view(ctx);
            }
            Act::Language(x) => {
                self.view.lang = x;
                self.apply_view(ctx);
            }
            Act::View(k) => {
                for (name, b) in self.view.fields() {
                    if name == k {
                        *b = !*b;
                    }
                }
                self.apply_view(ctx);
            }
            Act::Connect => self.connect(),
            Act::Fallback => {
                self.opt.fallback = !self.opt.fallback;
                self.apply_options();
            }
            Act::Csp5 => {
                self.opt.csp5 = !self.opt.csp5;
                self.apply_options();
            }
            Act::Import => self.dialog = Some(Dialog::Import),
            Act::Export => self.dialog = Some(Dialog::Export),
            Act::Settings => (self.settings, self.page.open) = (true, false),
            Act::EditBar => (self.settings, self.page.open) = (true, true),
            Act::Tab(i) => if let Some(t) = Tab::ALL.get(i as usize) { self.show_tab(ctx, t.0) },
            Act::Pick { lch, rgb, rebase } => self.choose(Current { lch, rgb }, rebase),
            Act::Drag(c) => {
                if self.want_c.is_none() {
                    self.send_pending();
                    self.prev = self.cur.rgb;
                }
                self.want_c = Some(c.c);
                self.cur.set(c);
                self.refresh(true);
                self.send(false);
            }
            Act::Commit => if self.want_c.take().is_some() { self.send(true) },
            Act::Step(c) => {
                self.adjust(c);
                self.commit_at = Some(Instant::now() + Duration::from_millis(150));
            }
            Act::Save => {
                let before = self.lib.clone();
                let now = self.cur.rgb;
                self.lib.current_mut().colors.push(Swatch::new(now));
                let text = tr!("已把 {0} 存入“{1}”", hex(now), self.lib.current().name);
                self.say_undoable(before, text);
            }
            Act::Recorded(k) => self.page.keys = Some(k),
            Act::Refresh => {}
        }
    }

    fn toggle_embed(&mut self, ctx: &Context) {
        self.view.embed = !self.view.embed;
        if self.view.embed && self.embed_target().is_none() {
            self.say(false, tr!("请先把鼠标停在绘画软件的标题栏上，按 H 键绑定窗口"));
        }
        self.apply_view(ctx);
    }

    fn look(&mut self) -> Look {
        Look {
            mode: Some(self.opt.mode), ready: self.status.ready, status: self.status.text.clone(),
            fallback: self.opt.fallback, csp5: self.opt.csp5,
            view: self.view.fields().map(|(k, b)| (k, *b)).into(), theme: self.view.theme, lang: self.view.lang,
            color: Some(self.cur.lch), rgb: self.cur.rgb, prev: self.prev, base: Some(self.base), recent: self.recent.clone(),
            palette: self.lib.current().colors.clone(), palette_name: self.lib.current().name.clone(),
            tab: self.panel.map(|_| self.tab as u8),
        }
    }

    /// 處理交代的事，並把最新狀態公布給選單與快捷欄。
    fn pump(&mut self, ctx: &Context) {
        self.drain();
        while let Ok(a) = self.tools.acts.try_recv() {
            self.act(ctx, a);
        }
        let look = self.look();
        self.tools.publish(look);
    }

    /// 視窗隱藏或最小化時代替 `show`：不畫畫面，其他照常。
    fn background(&mut self, ctx: &Context) {
        self.pump(ctx);
        self.tools.set_focus(false, self.embed_target().as_deref());
        if let Some(t) = self.commit_at.into_iter().chain(self.settle).min() {
            win::tick_later(MAIN.load(Ordering::Relaxed), t.saturating_duration_since(Instant::now()));
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        self.pump(ctx);
        self.tools.set_focus(ctx.wants_keyboard_input(), self.embed_target().as_deref());
        self.keyboard(ctx);
        let fill = ctx.style().visuals.panel_fill;
        let resize = egui::CentralPanel::default().frame(egui::Frame::NONE.fill(fill).inner_margin(Margin { left: SIDE as i8, right: SIDE as i8, top: 4, bottom: GRIP as i8 })).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            self.title_bar(ui);
            if self.settings && self.page.open {
                self.bar_settings(ui);
            } else if self.settings {
                self.settings_page(ui);
            } else {
                self.status_row(ui);
                self.main_page(ui);
            }
            resize_edges(ui)
        }).inner;
        if let Some(dir) = resize {
            use egui::viewport::ResizeDirection as D;
            if self.embed.host().is_some() {
                self.start_grab(ctx, [
                    matches!(dir, D::West | D::NorthWest | D::SouthWest), matches!(dir, D::North | D::NorthWest | D::NorthEast),
                    matches!(dir, D::East | D::NorthEast | D::SouthEast), matches!(dir, D::South | D::SouthWest | D::SouthEast),
                ]);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            }
        }
        self.share_keyboard(ctx);
        self.follow_embed(ctx);
        // 需要準時處理的事：合併送出、訊息消失
        for t in self.commit_at.into_iter().chain(self.settle) {
            ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
        }
        if let Some(n) = &self.notice {
            ctx.request_repaint_after(NOTICE.saturating_sub(n.2.elapsed()) + Duration::from_millis(20));
        }
    }

    fn title_bar(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let drag = ui.interact(rect, ui.id().with("title"), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            if self.embed.host().is_some() {
                self.start_grab(ui.ctx(), [false; 4]);
            } else {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
        let embedded = self.embed.host().is_some();
        let mut bar = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center)));
        bar.spacing_mut().item_spacing.x = 2.0;
        if icon_button(&mut bar, Icon::Close, tr!("关闭")).clicked() {
            bar.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if !embedded && icon_button(&mut bar, Icon::Minimize, tr!("最小化")).clicked() {
            bar.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if matches!(self.opt.mode, Mode::CspDirect | Mode::Pick) {
            let (icon, tip) = match (embedded, self.view.embed) {
                (true, _) => (Icon::PopOut, tr!("取消嵌入，恢复成独立窗口")),
                (false, true) => (Icon::PopOut, tr!("绘画软件打开后会自动嵌入，点击取消")),
                _ => (Icon::Embed, tr!("嵌入绘画软件窗口")),
            };
            if icon_button(&mut bar, icon, tip).clicked() {
                let ctx = bar.ctx().clone();
                self.toggle_embed(&ctx);
            }
        }
        if icon_button(&mut bar, Icon::Settings, if self.settings { tr!("返回") } else { tr!("设置与说明") }).clicked() {
            (self.settings, self.page.open) = (!self.settings, false);
        }
        let open = self.panel.is_some();
        if !self.settings && w::icon_toggle(&mut bar, Icon::Palette, open, if open { tr!("收起色板与配色") } else { tr!("展开色板与配色") }).clicked() {
            let ctx = bar.ctx().clone();
            self.open_panel(&ctx, !open);
        }
        bar.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let logo = self.logo(ui.ctx());
            let image = egui::Image::new((logo, vec2(18.0, 18.0)));
            // 視窗很窄時只留徽標
            let button = if ui.available_width() > 82.0 {
                egui::Button::image_and_text(image, RichText::new(TITLE).strong())
            } else {
                egui::Button::image(image)
            };
            ui.spacing_mut().button_padding.x = 5.0;
            let r = ui.add(button.min_size(vec2(0.0, 24.0))).tip(tr!("Halo 菜单"));
            if r.clicked() {
                let k = ui.ctx().pixels_per_point();
                if let Some(w) = self.window.and_then(Window::rect) {
                    let p = r.rect.left_bottom();
                    self.tools.open_menu((w.left + (p.x * k) as i32, w.top + ((p.y + 3.0) * k) as i32));
                }
            }
            ui.add_space(5.0);
            let (dot, r) = ui.allocate_exact_size(vec2(10.0, 24.0), Sense::hover());
            let color = if self.status.ready { Color32::from_rgb(112, 178, 120) } else { Color32::from_rgb(214, 160, 82) };
            ui.painter().circle_filled(dot.center(), 4.0, color);
            r.tip(tr!("{0}：{1}", self.opt.mode.name(), self.status.text));
        });
    }

    fn logo(&mut self, ctx: &Context) -> egui::TextureId {
        let n = (18.0 * ctx.pixels_per_point()).round() as usize;
        if self.logo.as_ref().is_none_or(|t| t.size()[0] != n) {
            let image = egui::ColorImage::from_rgba_unmultiplied([n, n], &crate::icon::ring(n as u32));
            self.logo = Some(ctx.load_texture("logo", image, egui::TextureOptions::LINEAR));
        }
        self.logo.as_ref().unwrap().id()
    }

    fn set_mode(&mut self, mode: Mode) {
        self.opt.mode = mode;
        self.status = connecting();
        self.notice = None;
        self.apply_options();
    }

    fn status_row(&mut self, ui: &mut Ui) {
        if let Some((ok, text, _)) = self.notice.clone() {
            let color = if ok { ui.visuals().text_color() } else { ui.visuals().warn_fg_color };
            if self.undo.is_some() {
                ui.horizontal(|ui| {
                    if ui.button(tr!("撤销")).clicked() {
                        if let Some(old) = self.undo.take() {
                            self.lib = old;
                            self.save_lib();
                        }
                        self.notice = None;
                    }
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            } else if ui.add(egui::Label::new(RichText::new(text).color(color)).wrap().sense(Sense::click())).tip(tr!("点击关闭")).clicked() {
                self.notice = None;
            }
        }
        if !self.status.ready {
            let Status { text, ask, .. } = self.status.clone();
            ui.horizontal(|ui| {
                if ask && self.opt.mode == Mode::CspDirect && ui.button(tr!("连接")).tip(tr!("没有自动认出二维码时，点这里扫描整个屏幕")).clicked() {
                    self.connect();
                }
                if self.notice.is_none() {
                    let l = egui::Label::new(RichText::new(&text).weak());
                    // 要照著做的步驟得看得完整
                    ui.add(if ask { l.wrap() } else { l.truncate() }).tip(&text);
                }
            });
        }
    }

    fn connect(&mut self) {
        self.status = connecting();
        self.notice = None;
        let _ = self.link.send(Cmd::Connect);
    }

    fn main_page(&mut self, ui: &mut Ui) {
        let swatches = 34.0;
        // 取色面板加下方面板可用的高度
        let room = ui.available_height() - 3.0 * (ROW + GAP) - swatches - if self.view.slider_only { 0.0 } else { GAP };
        self.room = room + if self.view.slider_only { PLANE_GOOD } else { 0.0 };
        let wish = *self.wish();
        let panel = if self.view.slider_only {
            room - GAP
        } else {
            wish.min(room - GAP - PLANE_GOOD).max(PALETTE_MIN)
        };
        let least = panel + GAP + if self.view.slider_only { 0.0 } else { PLANE_MIN };
        self.panel = (self.view.palette && panel >= PALETTE_MIN && room >= least).then_some(panel);
        if self.panel.is_some() {
            self.expect_panel = 0;
        } else if self.expect_panel > 0 {
            self.expect_panel -= 1;
            ui.ctx().request_repaint();
            if self.expect_panel == 0 && self.view.palette {
                self.say(false, tr!("空间不够，请把窗口拉高一点再展开"));
            }
        }
        if !self.view.slider_only {
            let h = room - self.panel.map_or(0.0, |p| p + GAP);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h.max(PLANE_MIN)), Sense::hover());
            self.planes(ui, rect);
        }
        self.sliders(ui);
        self.color_row(ui, swatches);
        if let Some(h) = self.panel {
            self.palette_panel(ui, h);
        }
    }

    /// 處理一個連續控制項：`make` 由新值算出顏色。
    fn track(&mut self, r: &egui::Response, axis: Axis, new: Option<Lch>) {
        if let Some(mut c) = new {
            if self.want_c.is_none() {
                self.focus = axis;
                self.send_pending();
                self.prev = self.cur.rgb;
                self.want_c = Some(self.cur.lch.c);
            }
            // 只動 L 或 H 的控制項沿用起始彩度
            if matches!(axis, Axis::L | Axis::H) {
                c.c = self.want_c.unwrap_or(c.c);
            }
            let before = self.cur.rgb;
            self.cur.set(c);
            if self.cur.rgb != before {
                self.refresh(true);
                self.send(false);
            }
        }
        if (r.drag_stopped() || r.clicked()) && self.want_c.take().is_some() {
            self.send(true);
        }
    }

    /// 鍵盤調整還沒送出就開始拖曳：先把前一個動作收尾。
    fn send_pending(&mut self) {
        if self.commit_at.is_some() {
            self.send(true);
        }
    }

    fn planes(&mut self, ui: &mut Ui, rect: Rect) {
        const GAP: f32 = 8.0;
        let (a, b) = if self.view.vertical {
            let mid = if self.view.wheel { rect.top() + (rect.height() - GAP) * 0.62 } else { rect.center().y - GAP / 2.0 };
            (rect.with_max_y(mid), rect.with_min_y(mid + GAP))
        } else {
            let mid = if self.view.wheel {
                rect.left() + rect.height().min(rect.width() * 0.6)
            } else {
                rect.center().x - GAP / 2.0
            };
            (rect.with_max_x(mid), rect.with_min_x(mid + GAP))
        };
        let (cur, f) = (self.cur.lch, self.focus);
        if self.view.wheel {
            let (r, v) = w::wheel(ui, a, cur, self.view.wheel_follow, (f == Axis::Lc, false));
            let axis = if v.is_some_and(|v| v.l == cur.l && v.c == cur.c) { Axis::H } else { Axis::Lc };
            self.track(&r, axis, v);
        } else {
            let (r, v) = w::plane_lc(ui, a, cur, f == Axis::Lc);
            self.track(&r, Axis::Lc, v);
        }
        let (r, v) = w::plane_hc(ui, b, cur, f == Axis::Hc);
        self.track(&r, Axis::Hc, v);
    }

    fn sliders(&mut self, ui: &mut Ui) {
        for axis in [Axis::L, Axis::C, Axis::H] {
            let cur = self.cur.lch;
            let c0 = self.want_c.unwrap_or(cur.c);
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let (name, tip, id) = match axis {
                Axis::L => ("L", tr!("亮度"), "l"),
                Axis::C => ("C", tr!("彩度"), "c"),
                _ => ("H", tr!("色相"), "h"),
            };
            let num_w = if self.view.simple { 0.0 } else { 62.0 };
            let label = rect.with_max_x(rect.left() + 14.0);
            ui.put(label, egui::Label::new(RichText::new(name).weak()).selectable(false)).tip(tip);
            let bar = Rect::from_min_max(egui::pos2(label.right() + 4.0, rect.top()), egui::pos2(rect.right() - num_w, rect.bottom()));
            let hue = Hue::new(cur.h);
            let (r, v) = match axis {
                Axis::L => {
                    let (r, v) = w::slider(ui, bar, id, l_to_lr(cur.l), self.focus == axis, [c0, cur.h, 0.0], |t| {
                        let l = lr_to_l(t);
                        Some(hue.rgb(l, c0.min(hue.max_chroma(l))))
                    });
                    (r, v.map(|t| Lch { l: lr_to_l(t), ..cur }))
                }
                Axis::C => {
                    let room = hue.max_chroma(cur.l);
                    let (r, v) = w::slider(ui, bar, id, cur.c / CHROMA_MAX, self.focus == axis, [cur.l, cur.h, 0.0], |t| {
                        let c = t * CHROMA_MAX;
                        (c <= room).then(|| hue.rgb(cur.l, c))
                    });
                    (r, v.map(|t| Lch { c: t * CHROMA_MAX, ..cur }))
                }
                _ => {
                    let (r, v) = w::slider(ui, bar, id, cur.h / 360.0, self.focus == axis, [0.0; 3], |t| Some(Hue::new(t * 360.0).rgb(0.75, 0.125)));
                    (r, v.map(|t| Lch { h: (t * 360.0).min(359.99), ..cur }))
                }
            };
            self.track(&r, axis, v);
            if !self.view.simple {
                let mut n = cur;
                let field = Rect::from_min_max(egui::pos2(rect.right() - num_w + 6.0, rect.top()), rect.max);
                let widget = match axis {
                    Axis::L => egui::DragValue::new(&mut n.l).range(0.0..=1.0).speed(0.002).fixed_decimals(3),
                    Axis::C => egui::DragValue::new(&mut n.c).range(0.0..=CHROMA_MAX).speed(0.001).fixed_decimals(3),
                    _ => egui::DragValue::new(&mut n.h).range(0.0..=360.0).speed(0.5).fixed_decimals(1),
                };
                if ui.put(field, widget).changed() {
                    self.adjust(Lch::new(n.l, n.c, n.h));
                    self.commit_at = Some(Instant::now() + Duration::from_millis(250));
                }
            }
        }
    }

    fn color_row(&mut self, ui: &mut Ui, h: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let field = if self.view.simple { 0.0 } else { 86.0 };
        let block = rect.with_max_x(rect.right() - field);
        let (left, right) = (block.with_max_x(block.center().x), block.with_min_x(block.center().x));
        let r4 = |nw, ne, sw, se| egui::CornerRadius { nw, ne, sw, se };
        ui.painter().rect_filled(left, r4(4, 0, 4, 0), w::c32(self.prev));
        ui.painter().rect_filled(right, r4(0, 4, 0, 4), w::c32(self.cur.rgb));
        let back = ui.interact(left, ui.id().with("prev"), Sense::click());
        if back.hovered() && w::text_width(ui, tr!("换回")) < left.width() - 6.0 {
            ui.painter().text(left.center(), egui::Align2::CENTER_CENTER, tr!("换回"), egui::FontId::proportional(13.0), w::ink(self.prev));
        }
        if back.tip(tr!("上一个颜色 {0}", hex(self.prev))).clicked() {
            self.choose(Current::from_rgb(self.prev), true);
        }
        ui.interact(right, ui.id().with("now"), Sense::hover()).tip(tr!("当前颜色 {0}", hex(self.cur.rgb)));
        if !self.view.simple {
            let edit = egui::TextEdit::singleline(&mut self.hex).font(egui::TextStyle::Monospace).horizontal_align(Align::Center).vertical_align(Align::Center);
            let r = ui.put(Rect::from_min_max(egui::pos2(rect.right() - field + 6.0, rect.top()), rect.max), edit);
            if r.lost_focus() {
                match parse_hex(&self.hex) {
                    Some(rgb) => self.choose(Current::from_rgb(rgb), true),
                    None => self.say(false, tr!("颜色格式应为 #RRGGBB")),
                }
            }
            if !r.has_focus() {
                self.hex = hex(self.cur.rgb);
            }
        }
    }

    // ------------------------------------------------------------ 色板與配色

    fn palette_panel(&mut self, ui: &mut Ui, height: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        // 面板上方的空隙可以拖曳，調整面板高度
        if !self.view.slider_only {
            let bar = Rect::from_min_max(rect.left_top() - vec2(0.0, GAP), rect.right_top());
            let r = ui.interact(bar, ui.id().with("divider"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
            // 平常只有中間一小段，提示這裡可以拖
            let half = if r.hovered() || r.dragged() { bar.width() / 2.0 } else { 12.0 };
            let x = bar.center().x;
            ui.painter().hline(x - half..=x + half, bar.center().y, egui::Stroke::new(2.0_f32, ui.visuals().widgets.hovered.bg_stroke.color));
            if let Some(p) = r.interact_pointer_pos().filter(|_| r.dragged()) {
                *self.wish() = (rect.bottom() - p.y).clamp(PALETTE_MIN, (rect.bottom() - ui.min_rect().top()).max(PALETTE_MIN));
            }
            if r.drag_stopped() {
                *self.wish() = height; // 拖過頭時以實際顯示的為準
                self.save_panel();
            }
        }
        let mut tab = self.tab;
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect));
        ui.set_clip_rect(rect.expand(2.0));
        // 分頁名稱的長短依語言不同：旁邊放不下色板選單就排緊一點，再不行選單換到下一行，最後分頁自己排成兩行
        let n = Tab::ALL.len() as f32;
        let names: f32 = Tab::ALL.iter().map(|x| w::text_width(&ui, t(x.1))).sum();
        let left = |pad: f32| rect.width() - names - n * 2.0 * pad - (n - 1.0) * 2.0;
        let pad = if left(7.0) >= 112.0 { 7.0 } else { (left(0.0) / n / 2.0).clamp(1.0, 4.0) };
        let narrow = left(4.0) < 104.0;
        let menu = self.tab == Tab::Palette && self.edit.is_none();
        let mut tabs = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = pad;
            for (x, name) in Tab::ALL {
                ui.selectable_value(&mut tab, x, t(name));
            }
        };
        if left(1.0) < 0.0 {
            ui.horizontal_wrapped(tabs);
        } else {
            ui.horizontal(|ui| {
                ui.scope(&mut tabs);
                if menu && !narrow {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.palette_menu(ui));
                }
            });
        }
        if menu && narrow {
            ui.allocate_ui_with_layout(vec2(rect.width(), 20.0), Layout::right_to_left(Align::Center), |ui| self.palette_menu(ui));
        }
        match self.tab {
            Tab::Palette => self.palette_grid(&mut ui),
            Tab::Harmony => self.harmony(&mut ui),
            Tab::Ramp => self.ramp(&mut ui),
            Tab::Oil | Tab::Water => {
                let hit = self.mix.show(&mut ui, self.tab == Tab::Water, self.cur.rgb, self.view.dark);
                if let Some((rgb, before)) = hit.filter(|(rgb, _)| *rgb != self.cur.rgb) {
                    self.choose(Current::from_rgb(rgb), true);
                    self.prev = before; // 拖著吸色時，「換回」要回到開始之前的顏色
                }
            }
        }
        if self.tab != tab {
            let ctx = ui.ctx().clone();
            self.switch_tab(&ctx, tab);
        }
    }

    fn palette_menu(&mut self, ui: &mut Ui) {
        let start = |kind, text: &str| Some(Edit { kind, text: text.to_owned(), focus: true });
        ui.menu_button(tr!("管理"), |ui| {
            let name = self.lib.current().name.clone();
            let mut close = true;
            if ui.button(tr!("新建色板")).clicked() {
                self.edit = start(EditKind::NewPalette, "");
            } else if ui.button(tr!("重命名")).clicked() {
                self.edit = start(EditKind::RenamePalette, &name);
            } else if ui.button(tr!("导入…")).clicked() {
                self.dialog = Some(Dialog::Import);
            } else if ui.add_enabled(!self.lib.current().colors.is_empty(), egui::Button::new(tr!("导出…"))).clicked() {
                self.dialog = Some(Dialog::Export);
            } else if ui.button(tr!("删除色板")).clicked() {
                self.edit = start(EditKind::DeletePalette, &name);
            } else {
                close = false;
            }
            if close {
                ui.close_menu();
            }
        });
        let before = self.lib.current;
        egui::ComboBox::from_id_salt("palettes").width(ui.available_width() - 4.0).truncate()
            .selected_text(&self.lib.current().name)
            .show_ui(ui, |ui| {
                for (i, p) in self.lib.palettes.iter().enumerate() {
                    ui.selectable_value(&mut self.lib.current, i, tr!("{0}（{1}）", p.name, p.colors.len()));
                }
            });
        if before != self.lib.current {
            self.save_lib();
        }
    }

    /// 改名、新增、確認刪除共用的一行。
    fn edit_row(&mut self, ui: &mut Ui) {
        let Some(edit) = &mut self.edit else { return };
        let (mut ok, mut cancel) = (false, false);
        let action = match edit.kind {
            EditKind::DeletePalette => tr!("删除"),
            EditKind::NewPalette => tr!("新建"),
            _ => tr!("确定"),
        };
        let rest = ui.available_width() - w::button_width(ui, action) - w::button_width(ui, tr!("取消")) - 18.0;
        ui.horizontal_wrapped(|ui| {
            match edit.kind {
                EditKind::DeletePalette => {
                    ui.add(egui::Label::new(tr!("删除“{0}”？", edit.text)).truncate());
                }
                _ => {
                    let hint = if matches!(edit.kind, EditKind::RenameSwatch(_)) { tr!("颜色名称") } else { tr!("色板名称") };
                    let r = ui.add(egui::TextEdit::singleline(&mut edit.text).hint_text(hint).desired_width(if rest < 60.0 { ui.available_width() - 8.0 } else { rest }));
                    if std::mem::take(&mut edit.focus) {
                        r.request_focus();
                    }
                    ok = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                }
            }
            ok |= ui.button(action).clicked();
            cancel = ui.button(tr!("取消")).clicked() || ui.input(|i| i.key_pressed(Key::Escape));
        });
        if cancel {
            self.edit = None;
        } else if ok {
            let Edit { kind, text, .. } = self.edit.take().expect("上面已確認存在");
            let text = text.trim().to_owned();
            match kind {
                EditKind::NewPalette => self.lib.add(Palette { name: text, colors: vec![] }),
                EditKind::RenamePalette if !text.is_empty() => self.lib.current_mut().name = text,
                EditKind::RenamePalette => {}
                EditKind::RenameSwatch(i) => {
                    if let Some(s) = self.lib.current_mut().colors.get_mut(i) {
                        s.name = text;
                    }
                }
                EditKind::DeletePalette => {
                    let before = self.lib.clone();
                    let p = self.lib.remove_current();
                    return self.say_undoable(before, tr!("已删除“{0}”", p.name));
                }
            }
            self.save_lib();
        }
    }

    fn palette_grid(&mut self, ui: &mut Ui) {
        self.edit_row(ui);
        enum Act {
            Pick(Rgb),
            Add,
            Replace(usize),
            Rename(usize),
            Move(usize, usize),
            Remove(usize),
        }
        let mut act = None;
        let mut spots = vec![];
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                let colors = &self.lib.current().colors;
                for (i, s) in colors.iter().enumerate() {
                    let r = w::swatch(ui, vec2(24.0, 24.0), s.color, s.color == self.cur.rgb).tip(s.label());
                    spots.push(r.rect);
                    if r.clicked() {
                        act = Some(Act::Pick(s.color));
                    }
                    if r.drag_started_by(egui::PointerButton::Primary) {
                        self.moving = Some(i);
                    }
                    r.context_menu(|ui| {
                        let mut item = |ui: &mut Ui, on: bool, text: &str, a: Act| {
                            if ui.add_enabled(on, egui::Button::new(text)).clicked() {
                                act = Some(a);
                                ui.close_menu();
                            }
                        };
                        item(ui, true, tr!("改名"), Act::Rename(i));
                        item(ui, true, tr!("换成当前颜色"), Act::Replace(i));
                        item(ui, i > 0, tr!("往前移"), Act::Move(i, i.saturating_sub(1)));
                        item(ui, i + 1 < colors.len(), tr!("往后移"), Act::Move(i, i + 1));
                        item(ui, true, tr!("删除"), Act::Remove(i));
                    });
                }
                if icon_button(ui, Icon::Plus, tr!("加入当前颜色")).clicked() {
                    act = Some(Act::Add);
                }
            });
            if let Some(from) = self.moving {
                let to = ui.input(|i| i.pointer.latest_pos()).and_then(|p| spots.iter().position(|r| r.expand(2.0).contains(p)));
                if let Some(to) = to.filter(|to| *to != from) {
                    let x = if to > from { spots[to].right() + 2.0 } else { spots[to].left() - 2.0 };
                    ui.painter().vline(x, spots[to].y_range(), egui::Stroke::new(2.0_f32, ui.visuals().strong_text_color()));
                }
                if !ui.input(|i| i.pointer.primary_down()) {
                    act = to.filter(|to| *to != from).map(|to| Act::Move(from, to));
                    self.moving = None;
                }
            }
            if self.lib.current().colors.is_empty() {
                ui.weak(tr!("点击加号，把当前颜色存进来。"));
            }
        });
        let now = self.cur.rgb;
        let before = matches!(act, Some(Act::Remove(_) | Act::Replace(_))).then(|| self.lib.clone());
        if let Some(Act::Move(a, b)) = act {
            self.lib.move_color(a, b);
            return self.save_lib();
        }
        let colors = &mut self.lib.current_mut().colors;
        match act {
            None | Some(Act::Move(..)) => return,
            Some(Act::Pick(c)) => return self.choose(Current::from_rgb(c), true),
            Some(Act::Rename(i)) => {
                let text = colors[i].name.clone();
                self.edit = Some(Edit { kind: EditKind::RenameSwatch(i), text, focus: true });
                return;
            }
            Some(Act::Add) => colors.push(Swatch::new(now)),
            Some(Act::Replace(i)) => {
                let old = std::mem::replace(&mut colors[i].color, now);
                return self.say_undoable(before.expect("上面已備份"), tr!("已把 {0} 换成 {1}", hex(old), hex(now)));
            }
            Some(Act::Remove(i)) => {
                let s = colors.remove(i);
                return self.say_undoable(before.expect("上面已備份"), tr!("已删除 {0}", s.label()));
            }
        }
        self.save_lib();
    }

    /// 一排色塊；回傳被點到的顏色。
    fn strip(ui: &mut Ui, colors: &[Lch], now: Rgb) -> Option<Lch> {
        let n = colors.len() as f32;
        let gap = 3.0;
        let width = ((ui.available_width() - gap * (n - 1.0)) / n).max(8.0);
        let mut hit = None;
        ui.spacing_mut().item_spacing.x = gap;
        for c in colors {
            let rgb = to_rgb(*c);
            if w::swatch(ui, vec2(width, ROW - 2.0), rgb, rgb == now).tip(hex(rgb)).clicked() {
                hit = Some(*c);
            }
        }
        hit
    }

    fn harmony(&mut self, ui: &mut Ui) {
        let (mut hit, mut save) = (None, None);
        let names = SCHEMES.iter().map(|s| w::text_width(ui, t(s.name))).fold(50.0, f32::max) + 4.0;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for s in SCHEMES {
                let colors = s.colors(self.base);
                ui.horizontal(|ui| {
                    ui.add_sized([names, ROW - 2.0], egui::Label::new(RichText::new(t(s.name)).weak()).selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(tr!("存")).tip(tr!("存入当前色板")).clicked() {
                            save = Some(colors.clone());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            hit = hit.or(Self::strip(ui, &colors, self.cur.rgb));
                        });
                    });
                });
            }
        });
        self.use_scheme(hit, save);
    }

    fn ramp(&mut self, ui: &mut Ui) {
        let colors = ramp(self.base, 9);
        let mut hit = None;
        ui.horizontal(|ui| hit = Self::strip(ui, &colors, self.cur.rgb));
        ui.add_space(2.0);
        let mut save = None;
        ui.horizontal(|ui| {
            if ui.button(tr!("全部存入色板")).clicked() {
                save = Some(colors);
            }
        });
        w::prose(ui, tr!("同一色相，由暗到亮等距排列。"), |t| t.weak());
        self.use_scheme(hit, save);
    }

    fn use_scheme(&mut self, hit: Option<Lch>, save: Option<Vec<Lch>>) {
        if let Some(lch) = hit {
            self.choose(Current { lch, rgb: to_rgb(lch) }, false);
        }
        if let Some(colors) = save {
            let n = colors.len();
            let before = self.lib.clone();
            self.lib.current_mut().colors.extend(colors.into_iter().map(|c| Swatch::new(to_rgb(c))));
            let name = self.lib.current().name.clone();
            self.say_undoable(before, tr!("已把 {0} 个颜色存入“{1}”", n, name));
        }
    }

    // ------------------------------------------------------------ 設定

    fn settings_page(&mut self, ui: &mut Ui) {
        let (view, opt) = (self.view.clone(), self.opt);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let head = |ui: &mut Ui, t: &str| {
                ui.add_space(6.0);
                ui.label(RichText::new(t).strong());
            };
            head(ui, tr!("连接方式"));
            egui::ComboBox::from_id_salt("mode").selected_text(self.opt.mode.name()).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                for m in Mode::ALL {
                    ui.selectable_value(&mut self.opt.mode, m, m.name());
                }
            });
            w::prose(ui, &self.status.text, |t| t.weak());
            match self.opt.mode {
                Mode::CspDirect => {
                    if ui.button(if self.status.ready { tr!("检查连接") } else { tr!("连接") }).clicked() {
                        self.connect();
                    }
                    ui.checkbox(&mut self.opt.fallback, tr!("兼容模式")).tip(tr!("从 CSP 的前景色色块读取颜色"));
                }
                Mode::Pick => {
                    ui.checkbox(&mut self.opt.csp5, tr!("兼容 CSP 5.0")).tip(tr!("给绘画软件更长的反应时间，颜色设置不稳定时勾选"));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr!("辅助键 Ctrl+Shift+Alt+"));
                        let mut s = (self.opt.key as char).to_string();
                        if ui.add(egui::TextEdit::singleline(&mut s).desired_width(22.0).horizontal_align(Align::Center)).changed() {
                            // 取最後輸入的字元，不必先刪掉舊的
                            if let Some(c) = s.to_ascii_uppercase().bytes().filter(|b| b.is_ascii_alphanumeric()).find(|b| *b != self.opt.key) {
                                self.opt.key = c;
                            }
                        }
                    });
                }
                _ => {}
            }
            if let Some((ok, text, _)) = &self.notice {
                let c = if *ok { ui.visuals().strong_text_color() } else { ui.visuals().warn_fg_color };
                w::prose(ui, text, |t| t.color(c));
            }
            for s in help::steps(self.opt.mode, self.opt.key as char) {
                w::prose(ui, &s, |t| t);
            }

            head(ui, tr!("界面"));
            let v = &mut self.view;
            let label = [tr!("语言"), tr!("外观")].map(|s| w::text_width(ui, s)).into_iter().fold(0.0, f32::max);
            let row = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(label, 20.0), Sense::hover());
                    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, name, egui::TextStyle::Button.resolve(ui.style()), ui.visuals().text_color());
                    add(ui);
                });
            };
            row(ui, tr!("语言"), &mut |ui| {
                let auto = tr!("跟随系统（{0}）", Lang::system().name());
                egui::ComboBox::from_id_salt("lang").selected_text(v.lang.map_or(&*auto, |l| l.name())).width(ui.available_width() - 8.0).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(&mut v.lang, None, &auto);
                    for l in Lang::ALL {
                        ui.selectable_value(&mut v.lang, Some(l), l.name());
                    }
                });
            });
            row(ui, tr!("外观"), &mut |ui| {
                let all = [(None, tr!("跟随系统")), (Some(true), tr!("深色")), (Some(false), tr!("浅色"))];
                let now = all.iter().find(|x| x.0 == v.theme).map_or("", |x| x.1);
                egui::ComboBox::from_id_salt("theme").selected_text(now).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                    for (x, name) in all {
                        ui.selectable_value(&mut v.theme, x, name);
                    }
                });
            });
            if matches!(self.opt.mode, Mode::CspDirect | Mode::Pick) {
                ui.checkbox(&mut v.embed, tr!("嵌入绘画软件窗口")).tip(tr!("像面板一样贴在 CSP 窗口里，跟着它移动和最小化，点击时不影响 CSP 的快捷键"));
            }
            ui.checkbox(&mut v.simple, tr!("简化界面")).tip(tr!("隐藏数值和 HEX"));
            ui.checkbox(&mut v.slider_only, tr!("仅显示滑动条"));
            ui.checkbox(&mut v.vertical, tr!("纵向排列"));
            ui.checkbox(&mut v.wheel, tr!("色轮"));
            ui.add_enabled(v.wheel, egui::Checkbox::new(&mut v.wheel_follow, tr!("色轮跟随当前颜色")));
            ui.checkbox(&mut v.palette, tr!("色板与配色"));
            ui.checkbox(&mut v.square, tr!("方形窗口"));
            ui.checkbox(&mut v.dock, tr!("自动贴边隐藏")).tip(tr!("窗口靠在屏幕边缘时，鼠标离开就收起"));

            head(ui, tr!("色板"));
            for s in help::PALETTE {
                w::prose(ui, t(s), |t| t);
            }

            head(ui, tr!("快捷栏"));
            let how = match self.tools.bar_key() {
                Some(k) => tr!("按下 {0}，快捷栏就会在鼠标位置弹出，放什么功能由你决定。", k.pretty()),
                None => tr!("从 Halo 菜单里可以打开快捷栏，放什么功能由你决定。").into(),
            };
            w::prose(ui, &how, |t| t);
            if ui.button(tr!("自定义快捷栏…")).clicked() {
                self.page.open = true;
            }

            head(ui, tr!("其他"));
            ui.checkbox(&mut v.global_hotkeys, tr!("全局快捷键")).tip(tr!("Ctrl+Alt+Shift+A/D/S/W/Q/E，在绘画软件里也能调整颜色"));
            w::prose(ui, tr!("黑白滤镜、显示 / 隐藏快捷键、自动隐藏都在左上角的 Halo 菜单里。在任务栏右下角的图标上点右键，也能打开同一份菜单。"), |t| t);

            head(ui, tr!("快捷键"));
            for s in help::KEYBOARD {
                w::prose(ui, t(s), |t| t);
            }
            let keys = help::KEYS.iter().map(|k| w::text_width(ui, t(k.0))).fold(48.0, f32::max) + 8.0;
            for (k, what) in help::KEYS {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(keys, 18.0), Sense::hover());
                    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, t(k), egui::TextStyle::Button.resolve(ui.style()), ui.visuals().strong_text_color());
                    w::prose(ui, t(what), |t| t);
                });
            }

            head(ui, tr!("关于"));
            w::prose(ui, &tr!("Halo {0}，仿写自 @秫稻_ 的 Kroma 1.0.2.2。原版的取色方式来自 Eero Lehtinen 的 Oklch Color Picker（MIT）。", env!("CARGO_PKG_VERSION")), |t| t);
            ui.add_space(8.0);
        });
        if self.view != view {
            let ctx = ui.ctx().clone();
            if self.view.palette != view.palette {
                self.open_panel(&ctx, self.view.palette);
            }
            self.apply_view(&ctx);
        }
        if self.opt != opt {
            if self.opt.mode != opt.mode { self.set_mode(self.opt.mode) } else { self.apply_options() }
        }
    }

    // ------------------------------------------------------------ 視窗

    /// 第一次畫面時接管自己的視窗：恢復位置、圓角、貼邊隱藏。
    fn attach_window(&mut self) {
        if self.window.is_some() {
            return;
        }
        let Some(h) = Window::own(TITLE) else { return };
        self.window = Some(h);
        MAIN.store(h.0 as isize, Ordering::Relaxed);
        win::watch(h, &HOOKS);
        h.square_corners(self.view.square);
        let saved = {
            let ini = self.ini.lock().unwrap();
            let get = |k| ini.parse::<i32>("window", k);
            get("x").zip(get("y")).zip(get("w").zip(get("h")))
        };
        if let Some(((x, y), (cx, cy))) = saved {
            h.restore([x, y, cx, cy]);
        }
        self.dock.run(h);
        self.placed_in = Place::load(&self.ini.lock().unwrap());
        self.embed.run(h, self.placed_in);
    }

    fn start_grab(&mut self, ctx: &Context, edges: [bool; 4]) {
        let k = ctx.pixels_per_point();
        self.grab = self.window.and_then(Window::rect).map(|rect| {
            // 游標移動幾個像素後才會判定為拖曳，要從按下的位置算起
            let from = ctx.input(|i| i.pointer.press_origin())
                .map_or_else(win::cursor, |p| (rect.left + (p.x * k) as i32, rect.top + (p.y * k) as i32));
            Grab { from, rect, edges }
        });
    }

    /// 正在設定頁等使用者按 H、M 綁定。
    fn binding(&self) -> bool {
        self.settings && self.opt.binds()
    }

    /// 點在 Halo 上時要不要把鍵盤拿過來。繪畫軟體在最前面時留給它，選完顏色就能直接按 Ctrl+S；
    /// 想用鍵盤調色就點標題列。
    fn takes_focus(&self, ctx: &Context, x: i32, y: i32) -> bool {
        if self.embed.host().is_some() {
            return false;
        }
        let k = ctx.pixels_per_point();
        let body = Rect::from_min_max(pos2(SIDE, TITLE_END), ctx.screen_rect().max - vec2(SIDE, GRIP));
        self.settings || !body.contains(pos2(x as f32 / k, y as f32 / k))
            || !Window::foreground().is_some_and(|w| tools::is_painting(w, self.embed_target().as_deref()))
    }

    /// Halo 在最前面時按下的鍵。用不到的交給繪畫軟體，例如 Ctrl+S 儲存、B 換畫筆；回傳是否交出去了。
    fn pass_key(&self, ctx: &Context, key: u32, mods: u32) -> bool {
        if ctx.wants_keyboard_input() || !tools::passable(key, mods) {
            return false;
        }
        let host = self.embed.host();
        // 調色盤的 Ctrl+Z 撤銷上一筆
        let undo = (key, mods) == (Key::Z.name().as_bytes()[0] as u32, MOD_CONTROL) && self.tab.mixes() && self.panel.is_some() && !self.settings;
        if (host.is_none() || self.binding()) && (undo || tools::ours(key, mods)) {
            return false;
        }
        let Some(to) = host.or_else(|| tools::painting_window(self.embed_target().as_deref())) else { return false };
        self.tools.pass_on(to, key, mods);
        true
    }

    /// 鍵盤平常留給繪畫軟體。打字，或在設定頁按 H、M 綁定時才拿過來，用完就還回去。
    fn share_keyboard(&mut self, ctx: &Context) {
        let Some(me) = self.window else { return };
        let (host, front) = (self.embed.host(), Window::foreground());
        let want = ctx.wants_keyboard_input() || self.binding();
        let pressed = ctx.input(|i| i.pointer.any_pressed());
        self.embed.set_typing(want);
        if want && (!self.typing || pressed) {
            if front != Some(me) {
                self.lender = front.filter(|w| tools::is_painting(*w, self.embed_target().as_deref()));
                me.focus();
            }
        } else if !want && self.typing && front == Some(me) {
            if let Some(w) = host.or(self.lender.take()) {
                w.focus();
            }
        } else if let Some(h) = host.filter(|h| pressed && front.is_none_or(|f| f != me && f.pid() != h.pid())) {
            // 點了貼在 CSP 裡的面板，就當作點了 CSP
            h.focus();
        }
        self.typing = want;
    }

    /// 嵌入時的拖曳與位置記錄。
    fn follow_embed(&mut self, ctx: &Context) {
        let (Some(me), Some(_)) = (self.window, self.embed.host()) else {
            self.grab = None;
            return;
        };
        if let Some(g) = self.grab {
            if ctx.input(|i| i.pointer.primary_down()) {
                let k = ctx.pixels_per_point();
                let px = |v: f32| (v * k).round() as i32;
                self.embed.drag(me, &g, win::cursor(), (px(MIN_SIZE[0]), px(MIN_SIZE[1])), px(8.0));
                ctx.request_repaint();
            } else {
                self.grab = None;
            }
        }
        let place = self.embed.place();
        if self.grab.is_none() && place != self.placed_in {
            if let Some(p) = place {
                p.store(&mut self.ini.lock().unwrap());
                self.save_ini();
            }
            self.placed_in = place;
        }
    }

    fn window_rect(&self) -> Option<[i32; 4]> {
        // 嵌入中的位置另外記錄
        let h = self.window.filter(|h| !h.minimized() && self.embed.host().is_none())?;
        let r = h.rect()?;
        let (x, y) = self.dock.home().unwrap_or((r.left, r.top));
        Some([x, y, r.right - r.left, r.bottom - r.top])
    }

    /// 位置停止變化一秒後才寫檔。
    fn remember_window(&mut self, ctx: &Context, now: bool) {
        let Some(rect) = self.window_rect() else { return };
        match self.placed {
            Some((r, t)) if r == rect => {
                if now || t.elapsed() > Duration::from_secs(1) {
                    let mut ini = self.ini.lock().unwrap();
                    for (k, v) in ["x", "y", "w", "h"].into_iter().zip(rect) {
                        ini.set("window", k, v);
                    }
                    let _ = ini.save();
                } else {
                    ctx.request_repaint_after(Duration::from_millis(1100));
                }
            }
            _ => {
                self.placed = Some((rect, Instant::now()));
                ctx.request_repaint_after(Duration::from_millis(1100));
            }
        }
    }

    fn run_dialog(&mut self, frame: &eframe::Frame) {
        let Some(d) = self.dialog.take() else { return };
        let dialog = rfd::FileDialog::new().set_parent(frame);
        match d {
            Dialog::Import => {
                let Some(path) = dialog.add_filter(tr!("色板（GPL、ACO、HEX 列表）"), &["gpl", "aco", "txt", "hex"]).pick_file() else { return };
                match palette::import(&path) {
                    Ok(p) => {
                        let n = p.colors.len();
                        self.lib.add(p);
                        self.save_lib();
                        self.say(true, tr!("已导入 {0} 个颜色", n));
                    }
                    Err(e) => self.say(false, tr!("导入失败：{0}", e)),
                }
            }
            Dialog::Export => {
                let name: String = self.lib.current().name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
                let Some(path) = dialog
                    .add_filter(tr!("GIMP / Krita 色板"), &["gpl"])
                    .add_filter(tr!("Photoshop 色板"), &["aco"])
                    .add_filter(tr!("HEX 列表"), &["txt"])
                    .set_file_name(name).save_file() else { return };
                match palette::export(self.lib.current(), &path) {
                    Ok(()) => self.say(true, tr!("已导出到 {0}", path.display())),
                    Err(e) => self.say(false, tr!("导出失败：{0}", e)),
                }
            }
        }
    }
}

/// eframe 拿著的外殼。另外留一個入口，讓視窗隱藏時也能更新。
pub struct Shell(Rc<RefCell<App>>);

thread_local!(static BEHIND: RefCell<Option<(Weak<RefCell<App>>, Context)>> = const { RefCell::new(None) });

static HOOKS: win::Hooks = win::Hooks {
    tick: || { reach(|a, ctx| a.background(ctx)); },
    takes_focus: |x, y| reach(|a, ctx| a.takes_focus(ctx, x, y)).unwrap_or(true),
    system: || { reach(|a, ctx| a.follow_system(ctx)); },
    key: |key, mods| reach(|a, ctx| a.pass_key(ctx, key, mods)).unwrap_or(false),
};

/// 從視窗訊息裡找到 App。系統對話框開著時它正被借用，就回傳 `None`。
fn reach<T>(f: impl FnOnce(&mut App, &Context) -> T) -> Option<T> {
    let (app, ctx) = BEHIND.with_borrow(|b| b.as_ref().and_then(|(a, c)| Some((a.upgrade()?, c.clone()))))?;
    let mut a = app.try_borrow_mut().ok()?;
    Some(f(&mut a, &ctx))
}

impl Shell {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let app = Rc::new(RefCell::new(App::new(cc)));
        BEHIND.set(Some((Rc::downgrade(&app), cc.egui_ctx.clone())));
        Self(app)
    }
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        self.0.borrow_mut().raw_input_hook(ctx, raw);
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.0.borrow_mut().update(ctx, frame);
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.0.borrow_mut().on_exit(gl);
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        self.hook(ctx, raw);
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.attach_window();
        self.show(ctx);
        self.remember_window(ctx, false);
        if self.dialog.is_some() {
            self.run_dialog(frame);
            self.follow_system(ctx); // 對話框開著時收不到系統的通知
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.tools.stop();
        let recent = self.recent.iter().map(|c| hex(*c)).collect::<Vec<_>>().join(",");
        self.ini.lock().unwrap().set("recent", "colors", recent);
        self.save_ini();
        if let Some(r) = self.window_rect() {
            self.placed = Some((r, Instant::now()));
            self.remember_window(&Context::default(), true);
        }
    }
}

fn connecting() -> Status {
    Status { text: tr!("正在连接…").into(), ..Default::default() }
}

fn options(ini: &Ini) -> Options {
    Options {
        mode: Mode::from_ini(ini),
        key: ini.get(SETTINGS, "custom_key").and_then(|s| s.bytes().next())
            .map(|b| b.to_ascii_uppercase()).filter(u8::is_ascii_alphanumeric).unwrap_or(b'P'),
        csp5: ini.flag("support_csp5", false),
        fallback: ini.flag("companion_fallback_mode", false),
        screen_untrusted: false,
    }
}

/// 取色器的介面一律用中性灰，避免影響對顏色的判斷。
fn style(ctx: &Context, dark: bool) {
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let g = Color32::from_gray;
    let (bg, raised, hover, edge, text, strong) = if dark {
        (g(32), g(50), g(66), g(74), g(206), g(244))
    } else {
        (g(236), g(218), g(204), g(176), g(52), g(12))
    };
    v.panel_fill = bg;
    v.window_fill = if dark { g(40) } else { g(246) };
    v.extreme_bg_color = if dark { g(22) } else { g(250) };
    v.window_stroke.color = edge;
    v.selection.bg_fill = if dark { g(86) } else { g(184) };
    v.selection.stroke.color = strong;
    v.warn_fg_color = if dark { Color32::from_rgb(226, 176, 104) } else { Color32::from_rgb(140, 82, 10) };
    for (s, fill) in [(&mut v.widgets.noninteractive, bg), (&mut v.widgets.inactive, raised), (&mut v.widgets.hovered, hover), (&mut v.widgets.active, hover), (&mut v.widgets.open, hover)] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.fg_stroke.color = text;
        s.bg_stroke.color = edge;
        s.expansion = 0.0;
        s.corner_radius = 4.into();
    }
    v.widgets.hovered.fg_stroke.color = strong;
    v.widgets.active.fg_stroke.color = strong;
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.interaction.selectable_labels = false;
        s.spacing.button_padding = vec2(7.0, 2.0);
    });
}

/// 目前語言的字型放在最前面：同一個漢字在中日文裡的寫法不同。其他語言的字由後面的字型補上。
fn load_fonts(ctx: &Context) {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or("C:\\Windows".into()).join("Fonts");
    let mut fonts = egui::FontDefinitions::default();
    let (first, index) = lang::now().font();
    let han = ["msyh.ttc", "Deng.ttf", "msjh.ttc", "simhei.ttf"].into_iter().find(|f| dir.join(f).exists());
    let mut list = vec![(first, index)];
    list.extend(han.into_iter().chain(["malgun.ttf"]).filter(|f| *f != first).map(|f| (f, 0)));
    let list: Vec<_> = list.into_iter().filter_map(|(f, index)| Some((f, FontData { index, ..FontData::from_static(win::map_file(&dir.join(f))?) }))).collect();
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().splice(0..0, list.iter().map(|f| f.0.to_owned()));
    fonts.families.get_mut(&FontFamily::Monospace).unwrap().extend(list.iter().map(|f| f.0.to_owned()));
    fonts.font_data.extend(list.into_iter().map(|(f, d)| (f.to_owned(), Arc::new(d))));
    // 系統圖示字型：Windows 11 與 Windows 10 的檔名不同
    let mut icons = fonts.families[&FontFamily::Proportional].clone();
    if let Some(b) = ["SegoeIcons.ttf", "segmdl2.ttf"].iter().find_map(|f| win::map_file(&dir.join(f))) {
        fonts.font_data.insert("icons".into(), Arc::new(FontData::from_static(b)));
        icons.insert(0, "icons".into());
    }
    fonts.families.insert(FontFamily::Name("icons".into()), icons);
    ctx.set_fonts(fonts);
}

/// 無邊框視窗的縮放。外圍的留白是專用的拖曳區，不會和旁邊的按鈕搶點擊；底部中央畫一條把手。
fn resize_edges(ui: &mut Ui) -> Option<egui::viewport::ResizeDirection> {
    use egui::{viewport::ResizeDirection as D, CursorIcon as I};
    const CORNER: f32 = 22.0;
    let rect = ui.ctx().screen_rect();
    let mut hot = false;
    for (i, strip) in [
        rect.with_max_y(rect.top() + 4.0), rect.with_max_x(rect.left() + SIDE),
        rect.with_min_x(rect.right() - SIDE), rect.with_min_y(rect.bottom() - GRIP),
    ].into_iter().enumerate() {
        let r = ui.interact(strip, egui::Id::new(("edge", i)), Sense::drag());
        hot |= r.hovered() || r.is_pointer_button_down_on();
        if i == 3 {
            let on = r.hovered() || r.dragged();
            let half = if on { 26.0 } else { 16.0 };
            let v = &ui.visuals().widgets;
            let color = if on { v.hovered.fg_stroke.color } else { v.hovered.bg_stroke.color };
            let c = strip.center();
            ui.ctx().layer_painter(ui.layer_id()).hline(c.x - half..=c.x + half, c.y, egui::Stroke::new(3.0_f32, color));
        }
    }
    let p = ui.input(|i| i.pointer.hover_pos()).filter(|_| hot)?;
    // 已經在邊上時，靠近角落就同時調整兩個方向
    let (l, r) = (p.x < rect.left() + SIDE, p.x > rect.right() - SIDE);
    let (t, b) = (p.y < rect.top() + 4.0, p.y > rect.bottom() - GRIP);
    let (near_l, near_r) = (p.x < rect.left() + CORNER, p.x > rect.right() - CORNER);
    let (near_t, near_b) = (p.y < rect.top() + CORNER, p.y > rect.bottom() - CORNER);
    let (l, r) = (l || (t || b) && near_l, r || (t || b) && near_r);
    let (t, b) = (t || (l || r) && near_t, b || (l || r) && near_b);
    let (dir, icon) = match (l, r, t, b) {
        (true, _, true, _) => (D::NorthWest, I::ResizeNwSe),
        (_, true, _, true) => (D::SouthEast, I::ResizeNwSe),
        (_, true, true, _) => (D::NorthEast, I::ResizeNeSw),
        (true, _, _, true) => (D::SouthWest, I::ResizeNeSw),
        (true, ..) => (D::West, I::ResizeHorizontal),
        (_, true, ..) => (D::East, I::ResizeHorizontal),
        (_, _, true, _) => (D::North, I::ResizeVertical),
        (.., true) => (D::South, I::ResizeVertical),
        _ => return None,
    };
    ui.ctx().set_cursor_icon(icon);
    ui.input(|i| i.pointer.primary_pressed()).then_some(dir)
}

#[cfg(test)]
mod tests;
