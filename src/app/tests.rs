//! 不開視窗，直接餵滑鼠與鍵盤事件給介面。
use super::*;
use crate::config::temp_dir;
use egui::{pos2, Event as Ev, Modifiers, PointerButton, Pos2};

struct Rig {
    ctx: Context,
    app: App,
    sent: Receiver<Cmd>,
    link: Sender<Event>,
    size: egui::Vec2,
    drawn: Vec<egui::epaint::ClippedShape>,
    cmds: Vec<ViewportCommand>,
}

impl Rig {
    fn new(name: &str) -> Self {
        let dir = temp_dir(name);
        let _ = std::fs::remove_file(dir.join("palettes.json"));
        let _ = std::fs::remove_file(dir.join("Config.ini"));
        let ini = Arc::new(Mutex::new(Ini::load(dir.join("Config.ini")).unwrap()));
        let (tx, sent) = mpsc::channel();
        let (link, rx) = mpsc::channel();
        let mut app = App::build(ini, Library::load(dir.join("palettes.json")).0, tx, rx);
        app.status = Status { ready: true, text: tr!("已连接").into(), ask: false };
        let mut r = Self { ctx: Context::default(), app, sent, link, size: vec2(300.0, 520.0), drawn: vec![], cmds: vec![] };
        r.step(vec![]);
        r.step(vec![]);
        r
    }
    fn step(&mut self, events: Vec<Ev>) {
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), events, focused: true, ..Default::default()
        };
        self.app.hook(&self.ctx, &mut raw);
        let app = &mut self.app;
        let out = self.ctx.run(raw, |ctx| app.show(ctx));
        self.drawn = out.shapes;
        self.cmds = out.viewport_output.into_values().flat_map(|v| v.commands).collect();
    }
    fn press(&mut self, p: Pos2, down: bool) {
        self.step(vec![Ev::PointerMoved(p), Ev::PointerButton { pos: p, button: PointerButton::Primary, pressed: down, modifiers: Modifiers::NONE }]);
    }
    fn click(&mut self, p: Pos2) {
        self.step(vec![Ev::PointerMoved(p)]);
        self.press(p, true);
        self.press(p, false);
    }
    fn tap(&mut self, key: Key) {
        self.step(vec![Ev::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    }
    fn colors(&self) -> Vec<(Rgb, bool)> {
        self.sent.try_iter().filter_map(|c| match c {
            Cmd::Color { rgb, done } => Some((rgb, done)),
            _ => None,
        }).collect()
    }
}

// 300×520 的版面由下往上固定：邊距 14、色板 156、顏色列 34、三條滑桿各 22，間距 6
const Y_L: f32 = 237.0;
const Y_C: f32 = 265.0;
const Y_H: f32 = 293.0;
const Y_COLOR: f32 = 327.0;
const Y_TABS: f32 = 360.0;

#[test]
fn lightness_drag_restores_chroma_and_commits_once() {
    let mut r = Rig::new("ui-drag");
    let start = r.app.cur;
    let x = 26.0 + 6.0 + (300.0 - 8.0 - 26.0 - 12.0) * l_to_lr(start.lch.l) as f32;
    r.step(vec![Ev::PointerMoved(pos2(x, Y_L))]);
    r.press(pos2(x, Y_L), true);
    assert_eq!(r.app.focus, Axis::L);
    r.step(vec![Ev::PointerMoved(pos2(288.0, Y_L))]);
    assert!(r.app.cur.lch.c < 0.01, "接近白色時彩度會降低");
    r.step(vec![Ev::PointerMoved(pos2(x, Y_L))]);
    r.press(pos2(x, Y_L), false);
    assert!((r.app.cur.lch.c - start.lch.c).abs() < 1e-9, "拖回來要恢復彩度");
    assert_eq!(r.app.prev, start.rgb);
    let sent = r.colors();
    assert_eq!(sent.iter().filter(|s| s.1).count(), 1);
    assert_eq!(*sent.last().unwrap(), (r.app.cur.rgb, true));
}

#[test]
fn other_sliders_and_planes_change_their_own_axis() {
    let mut r = Rig::new("ui-axes");
    let a = r.app.cur.lch;
    r.click(pos2(60.0, Y_C));
    let b = r.app.cur.lch;
    assert!(b.c != a.c && b.l == a.l && b.h == a.h && r.app.focus == Axis::C);
    r.click(pos2(200.0, Y_H));
    let c = r.app.cur.lch;
    assert!(c.h != b.h && c.l == b.l && r.app.focus == Axis::H);
    r.click(pos2(60.0, 180.0));
    let d = r.app.cur.lch;
    assert!(d.h == c.h && d.l != c.l && r.app.focus == Axis::Lc);
    r.click(pos2(230.0, 180.0));
    let e = r.app.cur.lch;
    assert!(e.l == d.l && e.h != d.h && r.app.focus == Axis::Hc);
}

#[test]
fn color_from_painting_app_is_kept_exactly() {
    let mut r = Rig::new("ui-adopt");
    r.link.send(Event::Color([17, 99, 203])).unwrap();
    r.step(vec![]);
    assert_eq!((r.app.cur.rgb, r.app.hex.as_str()), ([17, 99, 203], "#1163CB"));
    let hue = r.app.cur.lch.h;
    r.link.send(Event::Color([90, 90, 90])).unwrap();
    r.step(vec![]);
    assert_eq!((r.app.cur.lch.h, r.app.prev), (hue, [17, 99, 203]));
    assert!(r.colors().is_empty(), "收到的顏色不該送回去");

    // 拖曳中忽略軟體回報
    r.step(vec![Ev::PointerMoved(pos2(150.0, Y_L))]);
    r.press(pos2(150.0, Y_L), true);
    let held = r.app.cur.rgb;
    r.link.send(Event::Color([1, 2, 3])).unwrap();
    r.step(vec![]);
    assert_eq!(r.app.cur.rgb, held);
    r.press(pos2(150.0, Y_L), false);
    // 點左半邊換回上一個顏色
    let prev = r.app.prev;
    r.click(pos2(40.0, Y_COLOR));
    assert_eq!((r.app.cur.rgb, r.app.prev), (prev, held));
}

#[test]
fn keyboard_adjusts_and_merges_repeats() {
    let mut r = Rig::new("ui-keys");
    let start = r.app.cur;
    for _ in 0..5 {
        r.tap(Key::D);
    }
    assert!(r.app.cur.lch.l > start.lch.l);
    assert!(r.colors().iter().all(|s| !s.1));
    std::thread::sleep(Duration::from_millis(170));
    r.step(vec![]);
    assert_eq!(r.colors(), vec![(r.app.cur.rgb, true)]);
    assert_eq!(r.app.prev, start.rgb, "連按算同一次調整");
    r.tap(Key::Num5);
    assert_eq!(r.app.focus, Axis::H);
    r.tap(Key::Tab);
    assert_eq!(r.app.focus, Axis::Lc);
    let l = r.app.cur.lch.l;
    r.tap(Key::ArrowLeft);
    assert!(r.app.cur.lch.l < l);
}

#[test]
fn swatches_can_be_saved_and_picked() {
    let mut r = Rig::new("ui-pal");
    let first = r.app.cur.rgb;
    r.click(pos2(20.0, Y_TABS + 26.0));
    assert_eq!(r.app.lib.current().colors, vec![Swatch::new(first)]);
    r.click(pos2(200.0, Y_H));
    assert_ne!(r.app.cur.rgb, first);
    r.colors();
    r.click(pos2(20.0, Y_TABS + 26.0));
    assert_eq!(r.app.cur.rgb, first);
    assert_eq!(r.colors(), vec![(first, true)]);
    let (disk, _) = Library::load(temp_dir("ui-pal").join("palettes.json"));
    assert_eq!(disk.current().colors.len(), 1);
}

#[test]
fn picking_a_harmony_color_keeps_the_scheme() {
    let mut r = Rig::new("ui-harm");
    r.app.tab = Tab::Harmony;
    let (base, first) = (r.app.base, r.app.cur.rgb);
    r.click(pos2(230.0, Y_TABS + 26.0));
    assert_ne!(r.app.cur.rgb, first, "應該點到互補色");
    assert!((r.app.cur.lch.h - (base.h + 180.0).rem_euclid(360.0)).abs() < 1e-6);
    assert_eq!(r.app.base, base);
    r.app.tab = Tab::Ramp;
    r.click(pos2(20.0, Y_TABS + 26.0));
    assert_eq!(r.app.base, base);
    r.click(pos2(150.0, Y_L));
    assert_ne!(r.app.base, base, "自己調整顏色後才更新基準");
}

#[test]
fn every_layout_fits_every_size() {
    let mut r = Rig::new("ui-layout");
    load_fonts(&r.ctx); // 用真正的中文字型量寬度
    for bits in 0..64u32 {
        let on = |n: u32| bits >> n & 1 == 1;
        let v = &mut r.app.view;
        (v.simple, v.vertical, v.slider_only, v.wheel, v.palette) = (on(0), on(1), on(2), on(3), on(4));
        r.app.settings = on(5);
        r.app.opt.mode = Mode::ALL[bits as usize % 6];
        r.app.tab = Tab::ALL[bits as usize % 5].0;
        r.app.page.open = on(5) && on(4);
        for size in [vec2(200.0, 170.0), vec2(300.0, 520.0), vec2(900.0, 260.0), vec2(220.0, 1000.0)] {
            r.size = size;
            r.step(vec![]);
            r.step(vec![]);
            let used = r.ctx.used_size();
            assert!(used.x <= size.x + 0.5, "{bits:06b} 在 {size:?} 超出寬度：{used:?}");
        }
    }
}

#[test]
fn switching_mode_is_saved_with_original_keys() {
    let mut r = Rig::new("ui-mode");
    r.app.set_mode(Mode::Photoshop);
    assert!(matches!(r.sent.try_iter().last(), Some(Cmd::Apply(o)) if o.mode == Mode::Photoshop));
    let ini = Ini::load(temp_dir("ui-mode").join("Config.ini")).unwrap();
    assert!(ini.flag("ps_mode", false));
}

/// 觸控筆輕點時，按下與放開可能落在同一畫格。
#[test]
fn a_tap_within_one_frame_counts() {
    let mut r = Rig::new("ui-tap");
    // 色輪在左側，中心約 (93, 133)，(93, 58) 落在上方的色相環
    for (wheel, plane, x) in [(false, pos2(100.0, 150.0), 200.0), (true, pos2(93.0, 58.0), 120.0)] {
        r.app.view.wheel = wheel;
        r.step(vec![]);
        for p in [plane, pos2(x, Y_L), pos2(x - 60.0, Y_C), pos2(x, Y_H)] {
            r.step(vec![Ev::PointerMoved(p)]);
            r.colors();
            let before = r.app.cur.rgb;
            let button = |pressed| Ev::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            r.step(vec![button(true), button(false)]);
            r.step(vec![]);
            assert_ne!(r.app.cur.rgb, before, "{p:?} wheel {wheel}");
            assert_eq!(r.colors().last(), Some(&(r.app.cur.rgb, true)), "{p:?} wheel {wheel}");
        }
    }
    // 環外的角落不該有反應
    let before = r.app.cur.rgb;
    r.click(pos2(12.0, 48.0));
    assert_eq!(r.app.cur.rgb, before);
}

#[test]
fn embedding_follows_the_mode() {
    let mut r = Rig::new("ui-embed");
    assert!(!r.app.view.embed, "預設不嵌入");
    // 標題列由右往左：關閉、最小化、嵌入，每顆 24，間距 2
    r.click(pos2(292.0 - 12.0 - 52.0, 17.0));
    assert!(r.app.view.embed);
    assert!(Ini::load(temp_dir("ui-embed").join("Config.ini")).unwrap().flag("embed_csp", false));
    assert_eq!(r.app.embed_target().as_deref(), Some("clipstudiopaint.exe"));
    r.app.set_mode(Mode::Pick);
    assert_eq!(r.app.embed_target(), None, "還沒綁定視窗");
    r.app.ini.lock().unwrap().set("pick", "exe", "other.exe");
    assert_eq!(r.app.embed_target().as_deref(), Some("other.exe"));
    r.app.set_mode(Mode::Sai2);
    assert_eq!(r.app.embed_target(), None);
    assert!(r.app.view.embed, "換回 CSP 時照舊嵌入");
}

/// 回歸：視窗不夠高時，展開按鈕曾經完全沒有反應。
#[test]
fn the_panel_button_always_does_something() {
    for (name, size) in [("ui-panel-a", vec2(359.0, 382.0)), ("ui-panel-b", vec2(200.0, 330.0)), ("ui-panel-c", vec2(300.0, 900.0))] {
        let mut r = Rig::new(name);
        r.size = size;
        r.step(vec![]);
        // 由右往左：關閉、最小化、嵌入、設定、面板
        let button = pos2(size.x - 8.0 - 12.0 - 4.0 * 26.0, 17.0);
        for _ in 0..2 {
            let was = r.app.panel.is_some();
            r.click(button);
            r.step(vec![]);
            assert_eq!(r.app.panel.is_some(), !was, "{size:?}");
        }
        let h = r.app.panel.unwrap_or(PALETTE_MIN);
        assert!(h >= PALETTE_MIN && r.app.room - h >= PLANE_MIN, "{size:?} {h} {}", r.app.room);
    }
    // 真的放不下時要說出來
    let mut r = Rig::new("ui-panel-d");
    r.app.view.palette = false;
    r.size = vec2(300.0, 200.0);
    r.step(vec![]);
    r.click(pos2(300.0 - 124.0, 17.0));
    for _ in 0..4 {
        r.step(vec![]);
    }
    assert!(r.app.notice.as_ref().is_some_and(|n| !n.0 && n.1.contains("空间不够")));
}

#[test]
fn the_panel_height_and_tab_are_remembered() {
    let mut r = Rig::new("ui-divider");
    let top = Y_TABS - 10.0; // 面板上緣，再往上是 6 高的分隔
    r.step(vec![Ev::PointerMoved(pos2(150.0, top - 3.0))]);
    r.press(pos2(150.0, top - 3.0), true);
    r.step(vec![Ev::PointerMoved(pos2(150.0, top - 20.0))]);
    r.step(vec![Ev::PointerMoved(pos2(150.0, top - 44.0))]);
    r.press(pos2(150.0, top - 44.0), false);
    r.step(vec![]);
    let h = r.app.panel.unwrap();
    assert!((h - (PALETTE_H + 44.0)).abs() < 4.0, "{h}");
    r.click(pos2(60.0, 520.0 - 8.0 - h + 12.0));
    assert!(r.app.tab == Tab::Harmony);
    let ini = Ini::load(temp_dir("ui-divider").join("Config.ini")).unwrap();
    assert_eq!((ini.parse::<f32>("panel", "height"), ini.get("panel", "tab")), (Some(h.round()), Some("1")));
}

#[test]
fn swatches_reorder_by_dragging_and_deletes_can_be_undone() {
    let mut r = Rig::new("ui-order");
    let c = [[250, 0, 0], [0, 250, 0], [0, 0, 250]];
    r.app.lib.current_mut().colors = c.iter().map(|c| Swatch::new(*c)).collect();
    r.step(vec![]);
    let colors = |r: &Rig| r.app.lib.current().colors.iter().map(|s| s.color).collect::<Vec<_>>();
    let at = |i: usize| pos2(20.0 + 28.0 * i as f32, Y_TABS + 26.0);
    r.step(vec![Ev::PointerMoved(at(0))]);
    r.press(at(0), true);
    r.step(vec![Ev::PointerMoved(at(1))]);
    r.step(vec![Ev::PointerMoved(at(2))]);
    r.press(at(2), false);
    assert_eq!(colors(&r), [c[1], c[2], c[0]]);
    r.colors();
    r.click(at(1));
    assert_eq!(r.app.cur.rgb, c[2], "拖曳之後照常可以點選");

    let before = r.app.lib.clone();
    r.app.lib.current_mut().colors.remove(0);
    r.app.say_undoable(before, "已删除".into());
    r.step(vec![]);
    r.click(pos2(24.0, 50.0));
    assert_eq!(colors(&r), [c[1], c[2], c[0]]);
    assert!(r.app.notice.is_none() && r.app.undo.is_none());
    let (disk, _) = Library::load(temp_dir("ui-order").join("palettes.json"));
    assert_eq!(disk.current().colors.len(), 3);
}

/// 回歸：提示框曾經擋住窄視窗裡的按鈕。停留到提示出現之後，每顆按鈕都要點得到。
#[test]
fn title_buttons_work_at_every_width_even_with_tips() {
    for w in [200.0, 230.0, 359.0] {
        for wait in [1, 45] {
            // 由右往左：最小化略過，嵌入、設定、面板
            for (n, name) in [(2, "嵌入"), (3, "设置"), (4, "面板")] {
                for dx in [-9.0, 0.0, 9.0] {
                    let mut r = Rig::new("ui-title");
                    r.size = vec2(w, 382.0);
                    r.step(vec![]);
                    let p = pos2(w - 20.0 - 26.0 * n as f32 + dx, 17.0);
                    let state = |r: &Rig| (r.app.view.embed, r.app.settings, r.app.view.palette);
                    let was = state(&r);
                    r.step(vec![Ev::PointerMoved(p)]);
                    for _ in 0..wait {
                        r.step(vec![]);
                    }
                    r.press(p, true);
                    r.press(p, false);
                    let now = state(&r);
                    let changed = [now.0 != was.0, now.1 != was.1, now.2 != was.2];
                    assert_eq!(changed, [n == 2, n == 3, n == 4], "{name} 寬 {w} 停留 {wait} 偏移 {dx}");
                }
            }
        }
    }
}

#[test]
fn tips_appear_after_a_pause_and_stay_inside_the_window() {
    let mut r = Rig::new("ui-tips");
    r.size = vec2(200.0, 382.0);
    r.step(vec![]);
    let tip = |r: &Rig| r.drawn.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text().contains("色板与配色") => Some(t.visual_bounding_rect()),
        _ => None,
    });
    for x in [60.0, 66.0, 72.0, 76.0] {
        r.step(vec![Ev::PointerMoved(pos2(x, 17.0))]);
    }
    assert!(tip(&r).is_none(), "移動中不顯示");
    for _ in 0..45 {
        r.step(vec![]);
    }
    let b = tip(&r).expect("停留後要出現提示");
    assert!(b.left() >= 0.0 && b.right() <= 200.0 && b.top() > 29.0, "{b:?}");
    r.step(vec![Ev::PointerMoved(pos2(76.0, 200.0))]);
    r.step(vec![]);
    assert!(tip(&r).is_none());
}

