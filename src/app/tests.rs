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
        app.status = (true, "已连接".into());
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
        r.app.tab = [Tab::Palette, Tab::Harmony, Tab::Ramp][bits as usize % 3];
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
    r.click(pos2(80.0, 520.0 - 8.0 - h + 12.0));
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
