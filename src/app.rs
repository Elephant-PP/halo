//! 主介面。

use crate::{
    color::{clamp_to_gamut, from_rgb, hex, l_to_lr, lr_to_l, max_chroma, parse_hex, to_rgb, Lch, Rgb, ACHROMATIC, CHROMA_MAX},
    config::{data_dir, Ini, SETTINGS},
    dock::Dock,
    embed::{self, Embed, Grab, Place},
    harmony::{ramp, SCHEMES},
    help,
    hotkeys::Hotkeys,
    link::{self, Cmd, Event, Mode, Options, SharedIni},
    palette::{self, Library, Palette, Swatch},
    tools::{Act, Look, Tools},
    widgets::{self as w, icon_button, Icon, Tip},
    win::{self, Window},
};
use eframe::egui::{self, vec2, Align, Color32, Context, FontData, FontFamily, Key, Layout, Margin, Rect, RichText, Sense, Ui, UiBuilder, ViewportCommand};
use std::{
    sync::{atomic::Ordering, mpsc::{self, Receiver, Sender}, Arc, Mutex},
    time::{Duration, Instant},
};

pub const TITLE: &str = "Halo";
/// 視窗最小的寬與高（邏輯像素）。
pub const MIN_SIZE: [f32; 2] = [200.0, 170.0];
const ROW: f32 = 22.0;
/// 下方面板的預設與最小高度。
const PALETTE_H: f32 = 156.0;
const PALETTE_MIN: f32 = 74.0;
const GAP: f32 = 6.0;
/// 底部留給拉伸視窗的高度
const GRIP: f32 = 14.0;
const PLANE_MIN: f32 = 72.0;
/// 空間不夠時先壓低下方面板，取色面板盡量保有這個高度。
const PLANE_GOOD: f32 = 110.0;
const NOTICE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    Lc,
    Hc,
    L,
    C,
    H,
}
const AXES: [Axis; 5] = [Axis::Lc, Axis::Hc, Axis::L, Axis::C, Axis::H];

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Palette,
    Harmony,
    Ramp,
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
    dark: bool,
    square: bool,
    dock: bool,
    palette: bool,
    embed: bool,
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
            dark: true, square: false, dock: false, palette: true, embed: false,
        };
        for (k, b) in v.fields() {
            *b = ini.flag(k, *b);
        }
        v
    }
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
    status: (bool, String),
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
    placed_in: Option<Place>,
    /// 下方面板想要的高度，與上一格實際顯示的高度
    panel_h: f32,
    panel: Option<f32>,
    /// 取色面板加下方面板的總高度
    room: f32,
    /// 為了展開面板而增加的高度、往上移的距離（像素），收起時還原
    fold: (i32, i32),
    /// 剛按下展開，幾格之內應該要看到面板
    expect_panel: u8,
    /// 正在拖曳排序的色塊
    moving: Option<usize>,
    undo: Option<Library>,
    window: Option<Window>,
    placed: Option<([i32; 4], Instant)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let dir = data_dir();
        let path = dir.join("Config.ini");
        let ini = Ini::load(&path);
        let (lib, lib_notice) = Library::load(dir.join("palettes.json"));
        let notice = ini.as_ref().err().map(|e| format!("无法读取 Config.ini：{e}")).or(lib_notice);
        // 讀取失敗時改用另一個檔名，不碰讀不懂的原檔
        let ini = ini.or_else(|_| Ini::load(dir.join("Config.new.ini"))).expect("不存在的檔案視為空白設定");
        let ini: SharedIni = Arc::new(Mutex::new(ini));
        let opt = options(&ini.lock().unwrap());
        let ctx = cc.egui_ctx.clone();
        let (tx, rx) = link::spawn(opt, ini.clone(), dir.join("session.json"), move || ctx.request_repaint());
        load_fonts(&cc.egui_ctx);
        let mut app = Self::build(ini, lib, tx, rx);
        let ctx = cc.egui_ctx.clone();
        app.tools = Tools::start(move || ctx.request_repaint());
        if let Some(n) = notice {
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
        let (tab, panel_h, fold) = {
            let i = ini.lock().unwrap();
            let n = |k| i.parse::<i32>("panel", k).unwrap_or(0);
            let tab = [Tab::Palette, Tab::Harmony, Tab::Ramp][n("tab").clamp(0, 2) as usize];
            (tab, i.parse("panel", "height").filter(|h| (PALETTE_MIN..=2000.0).contains(h)).unwrap_or(PALETTE_H), (n("grown").max(0), n("raised").max(0)))
        };
        let start = Current::from_rgb([200, 96, 72]);
        Self {
            ini, link, events, view, opt, lib,
            keys: mpsc::channel(),
            cur: start, prev: start.rgb, base: start.lch, hex: hex(start.rgb),
            focus: Axis::Lc, want_c: None, commit_at: None, tab_key: None,
            tab, edit: None, panel_h, panel: None, room: 0.0, fold, expect_panel: 0, moving: None, undo: None,
            status: (false, "正在连接…".into()), notice: None, settings: false, dialog: None,
            hotkeys: None, tools: Default::default(), logo: None, dock: Default::default(),
            embed: Default::default(), grab: None, typing: false, placed_in: None, window: None, placed: None,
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
                Event::Status { ready, text } => self.status = (ready, text),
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
        {
            let mut ini = self.ini.lock().unwrap();
            for (k, b) in self.view.fields() {
                ini.set(SETTINGS, k, *b);
            }
        }
        self.save_ini();
        style(ctx, self.view.dark);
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
                let list = failed.chars().map(String::from).collect::<Vec<_>>().join("、");
                self.say(false, format!("Ctrl+Alt+Shift+{list} 已被其他程序占用"));
            }
        } else if !self.view.global_hotkeys {
            self.hotkeys = None;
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
            Mode::CspDirect => Some("clipstudiopaint.exe".into()),
            Mode::Pick => self.ini.lock().unwrap().get("pick", "exe").map(str::to_owned),
            _ => None,
        }
    }

    fn apply_embed(&mut self) {
        let exe = if self.view.embed { self.embed_target() } else { None };
        // 貼邊隱藏會把視窗移出去，嵌入時不適用
        self.dock.enabled.store(self.view.dock && exe.is_none(), Ordering::Relaxed);
        self.embed.set(exe, self.view.square);
    }

    fn save_ini(&mut self) {
        let r = self.ini.lock().unwrap().save();
        if let Err(e) = r {
            self.say(false, format!("无法写入 Config.ini：{e}"));
        }
    }

    /// 展開或收起下方面板。展開時把視窗加高，取色面板不會被壓小；收起時還原。
    fn open_panel(&mut self, ctx: &Context, open: bool) {
        self.view.palette = open;
        let k = ctx.pixels_per_point();
        if open && self.panel.is_none() {
            self.expect_panel = 3;
            self.fold = self.stretch_window(((self.panel_h + GAP) * k).round() as i32, 0, k);
        } else if !open {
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
            ini.set("panel", "grown", self.fold.0.max(0));
            ini.set("panel", "raised", self.fold.1.max(0));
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
            self.say(false, format!("无法保存色板：{e}"));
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
        if mods.ctrl || mods.alt {
            return;
        }
        for k in presses {
            match k {
                Key::Escape => {
                    self.settings = false;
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
            Act::Settings => self.settings = true,
        }
    }

    fn toggle_embed(&mut self, ctx: &Context) {
        self.view.embed = !self.view.embed;
        if self.view.embed && self.embed_target().is_none() {
            self.say(false, "请先把鼠标停在绘画软件的标题栏上，按 H 键绑定窗口");
        }
        self.apply_view(ctx);
    }

    fn look(&mut self) -> Look {
        Look {
            mode: Some(self.opt.mode), ready: self.status.0, status: self.status.1.clone(),
            fallback: self.opt.fallback, csp5: self.opt.csp5,
            view: self.view.fields().map(|(k, b)| (k, *b)).into(),
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        self.drain();
        while let Ok(a) = self.tools.acts.try_recv() {
            self.act(ctx, a);
        }
        let look = self.look();
        self.tools.publish(look);
        self.keyboard(ctx);
        let fill = ctx.style().visuals.panel_fill;
        let resize = egui::CentralPanel::default().frame(egui::Frame::NONE.fill(fill).inner_margin(Margin { left: 8, right: 8, top: 4, bottom: GRIP as i8 })).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            self.title_bar(ui);
            if self.settings {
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
        self.follow_embed(ctx);
        // 需要準時處理的事：合併送出、訊息消失
        if let Some(t) = self.commit_at {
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
        if icon_button(&mut bar, Icon::Close, "关闭").clicked() {
            bar.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if !embedded && icon_button(&mut bar, Icon::Minimize, "最小化").clicked() {
            bar.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        if matches!(self.opt.mode, Mode::CspDirect | Mode::Pick) {
            let (icon, tip) = match (embedded, self.view.embed) {
                (true, _) => (Icon::PopOut, "取消嵌入，恢复成独立窗口"),
                (false, true) => (Icon::PopOut, "绘画软件打开后会自动嵌入，点击取消"),
                _ => (Icon::Embed, "嵌入绘画软件窗口"),
            };
            if icon_button(&mut bar, icon, tip).clicked() {
                let ctx = bar.ctx().clone();
                self.toggle_embed(&ctx);
            }
        }
        if icon_button(&mut bar, Icon::Settings, if self.settings { "返回" } else { "设置与说明" }).clicked() {
            self.settings = !self.settings;
        }
        let open = self.panel.is_some();
        if !self.settings && w::icon_toggle(&mut bar, Icon::Palette, open, if open { "收起色板与配色" } else { "展开色板与配色" }).clicked() {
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
            let r = ui.add(button.min_size(vec2(0.0, 24.0))).tip("Halo 菜单");
            if r.clicked() {
                let k = ui.ctx().pixels_per_point();
                if let Some(w) = self.window.and_then(Window::rect) {
                    let p = r.rect.left_bottom();
                    self.tools.open_menu((w.left + (p.x * k) as i32, w.top + ((p.y + 3.0) * k) as i32));
                }
            }
            ui.add_space(5.0);
            let (dot, r) = ui.allocate_exact_size(vec2(10.0, 24.0), Sense::hover());
            let color = if self.status.0 { Color32::from_rgb(112, 178, 120) } else { Color32::from_rgb(214, 160, 82) };
            ui.painter().circle_filled(dot.center(), 4.0, color);
            r.tip(format!("{}：{}", self.opt.mode.name(), self.status.1));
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
        self.status = (false, "正在连接…".into());
        self.notice = None;
        self.apply_options();
    }

    fn status_row(&mut self, ui: &mut Ui) {
        if let Some((ok, text, _)) = self.notice.clone() {
            let color = if ok { ui.visuals().text_color() } else { ui.visuals().warn_fg_color };
            if self.undo.is_some() {
                ui.horizontal(|ui| {
                    if ui.button("撤销").clicked() {
                        if let Some(old) = self.undo.take() {
                            self.lib = old;
                            self.save_lib();
                        }
                        self.notice = None;
                    }
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                });
            } else if ui.add(egui::Label::new(RichText::new(text).color(color)).wrap().sense(Sense::click())).tip("点击关闭").clicked() {
                self.notice = None;
            }
        }
        if !self.status.0 {
            ui.horizontal(|ui| {
                if self.opt.mode == Mode::CspDirect && self.status.1.contains("点击连接") {
                    if ui.button("连接").clicked() {
                        self.connect();
                    }
                }
                if self.notice.is_none() {
                    ui.add(egui::Label::new(RichText::new(self.status.1.replace("，点击连接", "")).weak()).truncate()).tip(&self.status.1);
                }
            });
        }
    }

    fn connect(&mut self) {
        self.status = (false, "正在连接…".into());
        self.notice = None;
        let _ = self.link.send(Cmd::Connect);
    }

    fn main_page(&mut self, ui: &mut Ui) {
        let swatches = 34.0;
        // 取色面板加下方面板可用的高度
        let room = ui.available_height() - 3.0 * (ROW + GAP) - swatches - if self.view.slider_only { 0.0 } else { GAP };
        self.room = room + if self.view.slider_only { PLANE_GOOD } else { 0.0 };
        let panel = if self.view.slider_only {
            room - GAP
        } else {
            self.panel_h.min(room - GAP - PLANE_GOOD).max(PALETTE_MIN)
        };
        let least = panel + GAP + if self.view.slider_only { 0.0 } else { PLANE_MIN };
        self.panel = (self.view.palette && panel >= PALETTE_MIN && room >= least).then_some(panel);
        if self.panel.is_some() {
            self.expect_panel = 0;
        } else if self.expect_panel > 0 {
            self.expect_panel -= 1;
            ui.ctx().request_repaint();
            if self.expect_panel == 0 && self.view.palette {
                self.say(false, "空间不够，请把窗口拉高一点再展开");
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
                Axis::L => ("L", "亮度", "l"),
                Axis::C => ("C", "彩度", "c"),
                _ => ("H", "色相", "h"),
            };
            let num_w = if self.view.simple { 0.0 } else { 62.0 };
            let label = rect.with_max_x(rect.left() + 14.0);
            ui.put(label, egui::Label::new(RichText::new(name).weak()).selectable(false)).tip(tip);
            let bar = Rect::from_min_max(egui::pos2(label.right() + 4.0, rect.top()), egui::pos2(rect.right() - num_w, rect.bottom()));
            let room = max_chroma(cur.l, cur.h);
            let (r, v) = match axis {
                Axis::L => {
                    let (r, v) = w::slider(ui, bar, id, l_to_lr(cur.l), self.focus == axis, |t| {
                        let l = lr_to_l(t);
                        Some(Lch { l, c: c0.min(max_chroma(l, cur.h)), h: cur.h })
                    });
                    (r, v.map(|t| Lch { l: lr_to_l(t), ..cur }))
                }
                Axis::C => {
                    let (r, v) = w::slider(ui, bar, id, cur.c / CHROMA_MAX, self.focus == axis, |t| {
                        let c = t * CHROMA_MAX;
                        (c <= room).then_some(Lch { c, ..cur })
                    });
                    (r, v.map(|t| Lch { c: t * CHROMA_MAX, ..cur }))
                }
                _ => {
                    let (r, v) = w::slider(ui, bar, id, cur.h / 360.0, self.focus == axis, |t| {
                        Some(Lch { l: 0.75, c: 0.125, h: t * 360.0 })
                    });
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
        if back.hovered() {
            ui.painter().text(left.center(), egui::Align2::CENTER_CENTER, "换回", egui::FontId::proportional(13.0), w::ink(self.prev));
        }
        if back.tip(format!("上一个颜色 {}", hex(self.prev))).clicked() {
            self.choose(Current::from_rgb(self.prev), true);
        }
        ui.interact(right, ui.id().with("now"), Sense::hover()).tip(format!("当前颜色 {}", hex(self.cur.rgb)));
        if !self.view.simple {
            let edit = egui::TextEdit::singleline(&mut self.hex).font(egui::TextStyle::Monospace).horizontal_align(Align::Center).vertical_align(Align::Center);
            let r = ui.put(Rect::from_min_max(egui::pos2(rect.right() - field + 6.0, rect.top()), rect.max), edit);
            if r.lost_focus() {
                match parse_hex(&self.hex) {
                    Some(rgb) => self.choose(Current::from_rgb(rgb), true),
                    None => self.say(false, "颜色格式应为 #RRGGBB"),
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
                self.panel_h = (rect.bottom() - p.y).clamp(PALETTE_MIN, (rect.bottom() - ui.min_rect().top()).max(PALETTE_MIN));
            }
            if r.drag_stopped() {
                self.panel_h = height; // 拖過頭時以實際顯示的為準
                self.save_panel();
            }
        }
        let tab = self.tab;
        let mut ui = ui.new_child(UiBuilder::new().max_rect(rect));
        ui.set_clip_rect(rect.expand(2.0));
        ui.horizontal(|ui| {
            for (t, name) in [(Tab::Palette, "色板"), (Tab::Harmony, "配色"), (Tab::Ramp, "明暗")] {
                ui.selectable_value(&mut self.tab, t, name);
            }
            if self.tab == Tab::Palette && self.edit.is_none() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.palette_menu(ui));
            }
        });
        match self.tab {
            Tab::Palette => self.palette_grid(&mut ui),
            Tab::Harmony => self.harmony(&mut ui),
            Tab::Ramp => self.ramp(&mut ui),
        }
        if self.tab != tab {
            self.save_panel();
        }
    }

    fn palette_menu(&mut self, ui: &mut Ui) {
        let start = |kind, text: &str| Some(Edit { kind, text: text.to_owned(), focus: true });
        ui.menu_button("管理", |ui| {
            let name = self.lib.current().name.clone();
            let mut close = true;
            if ui.button("新建色板").clicked() {
                self.edit = start(EditKind::NewPalette, "");
            } else if ui.button("重命名").clicked() {
                self.edit = start(EditKind::RenamePalette, &name);
            } else if ui.button("导入…").clicked() {
                self.dialog = Some(Dialog::Import);
            } else if ui.add_enabled(!self.lib.current().colors.is_empty(), egui::Button::new("导出…")).clicked() {
                self.dialog = Some(Dialog::Export);
            } else if ui.button("删除色板").clicked() {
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
                    ui.selectable_value(&mut self.lib.current, i, format!("{}（{}）", p.name, p.colors.len()));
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
        ui.horizontal(|ui| {
            let action = match edit.kind {
                EditKind::DeletePalette => {
                    ui.add(egui::Label::new(format!("删除“{}”？", edit.text)).truncate());
                    "删除"
                }
                _ => {
                    let hint = if matches!(edit.kind, EditKind::RenameSwatch(_)) { "颜色名称" } else { "色板名称" };
                    let r = ui.add(egui::TextEdit::singleline(&mut edit.text).hint_text(hint).desired_width((ui.available_width() - 96.0).max(60.0)));
                    if std::mem::take(&mut edit.focus) {
                        r.request_focus();
                    }
                    ok = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if edit.kind == EditKind::NewPalette { "新建" } else { "确定" }
                }
            };
            ok |= ui.button(action).clicked();
            cancel = ui.button("取消").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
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
                    return self.say_undoable(before, format!("已删除“{}”", p.name));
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
                        item(ui, true, "改名", Act::Rename(i));
                        item(ui, true, "换成当前颜色", Act::Replace(i));
                        item(ui, i > 0, "往前移", Act::Move(i, i.saturating_sub(1)));
                        item(ui, i + 1 < colors.len(), "往后移", Act::Move(i, i + 1));
                        item(ui, true, "删除", Act::Remove(i));
                    });
                }
                if icon_button(ui, Icon::Plus, "加入当前颜色").clicked() {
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
                ui.weak("点击加号，把当前颜色存进来。");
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
                return self.say_undoable(before.expect("上面已備份"), format!("已把 {} 换成 {}", hex(old), hex(now)));
            }
            Some(Act::Remove(i)) => {
                let s = colors.remove(i);
                return self.say_undoable(before.expect("上面已備份"), format!("已删除 {}", s.label()));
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
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for s in SCHEMES {
                let colors = s.colors(self.base);
                ui.horizontal(|ui| {
                    ui.add_sized([54.0, ROW - 2.0], egui::Label::new(RichText::new(s.name).weak()).selectable(false));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("存").tip("存入当前色板").clicked() {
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
            if ui.button("全部存入色板").clicked() {
                save = Some(colors);
            }
        });
        ui.add(egui::Label::new(RichText::new("同一色相，由暗到亮等距排列。").weak()).wrap());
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
            self.say_undoable(before, format!("已把 {n} 个颜色存入“{name}”"));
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
            head(ui, "连接");
            egui::ComboBox::from_id_salt("mode").selected_text(self.opt.mode.name()).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                for m in Mode::ALL {
                    ui.selectable_value(&mut self.opt.mode, m, m.name());
                }
            });
            ui.add(egui::Label::new(RichText::new(&self.status.1).weak()).wrap());
            match self.opt.mode {
                Mode::CspDirect => {
                    if ui.button(if self.status.0 { "重新连接" } else { "连接" }).clicked() {
                        self.connect();
                    }
                    ui.checkbox(&mut self.opt.fallback, "兼容模式").tip("从 CSP 的前景色色块读取颜色");
                }
                Mode::Pick => {
                    ui.checkbox(&mut self.opt.csp5, "兼容 CSP 5.0").tip("给绘画软件更长的反应时间，颜色设置不稳定时勾选");
                    ui.horizontal(|ui| {
                        ui.label("辅助键 Ctrl+Shift+Alt+");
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
                ui.add(egui::Label::new(RichText::new(text).color(c)).wrap());
            }
            for s in help::steps(self.opt.mode, self.opt.key as char) {
                ui.add(egui::Label::new(s).wrap());
            }

            head(ui, "界面");
            let v = &mut self.view;
            if matches!(self.opt.mode, Mode::CspDirect | Mode::Pick) {
                ui.checkbox(&mut v.embed, "嵌入绘画软件窗口").tip("像面板一样贴在 CSP 窗口里，跟着它移动和最小化，点击时不影响 CSP 的快捷键");
            }
            ui.checkbox(&mut v.simple, "简化界面").tip("隐藏数值和 HEX");
            ui.checkbox(&mut v.slider_only, "仅显示滑动条");
            ui.checkbox(&mut v.vertical, "纵向排列");
            ui.checkbox(&mut v.wheel, "色轮");
            ui.add_enabled(v.wheel, egui::Checkbox::new(&mut v.wheel_follow, "色轮跟随当前颜色"));
            ui.checkbox(&mut v.palette, "色板与配色");
            ui.checkbox(&mut v.dark, "深色模式");
            ui.checkbox(&mut v.square, "方形窗口");
            ui.checkbox(&mut v.dock, "自动贴边隐藏").tip("窗口靠在屏幕边缘时，鼠标离开就收起");

            head(ui, "色板");
            for s in help::PALETTE {
                ui.add(egui::Label::new(*s).wrap());
            }

            head(ui, "其他");
            ui.checkbox(&mut v.global_hotkeys, "全局快捷键").tip("Ctrl+Alt+Shift+A/D/S/W/Q/E，在绘画软件里也能调整颜色");
            ui.add(egui::Label::new("黑白滤镜、显示 / 隐藏快捷键、自动隐藏都在左上角的 Halo 菜单里。在任务栏右下角的图标上点右键，也能打开同一份菜单。").wrap());

            head(ui, "快捷键");
            for (k, what) in help::KEYS {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(54.0, 18.0), Sense::hover());
                    ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, k, egui::FontId::proportional(13.0), ui.visuals().strong_text_color());
                    ui.add(egui::Label::new(*what).wrap());
                });
            }

            head(ui, "关于");
            ui.add(egui::Label::new(concat!("Halo ", env!("CARGO_PKG_VERSION"), "，仿写自 @秫稻_ 的 Kroma 1.0.2.2。原版的取色方式来自 Eero Lehtinen 的 Oklch Color Picker（MIT）。")).wrap());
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

    /// 嵌入時的拖曳、焦點與位置記錄。
    fn follow_embed(&mut self, ctx: &Context) {
        let (Some(me), Some(host)) = (self.window, self.embed.host()) else {
            self.grab = None;
            self.typing = false;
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
        // 打字和設定頁的 H、M 綁定需要鍵盤；用完把焦點還給繪畫軟體
        let want = ctx.wants_keyboard_input() || self.settings;
        if want && (!self.typing || ctx.input(|i| i.pointer.any_pressed())) {
            if Window::foreground() != Some(me) {
                me.focus();
            }
        } else if !want && self.typing && Window::foreground() == Some(me) {
            host.focus();
        }
        self.typing = want;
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
                let Some(path) = dialog.add_filter("色板（GPL、ACO、HEX 列表）", &["gpl", "aco", "txt", "hex"]).pick_file() else { return };
                match palette::import(&path) {
                    Ok(p) => {
                        let n = p.colors.len();
                        self.lib.add(p);
                        self.save_lib();
                        self.say(true, format!("已导入 {n} 个颜色"));
                    }
                    Err(e) => self.say(false, format!("导入失败：{e}")),
                }
            }
            Dialog::Export => {
                let name: String = self.lib.current().name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
                let Some(path) = dialog
                    .add_filter("GIMP / Krita 色板", &["gpl"])
                    .add_filter("Photoshop 色板", &["aco"])
                    .add_filter("HEX 列表", &["txt"])
                    .set_file_name(name).save_file() else { return };
                match palette::export(self.lib.current(), &path) {
                    Ok(()) => self.say(true, format!("已导出到 {}", path.display())),
                    Err(e) => self.say(false, format!("导出失败：{e}")),
                }
            }
        }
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
        self.run_dialog(frame);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.tools.stop();
        if let Some(r) = self.window_rect() {
            self.placed = Some((r, Instant::now()));
            self.remember_window(&Context::default(), true);
        }
    }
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

fn load_fonts(ctx: &Context) {
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or("C:\\Windows".into()).join("Fonts");
    let Some(bytes) = ["msyh.ttc", "Deng.ttf", "msjh.ttc", "simhei.ttf"].iter().find_map(|f| std::fs::read(dir.join(f)).ok()) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("cjk".into(), Arc::new(FontData::from_owned(bytes)));
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "cjk".into());
    fonts.families.get_mut(&FontFamily::Monospace).unwrap().push("cjk".into());
    ctx.set_fonts(fonts);
}

/// 無邊框視窗的縮放。外圍的留白是專用的拖曳區，不會和旁邊的按鈕搶點擊；底部中央畫一條把手。
fn resize_edges(ui: &mut Ui) -> Option<egui::viewport::ResizeDirection> {
    use egui::{viewport::ResizeDirection as D, CursorIcon as I};
    const SIDE: f32 = 8.0;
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