/// 回歸：底邊只有 5 像素能抓，而且「存」按鈕會把點擊搶走。
#[test]
fn window_edges_are_easy_to_grab() {
    use egui::viewport::ResizeDirection as D;
    for tab in [0.0, 36.0, 72.0] {
        for (x, y, want) in [
            (150.0, 519.0, D::South), (150.0, 507.0, D::South), (285.0, 507.0, D::SouthEast), (270.0, 510.0, D::South),
            (299.0, 519.0, D::SouthEast), (294.0, 502.0, D::SouthEast), (10.0, 512.0, D::SouthWest), (293.0, 250.0, D::East), (6.0, 250.0, D::West),
        ] {
            let mut r = Rig::new("ui-edges");
            r.click(pos2(24.0 + tab, Y_TABS));
            let colors = r.app.lib.current().colors.len();
            let p = pos2(x, y);
            r.step(vec![Ev::PointerMoved(p)]);
            r.press(p, true);
            assert!(r.cmds.contains(&ViewportCommand::BeginResize(want)), "{x},{y}: {:?}", r.cmds);
            r.press(p, false);
            assert_eq!(r.app.lib.current().colors.len(), colors);
            assert!(r.colors().is_empty(), "不能順便改到顏色");
        }
    }
}

#[test]
fn menu_choices_take_effect() {
    let mut r = Rig::new("ui-menu");
    let go = |r: &mut Rig, a| {
        r.app.tools.test.send(a).unwrap();
        r.step(vec![]);
    };
    let dark = r.app.view.dark;
    go(&mut r, Act::View("dark_theme"));
    assert_ne!(r.app.view.dark, dark);
    go(&mut r, Act::Mode(Mode::Sai2));
    assert_eq!(r.app.opt.mode, Mode::Sai2);
    go(&mut r, Act::Settings);
    assert!(r.app.settings);
    let open = r.app.view.palette;
    go(&mut r, Act::View("show_palette"));
    assert!(!r.app.settings && r.app.view.palette != open);
    go(&mut r, Act::Import);
    assert_eq!(r.app.dialog, Some(Dialog::Import));
}

// ---------------------------------------------------------------- 混色

impl Rig {
    fn button(&mut self, p: Pos2, button: PointerButton, pressed: bool) {
        self.step(vec![Ev::PointerMoved(p), Ev::PointerButton { pos: p, button, pressed, modifiers: Modifiers::NONE }]);
    }
    fn stroke(&mut self, path: &[Pos2]) {
        self.button(path[0], PointerButton::Primary, true);
        for p in &path[1..] {
            self.step(vec![Ev::PointerMoved(*p)]);
        }
        self.button(*path.last().unwrap(), PointerButton::Primary, false);
    }
    fn mixing(name: &str, tab: Tab) -> Self {
        let mut r = Rig::new(name);
        r.size = vec2(300.0, 640.0);
        r.app.show_tab(&r.ctx.clone(), tab);
        r.step(vec![]);
        r.step(vec![]);
        assert_eq!(r.app.panel, Some(MIX_H));
        r
    }
}

#[test]
fn oil_paint_mixes_on_the_board_and_can_be_picked() {
    use mix::Tool;
    let mut r = Rig::mixing("ui-oil", Tab::Oil);
    let y = 640.0 - GRIP - 60.0;
    // 目前顏色：點一下，右鍵吸回來就是同一個顏色
    r.app.choose(Current::from_rgb([0, 80, 180]), true);
    r.stroke(&[pos2(60.0, y), pos2(75.0, y)]);
    r.app.choose(Current::from_rgb([255, 216, 0]), true);
    r.stroke(&[pos2(120.0, y), pos2(135.0, y)]);
    r.colors();
    r.button(pos2(68.0, y), PointerButton::Secondary, true);
    assert_eq!((r.app.cur.rgb, r.app.prev), ([0, 80, 180], [255, 216, 0]));
    r.step(vec![Ev::PointerMoved(pos2(128.0, y))]);
    r.step(vec![Ev::PointerMoved(pos2(68.0, y))]);
    r.button(pos2(68.0, y), PointerButton::Secondary, false);
    assert_eq!((r.app.cur.rgb, r.app.prev), ([0, 80, 180], [255, 216, 0]), "拖著吸色時，換回的是開始之前的顏色");
    assert_eq!(r.colors().last(), Some(&([0, 80, 180], true)), "吸到的顏色會送到繪畫軟體");
    // 攪在一起是綠色
    r.app.mix.choose(false, Tool::Stir, 0);
    let path: Vec<_> = (0..120).map(|i| pos2(98.0 + 38.0 * (i as f32 * 0.5).cos(), y + 6.0 * (i as f32 * 0.5).sin())).collect();
    r.stroke(&path);
    r.app.mix.choose(false, Tool::Pick, 0);
    r.click(pos2(98.0, y));
    let green = r.app.cur.lch;
    assert!((110.0..190.0).contains(&green.h) && green.c > 0.04, "{green:?}");
    // 撤銷回到空的
    let ctrl = Modifiers { ctrl: true, command: true, ..Default::default() };
    let ctrl_z = Ev::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: ctrl };
    for _ in 0..3 {
        let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, r.size)), events: vec![ctrl_z.clone()], modifiers: ctrl, focused: true, ..Default::default() };
        r.app.hook(&r.ctx, &mut raw);
        let app = &mut r.app;
        let _ = r.ctx.run(raw, |ctx| app.show(ctx));
    }
    assert!(r.app.mix.oil.is_empty());
}

#[test]
fn a_quick_pen_tap_still_leaves_paint() {
    for tab in [Tab::Oil, Tab::Water] {
        let mut r = Rig::mixing("ui-mix-tap", tab);
        let p = pos2(150.0, 640.0 - GRIP - 60.0);
        r.step(vec![Ev::PointerMoved(p)]);
        let button = |pressed| Ev::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        r.step(vec![button(true), button(false)]);
        assert!(!r.app.mix.oil.is_empty() || !r.app.mix.water.is_empty(), "{tab:?}");
    }
}

impl Rig {
    /// 用數位筆畫一筆，順序和實際收到的一樣：同一格先是帶壓力的觸控事件，再是滑鼠事件；
    /// 提筆時壓力回報為 0，「放開」和「離開」也在同一格。
    fn pen(&mut self, path: &[Pos2], force: f32) {
        let pen = |phase, pos, force| Ev::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: Some(force) };
        let button = |pos, pressed| Ev::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for (i, p) in path.iter().enumerate() {
            let phase = if i == 0 { egui::TouchPhase::Start } else { egui::TouchPhase::Move };
            let mut events = vec![pen(phase, *p, force), Ev::PointerMoved(*p)];
            if i == 0 {
                events.push(button(*p, true));
            }
            self.step(events);
        }
        let end = path[path.len() - 1];
        self.step(vec![pen(egui::TouchPhase::End, end, 0.0), button(end, false), Ev::PointerGone]);
        self.step(vec![]);
    }
    /// 油彩盤面某一直行塗到了幾格。
    fn thickness(&self, x: f32) -> usize {
        let oil = &self.app.mix.oil;
        (0..oil.size().1).filter(|y| oil.pick((x, *y as f32)).is_some()).count()
    }
}

#[test]
fn a_pen_paints_with_pressure() {
    let y = 640.0 - GRIP - 70.0;
    let line: Vec<_> = (0..=20).map(|i| pos2(60.0 + 8.0 * i as f32, y)).collect();
    // 每次都從頭開始，筆毛的分布才會相同
    let width = |force: Option<f32>| {
        let mut r = Rig::mixing("ui-mix-pen", Tab::Oil);
        match force {
            Some(f) => r.pen(&line, f),
            None => r.stroke(&line),
        }
        r.thickness(r.app.mix.oil.size().0 as f32 / 2.0)
    };
    let (mouse, hard, soft) = (width(None), width(Some(1.0)), width(Some(0.15)));
    assert!(mouse.abs_diff(hard) <= 1, "壓到底和滑鼠一樣粗：{mouse} {hard}");
    assert!(soft > 2 && soft * 3 < hard * 2, "輕壓要比較細：{soft} {hard}");
}

#[test]
fn a_pen_tap_leaves_a_full_dot_and_can_choose_paint() {
    let mut r = Rig::mixing("ui-mix-tap", Tab::Oil);
    let at = pos2(100.0, 640.0 - GRIP - 70.0);
    r.stroke(&[at]);
    let mouse = r.app.mix.oil.amount();
    r.app.mix.oil.clear();
    r.pen(&[at, at], 1.0);
    let tap = r.app.mix.oil.amount();
    assert!(mouse > 50.0 && (mouse - tap).abs() < mouse * 0.05, "提筆時壓力變成 0，不能讓整點變薄：{mouse} {tap}");
    // 點顏料：放開與離開同一格也要算點到
    let before = r.app.mix.oil_paint();
    r.pen(&[pos2(150.0, 640.0 - GRIP - MIX_H + 38.0); 2], 0.6);
    assert_ne!(r.app.mix.oil_paint(), before);
}

#[test]
fn watercolor_flows_while_shown_and_dries() {
    let mut r = Rig::mixing("ui-water", Tab::Water);
    let y = 640.0 - GRIP - 60.0;
    r.stroke(&[pos2(100.0, y), pos2(180.0, y)]);
    assert!(r.app.mix.water.is_wet());
    let wet = r.app.mix.water.pick((92.0 - 8.0, 60.0));
    std::thread::sleep(Duration::from_millis(80));
    r.step(vec![]);
    r.app.mix.water.dry();
    r.step(vec![]);
    assert!(!r.app.mix.water.is_wet() && !r.app.mix.water.is_empty(), "{wet:?}");
}

#[test]
fn mixing_tabs_keep_their_own_height() {
    let mut r = Rig::new("ui-mix-height");
    let ctx = r.ctx.clone();
    r.app.switch_tab(&ctx, Tab::Oil);
    r.step(vec![]);
    let shown = r.app.panel.unwrap();
    assert!(shown > PALETTE_H, "視窗不能加高時，先借用取色面板的空間：{shown}");
    r.app.switch_tab(&ctx, Tab::Ramp);
    r.step(vec![]);
    assert_eq!(r.app.panel, Some(PALETTE_H));
    let ini = Ini::load(temp_dir("ui-mix-height").join("Config.ini")).unwrap();
    assert_eq!((ini.get("panel", "tab"), ini.parse::<f32>("panel", "mix_height")), (Some("2"), Some(MIX_H)));
}

// ---------------------------------------------------------------- 快捷欄

impl Rig {
    /// 畫面上某段文字的中心；同樣的字出現多次時依畫的順序。
    fn text(&self, s: &str) -> Vec<Pos2> {
        fn walk(shape: &egui::Shape, s: &str, out: &mut Vec<Pos2>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, s, out)),
                egui::Shape::Text(t) if t.galley.text() == s => out.push(t.pos + t.galley.size() / 2.0),
                _ => {}
            }
        }
        let mut out = vec![];
        self.drawn.iter().for_each(|c| walk(&c.shape, s, &mut out));
        out
    }
    fn bar_page(name: &str) -> Self {
        let mut r = Rig::new(name);
        load_fonts(&r.ctx);
        r.app.bar_path = temp_dir(name).join("quickbar.json");
        let _ = std::fs::remove_file(&r.app.bar_path);
        r.size = vec2(343.0, 1500.0);
        r.app.tools.test.send(Act::EditBar).unwrap();
        r.step(vec![]);
        r.step(vec![]);
        r
    }
    fn saved_bar(&self) -> quickbar::Config {
        quickbar::Config::load(&self.app.bar_path).0
    }
}

#[test]
fn quick_bar_changes_the_color_like_the_picker_does() {
    let mut r = Rig::new("ui-bar-acts");
    let start = r.app.cur;
    let tell = |r: &mut Rig, a: Act| {
        r.app.tools.test.send(a).unwrap();
        r.step(vec![]);
    };
    // 拖曳：過程中一直送，放開才算完成，「換回」回到開始之前
    for l in [0.3, 0.4, 0.5] {
        tell(&mut r, Act::Drag(Lch { l, c: 0.05, h: 200.0 }));
    }
    r.link.send(Event::Color([1, 2, 3])).unwrap();
    tell(&mut r, Act::Commit);
    let sent = r.colors();
    assert_eq!((sent.len(), sent.iter().filter(|s| s.1).count()), (4, 1));
    assert_eq!((r.app.prev, sent[3]), (start.rgb, (r.app.cur.rgb, true)), "拖曳中軟體回報的顏色不能蓋掉");
    // 連按幾次「變亮」合併成一個動作
    let before = r.app.cur.rgb;
    for l in [0.55, 0.6] {
        let c = r.app.cur.lch;
        tell(&mut r, Act::Step(Lch { l, ..c }));
    }
    assert_eq!(r.app.prev, before);
    // 明暗階梯的色塊不改變基準
    let base = r.app.base;
    tell(&mut r, Act::Pick { lch: from_rgb([9, 9, 60]), rgb: [9, 9, 60], rebase: false });
    assert_eq!((r.app.cur.rgb, r.app.base), ([9, 9, 60], base));
    // 存入色板可以撤銷
    let n = r.app.lib.current().colors.len();
    tell(&mut r, Act::Save);
    assert_eq!((r.app.lib.current().colors.len(), r.app.undo.is_some()), (n + 1, true));
    tell(&mut r, Act::Tab(4));
    assert!(r.app.tab == Tab::Water && r.app.view.palette);
    let look = r.app.look();
    assert_eq!((look.rgb, look.palette.len(), look.prev), ([9, 9, 60], n + 1, r.app.prev));
}

#[test]
fn a_hidden_window_still_follows_colors_and_the_quick_bar() {
    let mut r = Rig::new("ui-hidden");
    let ctx = r.ctx.clone();
    r.link.send(Event::Color([17, 99, 203])).unwrap();
    r.app.background(&ctx);
    assert_eq!(r.app.cur.rgb, [17, 99, 203]);
    r.app.tools.test.send(Act::Pick { lch: from_rgb([200, 10, 10]), rgb: [200, 10, 10], rebase: true }).unwrap();
    r.app.background(&ctx);
    assert_eq!(r.colors(), [([200, 10, 10], true)]);
    // 連按的合併也要照常送出最後的結果
    r.app.tools.test.send(Act::Step(from_rgb([210, 20, 20]))).unwrap();
    r.app.background(&ctx);
    r.app.commit_at = Some(Instant::now());
    r.app.background(&ctx);
    assert!(r.colors().last().unwrap().1);
}

#[test]
fn colors_that_stay_are_remembered_once() {
    let mut r = Rig::new("ui-recent");
    for rgb in [[10, 20, 30], [40, 50, 60], [10, 20, 30]] {
        r.link.send(Event::Color(rgb)).unwrap();
        r.step(vec![]);
        r.app.settle = Some(Instant::now());
        r.step(vec![]);
    }
    // 一閃而過的顏色不算
    r.link.send(Event::Color([1, 1, 1])).unwrap();
    r.step(vec![]);
    r.link.send(Event::Color([90, 90, 90])).unwrap();
    r.step(vec![]);
    assert_eq!(r.app.recent, [[10, 20, 30], [40, 50, 60]]);
}

#[test]
fn quick_bar_can_be_customised() {
    let mut r = Rig::bar_page("ui-bar-page");
    let ids = |c: &quickbar::Config| c.items.clone();
    let default = ids(&r.app.bar);
    // 點擊移除，再從下面加回來會排到最後
    r.click(r.text("互补色")[0]);
    assert_eq!(r.app.bar.items.len(), default.len() - 1);
    assert_eq!(r.saved_bar(), r.app.bar, "立即存檔");
    r.step(vec![]);
    r.click(r.text("互补色")[0]);
    assert_eq!(*r.app.bar.items.last().unwrap(), quickbar::Entry::Item("complement".into()));
    // 拖到第一格
    r.step(vec![]);
    let (from, to) = (r.text("互补色")[0], r.text("取色面板")[0]);
    r.press(from, true);
    r.step(vec![Ev::PointerMoved(from + vec2(-12.0, -8.0))]);
    r.step(vec![Ev::PointerMoved(to)]);
    r.press(to, false);
    r.step(vec![]);
    assert_eq!(r.app.bar.items[0], quickbar::Entry::Item("complement".into()));
    assert_eq!(r.app.bar.items.len(), default.len());
    // 自己的按鍵：錄到之後才能加入
    let n = r.app.bar.items.len();
    r.click(r.text("添加")[0]);
    assert_eq!(r.app.bar.items.len(), n);
    r.app.page.name = "撤销".into();
    r.app.tools.test.send(Act::Recorded(crate::tools::Combo::parse("^z").unwrap())).unwrap();
    r.step(vec![]);
    assert_eq!(r.text("Ctrl+Z").len(), 1);
    r.click(r.text("添加")[0]);
    r.step(vec![]);
    assert_eq!(*r.app.bar.items.last().unwrap(), quickbar::Entry::Key { name: "撤销".into(), keys: "^z".into() });
    // 還原預設後可以撤銷
    let mine = ids(&r.app.bar);
    r.click(r.text("恢复默认")[0]);
    assert_eq!(r.app.bar.items, default);
    r.step(vec![]);
    r.click(r.text("撤销")[0]);
    assert_eq!((ids(&r.app.bar), ids(&r.saved_bar())), (mine.clone(), mine));
    // Esc 回到取色
    r.tap(Key::Escape);
    assert!(!r.app.settings && !r.app.page.open);
}

// ---------------------------------------------------------------- 速度

/// 介面每一格要花多久，不含顯示卡的部分。量測用，平常不跑。
#[test]
#[ignore]
fn speed() {
    use mix::Tool;
    fn measure(name: &str, r: &mut Rig, n: usize, mut at: impl FnMut(usize) -> Vec<Ev>) {
        let mut spent: Vec<f64> = (0..n).map(|i| {
            let events = at(i);
            let t = Instant::now();
            r.step(events);
            let shapes = std::mem::take(&mut r.drawn);
            std::hint::black_box(r.ctx.tessellate(shapes, 1.5));
            t.elapsed().as_secs_f64() * 1e3
        }).collect();
        spent.sort_by(f64::total_cmp);
        println!("{name}：中位 {:.2} ms，最慢 5% {:.2} ms", spent[n / 2], spent[n * 95 / 100]);
    }
    let button = |pos, pressed| Ev::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let wave = |i: usize, x: f32, y: f32| Ev::PointerMoved(pos2(x + (i % 90) as f32, y + (i / 9 % 9) as f32));
    for (tab, name) in Tab::ALL {
        let mut r = Rig::new("ui-speed");
        r.size = vec2(360.0, 640.0);
        r.app.show_tab(&r.ctx.clone(), tab);
        r.step(vec![]);
        r.step(vec![]);
        measure(&format!("{name}：滑鼠移過"), &mut r, 400, |i| vec![wave(i, 20.0, 60.0)]);
        if tab == Tab::Palette {
            r.press(pos2(60.0, 80.0), true);
            measure("拖曳選色", &mut r, 400, |i| vec![wave(i, 40.0, 70.0)]);
            r.press(pos2(60.0, 80.0), false);
            r.app.view.wheel = true;
            measure("色輪：滑鼠移過", &mut r, 400, |i| vec![wave(i, 20.0, 60.0)]);
        }
        if tab.mixes() {
            let water = tab == Tab::Water;
            r.app.mix.choose(water, Tool::Brush, 4);
            let y = 640.0 - GRIP - 130.0;
            r.step(vec![Ev::PointerMoved(pos2(20.0, y)), button(pos2(20.0, y), true)]);
            // 每 1/60 秒動 6 個像素，來回塗滿
            measure(&format!("{name}：塗抹中"), &mut r, 400, |i| {
                if water {
                    std::thread::sleep(Duration::from_millis(8));
                }
                let x = i as f32 * 6.0 % 640.0;
                vec![Ev::PointerMoved(pos2(20.0 + if x < 320.0 { x } else { 640.0 - x }, y + i as f32 * 0.3))]
            });
            r.step(vec![button(pos2(20.0, y), false)]);
        }
    }
}

#[test]
fn picking_colours_leaves_the_keyboard_to_the_painting_app() {
    let mut r = Rig::new("ui-focus");
    let k = r.ctx.pixels_per_point();
    let takes = |r: &Rig, x: f32, y: f32| r.app.takes_focus(&r.ctx, (x * k) as i32, (y * k) as i32);
    let pass = |r: &Rig, key: u8, mods: u32| r.app.pass_key(&r.ctx, key as u32, mods);
    // 獨立視窗：想用鍵盤調色就點標題列；搬動、拉邊緣也照常啟用
    assert!(takes(&r, 150.0, 15.0) && takes(&r, 3.0, 200.0) && takes(&r, 150.0, 512.0));
    assert!(!pass(&r, b'S', 0), "單獨按 S 是調低彩度");

    // 嵌入時點哪裡都不拿鍵盤，萬一拿到了也全部轉交
    r.app.embed.pretend(Some(Window(1 as _)));
    for (x, y) in [(150.0, 15.0), (150.0, 100.0), (3.0, 200.0), (150.0, 512.0)] {
        assert!(!takes(&r, x, y), "({x}, {y})");
    }
    assert!(pass(&r, b'S', MOD_CONTROL) && pass(&r, b'S', 0) && pass(&r, b'Z', MOD_CONTROL));
    assert!(!pass(&r, 0x11, MOD_CONTROL), "單獨的 Ctrl 不用轉交");
    // 在設定頁等著按 H、M 綁定時，這兩個鍵留下來
    (r.app.settings, r.app.opt.fallback) = (true, true);
    assert!(!pass(&r, b'M', 0) && pass(&r, b'S', MOD_CONTROL));
    (r.app.settings, r.app.opt.fallback) = (false, false);

    // 正在輸入框打字時全部留下來
    r.app.embed.pretend(None);
    r.app.view.simple = false;
    r.click(pos2(255.0, Y_COLOR));
    r.step(vec![]);
    assert!(r.ctx.wants_keyboard_input(), "HEX 輸入框");
    r.app.embed.pretend(Some(Window(1 as _)));
    assert!(!pass(&r, b'S', MOD_CONTROL) && !pass(&r, b'A', 0));
}

// ---------------------------------------------------------------- 語言與深淺色

impl Rig {
    /// 畫面上所有的文字：內容、實際範圍、允許的範圍。
    fn texts(&self) -> Vec<(Arc<egui::Galley>, Rect, Rect)> {
        fn walk(shape: &egui::Shape, clip: Rect, out: &mut Vec<(Arc<egui::Galley>, Rect, Rect)>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|x| walk(x, clip, out)),
                egui::Shape::Text(t) => out.push((t.galley.clone(), t.galley.rect.translate(t.pos.to_vec2()), clip)),
                _ => {}
            }
        }
        let mut out = vec![];
        self.drawn.iter().for_each(|c| walk(&c.shape, c.clip_rect, &mut out));
        out
    }
}

/// 每種語言、每個頁面：沒有漏翻的句子、字型裡都有這些字、左右沒有超出畫面。
#[test]
fn every_language_reads_right_on_every_page() {
    let mut bad = std::collections::BTreeSet::new();
    std::thread::scope(|s| {
        let all: Vec<_> = Lang::ALL.into_iter().map(|l| s.spawn(move || {
            let mut bad = vec![];
            lang::set(l); // 第一個色板的名稱在建立時就決定了
            let mut r = Rig::new(&format!("ui-lang-{}", l.code()));
            r.app.view.lang = Some(l);
            r.app.apply_view(&r.ctx.clone());
            load_fonts(&r.ctx);
            assert_eq!(lang::now(), l);
            for size in [vec2(200.0, 1600.0), vec2(260.0, 1600.0), vec2(300.0, 1600.0), vec2(360.0, 1600.0)] {
                r.size = size;
                for page in 0..14 {
                    let a = &mut r.app;
                    (a.settings, a.page.open, a.view.simple) = (page >= 6, page == 13, page == 5);
                    a.tab = Tab::ALL[page.min(4)].0;
                    a.opt.mode = Mode::ALL[page.saturating_sub(6).min(5)];
                    if page == 12 {
                        a.settings = false;
                        a.tab = Tab::Palette;
                        a.say_undoable(a.lib.clone(), tr!("已把 {0} 换成 {1}", "#FFFFFF", "#000000"));
                    }
                    r.step(vec![]);
                    r.step(vec![]);
                    let where_ = format!("{l:?} 寬 {} 第 {page} 頁", size.x);
                    if r.ctx.used_size().x > size.x + 0.5 {
                        bad.push(format!("{where_}：版面寬 {}", r.ctx.used_size().x));
                    }
                    for (g, area, clip) in r.texts() {
                        let text = Lang::ALL.iter().fold(g.text().replace("秫稻", ""), |s, l| s.replace(l.name(), ""));
                        if !matches!(l, Lang::Hans | Lang::Hant | Lang::Ja) && text.chars().any(|c| ('\u{3400}'..'\u{A000}').contains(&c)) {
                            bad.push(format!("{where_}：沒有翻譯「{text}」"));
                        }
                        for s in &g.job.sections {
                            let part: String = g.text()[s.byte_range.clone()].chars().filter(|c| *c != '\n').collect();
                            if !r.ctx.fonts(|f| f.has_glyphs(&s.format.font_id, &part)) {
                                bad.push(format!("{where_}：缺字「{part}」"));
                            }
                        }
                        for x in g.rows.windows(2) {
                            let edge = |c: Option<&egui::epaint::text::Glyph>, list: &str| c.is_some_and(|c| list.contains(c.chr));
                            if edge(x[1].glyphs.first(), w::FIRST) || edge(x[0].glyphs.last(), w::LAST) {
                                bad.push(format!("{where_}：標點換行的位置不對「{}」", g.text()));
                            }
                        }
                        if area.right() > clip.right().min(size.x) + 1.0 || area.left() < clip.left().max(0.0) - 1.0 {
                            bad.push(format!("{where_}：「{}」超出 {:.0}..{:.0}，可用 {:.0}..{:.0}", g.text(), area.left(), area.right(), clip.left(), clip.right()));
                        }
                    }
                }
            }
            bad
        })).collect();
        all.into_iter().for_each(|t| bad.extend(t.join().unwrap()));
    });
    assert!(bad.is_empty(), "共 {} 處：\n{}", bad.len(), bad.into_iter().take(60).collect::<Vec<_>>().join("\n"));
}

#[test]
fn language_and_theme_follow_the_system_until_chosen() {
    let ini = |s: &str| {
        let p = temp_dir("ui-follow").join("Config.ini");
        std::fs::write(&p, s).unwrap();
        View::load(&Ini::load(p).unwrap())
    };
    let system = win::system_dark();
    let v = ini("");
    assert_eq!((v.theme, v.lang, v.dark), (None, None, system));
    // 2.6 以前的設定檔：深色是預設值，淺色是自己選的
    assert_eq!(ini("[settings]\ndark_theme=true\n").theme, None);
    let v = ini("[settings]\ndark_theme=false\n");
    assert_eq!((v.theme, v.dark), (Some(false), false));
    let v = ini("[settings]\ntheme=dark\ndark_theme=false\nlanguage=ja\n");
    assert_eq!((v.theme, v.dark, v.lang), (Some(true), true, Some(Lang::Ja)));

    let mut r = Rig::new("ui-speak");
    let go = |r: &mut Rig, a| {
        r.app.tools.test.send(a).unwrap();
        r.step(vec![]);
    };
    r.app.status.text = tr!("正在连接…").into();
    go(&mut r, Act::Language(Some(Lang::En)));
    assert_eq!((lang::now(), r.app.status.text.as_str()), (Lang::En, "Connecting…"));
    go(&mut r, Act::Language(Some(Lang::Ja)));
    assert_eq!(r.app.status.text, "接続しています…");
    go(&mut r, Act::Theme(Some(!system)));
    assert_eq!((r.app.view.theme, r.app.view.dark), (Some(!system), !system));
    let saved = View::load(&r.app.ini.lock().unwrap());
    assert_eq!((saved.lang, saved.theme, saved.dark), (Some(Lang::Ja), Some(!system), !system));
    // 切換鈕：換回和系統一樣的那一邊，就恢復成跟隨系統
    go(&mut r, Act::View("dark_theme"));
    assert_eq!((r.app.view.theme, r.app.view.dark), (None, system));
    go(&mut r, Act::View("dark_theme"));
    assert_eq!((r.app.view.theme, r.app.view.dark), (Some(!system), !system));
    go(&mut r, Act::Theme(None));
    go(&mut r, Act::Language(None));
    assert_eq!((r.app.view.dark, lang::now()), (system, Lang::system()));
    let saved = View::load(&r.app.ini.lock().unwrap());
    assert_eq!((saved.lang, saved.theme), (None, None));
    // Windows 換了深淺色，沒有特別指定就跟著換
    r.app.view.dark = !system;
    r.app.follow_system(&r.ctx.clone());
    assert_eq!(r.app.view.dark, system);
}
