//! 取色面板、色相環與滑桿。全部用頂點著色的網格畫，任何尺寸都清晰。

use crate::color::{lr_to_l, l_to_lr, Hue, Lch, Rgb, CHROMA_MAX, DARK_LIMIT};
use eframe::egui::{self, epaint::Mesh, pos2, vec2, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};
use std::{f32::consts::TAU, sync::Arc};

pub fn c32([r, g, b]: Rgb) -> Color32 {
    Color32::from_rgb(r, g, b)
}
/// 漸層網格留著重複使用。滑鼠移過、塗抹顏料時每一格都要重畫，但顏色沒變就不必重算。
/// `key` 是決定網格樣子的所有數值。
fn keep(ui: &Ui, id: &str, rect: Rect, key: [f64; 3], make: impl FnOnce(&mut Mesh)) -> Shape {
    type Kept = (Rect, [f64; 3], Arc<Mesh>);
    let id = ui.id().with(("mesh", id));
    let old = ui.data(|d| d.get_temp::<Kept>(id)).filter(|k| (k.0, k.1) == (rect, key));
    let mesh = old.map(|k| k.2).unwrap_or_else(|| {
        let mut m = Mesh::default();
        make(&mut m);
        let m = Arc::new(m);
        ui.data_mut(|d| d.insert_temp::<Kept>(id, (rect, key, m.clone())));
        m
    });
    Shape::Mesh(mesh)
}
/// 蓋在某個顏色上仍看得清楚的黑或白。
pub fn ink(rgb: Rgb) -> Color32 {
    if crate::color::from_rgb(rgb).l > 0.62 { Color32::BLACK } else { Color32::WHITE }
}

pub fn track_fill(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_gray(58) } else { Color32::from_gray(200) }
}

fn frame(ui: &Ui, rect: Rect, focused: bool) {
    let s = if focused { Stroke::new(1.5_f32, ui.visuals().strong_text_color()) } else { ui.visuals().widgets.noninteractive.bg_stroke };
    ui.painter().rect_stroke(rect, 4.0, s, StrokeKind::Outside);
}

fn ring(ui: &Ui, p: Pos2, r: f32) {
    let g = ui.painter();
    g.circle_stroke(p, r + 1.5, Stroke::new(1.5_f32, Color32::from_black_alpha(200)));
    g.circle_stroke(p, r, Stroke::new(2.0_f32, Color32::WHITE));
}

/// 橫軸由 `column` 決定（L 或 H），縱軸是彩度。只畫 sRGB 顯示得出來的範圍，上緣做一像素淡出。
fn chroma_plane(m: &mut Mesh, rect: Rect, column: impl Fn(f64) -> (f64, Hue)) {
    const COLS: usize = 144;
    const ROWS: usize = 14;
    let stride = (ROWS + 2) as u32;
    m.reserve_vertices((COLS + 1) * (ROWS + 2));
    m.reserve_triangles(COLS * (ROWS + 1) * 2);
    for i in 0..=COLS {
        let t = i as f64 / COLS as f64;
        let (l, hue) = column(t);
        let top = hue.max_chroma(l).min(CHROMA_MAX).min(l * DARK_LIMIT);
        let x = rect.left() + rect.width() * t as f32;
        let y = |c: f64| rect.bottom() - rect.height() * (c / CHROMA_MAX) as f32;
        for j in 0..=ROWS {
            let c = top * j as f64 / ROWS as f64;
            m.colored_vertex(pos2(x, y(c)), c32(hue.rgb(l, c)));
        }
        m.colored_vertex(pos2(x, y(top) - 1.0), Color32::TRANSPARENT);
        if i > 0 {
            let (a, b) = ((i as u32 - 1) * stride, i as u32 * stride);
            for j in 0..stride - 1 {
                m.add_triangle(a + j, b + j, a + j + 1);
                m.add_triangle(b + j, b + j + 1, a + j + 1);
            }
        }
    }
}

/// 正在操作的位置。輕點時按下與放開可能在同一畫格，所以也要看 `clicked`。
fn pointer(r: &Response) -> Option<Pos2> {
    (r.is_pointer_button_down_on() || r.clicked()).then(|| r.interact_pointer_pos()).flatten()
}

/// 面板上的操作結果：新的 (橫軸 0..1, 彩度)。
fn drag_plane(ui: &mut Ui, rect: Rect, id: &str) -> (Response, Option<(f64, f64)>) {
    let r = ui.interact(rect, ui.id().with(id), Sense::click_and_drag());
    let v = pointer(&r).map(|p| {
        (
            ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64,
            ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0) as f64 * CHROMA_MAX,
        )
    });
    (r, v)
}

fn marker_at(rect: Rect, t: f64, c: f64) -> Pos2 {
    pos2(rect.left() + rect.width() * t as f32, rect.bottom() - rect.height() * (c / CHROMA_MAX).min(1.0) as f32)
}

pub fn plane_lc(ui: &mut Ui, rect: Rect, cur: Lch, focused: bool) -> (Response, Option<Lch>) {
    ui.painter().rect_filled(rect, 4.0, track_fill(ui));
    frame(ui, rect, focused);
    let hue = Hue::new(cur.h);
    let plane = keep(ui, "lc", rect, [cur.h, 0.0, 0.0], |m| chroma_plane(m, rect, |t| (lr_to_l(t), hue)));
    ui.painter().with_clip_rect(rect).add(plane);
    let (r, v) = drag_plane(ui, rect, "lc");
    ring(ui, marker_at(rect, l_to_lr(cur.l), cur.c), 5.0);
    (r, v.map(|(t, c)| Lch { l: lr_to_l(t), c, h: cur.h }))
}

pub fn plane_hc(ui: &mut Ui, rect: Rect, cur: Lch, focused: bool) -> (Response, Option<Lch>) {
    ui.painter().rect_filled(rect, 4.0, track_fill(ui));
    frame(ui, rect, focused);
    let plane = keep(ui, "hc", rect, [cur.l, 0.0, 0.0], |m| chroma_plane(m, rect, |t| (cur.l, Hue::new(t * 360.0))));
    ui.painter().with_clip_rect(rect).add(plane);
    let (r, v) = drag_plane(ui, rect, "hc");
    ring(ui, marker_at(rect, cur.h / 360.0, cur.c), 5.0);
    // 360° 與 0° 是同一個色相，停在最右邊時不要跳回左邊
    (r, v.map(|(t, c)| Lch { l: cur.l, c, h: (t * 360.0).min(359.99) }))
}

/// 色相環，中間嵌入同色相的亮度／彩度面板。`focus` 是（內部面板, 環）。
pub fn wheel(ui: &mut Ui, rect: Rect, cur: Lch, follow: bool, focus: (bool, bool)) -> (Response, Option<Lch>) {
    let center = rect.center();
    let outer = rect.width().min(rect.height()) / 2.0 - 1.0;
    let inner = outer * 0.80;
    let at = |a: f32, r: f32| center + vec2(a.cos(), -a.sin()) * r;
    let shown = if follow { [cur.l, cur.c, 1.0] } else { [0.75, 0.125, 0.0] };
    let mesh = keep(ui, "ring", rect, shown, |m| {
        const N: u32 = 144;
        for i in 0..=N {
            let a = i as f32 / N as f32;
            let hue = Hue::new(a as f64 * 360.0);
            let col = c32(hue.rgb(shown[0], shown[1].min(hue.max_chroma(shown[0]))));
            for (r, col) in [(inner - 1.0, Color32::TRANSPARENT), (inner, col), (outer, col), (outer + 1.0, Color32::TRANSPARENT)] {
                m.colored_vertex(at(a * TAU, r), col);
            }
            if i > 0 {
                for j in 0..3 {
                    let (p, q) = ((i - 1) * 4 + j, i * 4 + j);
                    m.add_triangle(p, q, p + 1);
                    m.add_triangle(q, q + 1, p + 1);
                }
            }
        }
    });
    let r = ui.interact(rect, ui.id().with("ring"), Sense::click_and_drag());
    ui.painter().add(mesh);
    if focus.1 {
        ui.painter().circle_stroke(center, outer + 2.0, Stroke::new(1.5_f32, ui.visuals().strong_text_color()));
    }
    ring(ui, at(cur.h.to_radians() as f32, (inner + outer) / 2.0), (outer - inner) / 2.0 - 1.0);
    // 從環上按下才轉色相；拖到環外也繼續跟著走
    let on_ring = |p: &Pos2| (inner - 3.0..=outer + 4.0).contains(&ui.input(|i| i.pointer.press_origin()).unwrap_or(*p).distance(center));
    let hue = pointer(&r).filter(on_ring)
        .map(|p| Lch { h: ((center.y - p.y).atan2(p.x - center.x) as f64).to_degrees().rem_euclid(360.0), ..cur });

    let side = inner * 0.94;
    let (rin, vin) = plane_lc(ui, Rect::from_center_size(center, vec2(side * 1.44, side * 1.2)), cur, focus.0);
    (r.union(rin), vin.or(hue))
}

/// 滑桿：軌道顯示調整後會得到的顏色。`color` 回傳 `None` 的部分代表超出色域；`key` 是它用到的數值。
pub fn slider(ui: &mut Ui, rect: Rect, id: &str, value: f64, focused: bool, key: [f64; 3], color: impl Fn(f64) -> Option<Rgb>) -> (Response, Option<f64>) {
    let track = rect.shrink2(vec2(6.0, 3.0));
    ui.painter().rect_filled(rect, 4.0, track_fill(ui));
    let mesh = keep(ui, id, rect, key, |m| {
        const N: usize = 96;
        for i in 0..=N {
            let t = i as f64 / N as f64;
            let Some(c) = color(t).map(c32) else { break };
            let x = track.left() + track.width() * t as f32;
            m.colored_vertex(pos2(x, track.top()), c);
            m.colored_vertex(pos2(x, track.bottom()), c);
            if i > 0 {
                let b = i as u32 * 2;
                m.add_triangle(b - 2, b, b - 1);
                m.add_triangle(b, b + 1, b - 1);
            }
        }
    });
    ui.painter().add(mesh);
    frame(ui, rect, focused);
    let r = ui.interact(rect, ui.id().with(id), Sense::click_and_drag());
    let x = track.left() + track.width() * value.clamp(0.0, 1.0) as f32;
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(8.0, rect.height() + 2.0));
    ui.painter().rect_stroke(knob, 3.0, Stroke::new(1.0_f32, Color32::from_black_alpha(200)), StrokeKind::Outside);
    ui.painter().rect_stroke(knob, 3.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Inside);
    let v = pointer(&r).map(|p| ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64);
    (r, v)
}

/// 一行按鈕文字的寬度。
pub fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x
}

pub fn button_width(ui: &Ui, text: &str) -> f32 {
    text_width(ui, text) + 2.0 * ui.spacing().button_padding.x
}

/// 中日文的標點不能放在行首（，。」）或行尾（「（），egui 只顧到其中幾個；這裡先算好每一行，把不合規則的地方提早換行。
pub const FIRST: &str = "，。、；：！？”’）》】」』";
pub const LAST: &str = "“‘（《【「『";
fn lines(ui: &Ui, text: &str, width: f32) -> String {
    let wide = |c: char| c >= '\u{2E80}';
    if !text.chars().any(wide) {
        return text.to_owned();
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut s: Vec<char> = text.chars().collect();
    'again: for _ in 0..24 {
        let g = ui.painter().layout(s.iter().collect(), font.clone(), Color32::PLACEHOLDER, width);
        let mut at = 0;
        for w in g.rows.windows(2) {
            let start = at;
            at += w[0].char_count_including_newline();
            if w[0].ends_with_newline || at <= start || at >= s.len() {
                continue;
            }
            if s[at] == ' ' {
                s[at] = '\n';
                continue 'again;
            }
            // 往回找最近一個可以換行的位置
            let fine = |i: usize| !FIRST.contains(s[i]) && !LAST.contains(s[i - 1]) && (wide(s[i]) || wide(s[i - 1]) || s[i - 1] == ' ');
            if (FIRST.contains(s[at]) || LAST.contains(s[at - 1])) && !fine(at) {
                if let Some(i) = (start + 1..at).rev().find(|i| fine(*i)) {
                    s.insert(i, '\n');
                    continue 'again;
                }
            }
        }
        break;
    }
    s.into_iter().collect()
}

/// 一段會自動換行的說明文字。
pub fn prose(ui: &mut Ui, text: &str, style: impl FnOnce(egui::RichText) -> egui::RichText) -> Response {
    let text = lines(ui, text, ui.available_width());
    ui.add(egui::Label::new(style(egui::RichText::new(text))).wrap())
}

/// 滑鼠停留時的提示。egui 內建的提示框會擋住底下的點擊，小視窗裡很容易蓋到按鈕，所以這裡只畫圖、不參與互動。
pub trait Tip {
    fn tip(self, text: impl Into<String>) -> Self;
}

impl Tip for Response {
    fn tip(self, text: impl Into<String>) -> Self {
        const DELAY: f32 = 0.5;
        if !self.hovered() {
            return self;
        }
        let ctx = &self.ctx;
        let (still, clicked, down) = ctx.input(|i| (i.pointer.time_since_last_movement(), i.pointer.time_since_last_click(), i.pointer.any_down()));
        if still < DELAY {
            ctx.request_repaint_after_secs(DELAY - still + 0.02);
        } else if !down && clicked >= still { // 剛點過就不再顯示；兩者都還沒發生時同為無限大
            let screen = ctx.screen_rect().shrink(4.0);
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, self.id.with("tip")));
            let v = &ctx.style().visuals;
            let pad = vec2(7.0, 4.0);
            let g = p.layout(text.into(), egui::FontId::proportional(13.0), v.strong_text_color(), (screen.width() - 2.0 * pad.x).min(260.0));
            let size = g.size() + 2.0 * pad;
            let below = self.rect.bottom() + 5.0;
            let y = if below + size.y <= screen.bottom() { below } else { (self.rect.top() - 5.0 - size.y).max(screen.top()) };
            let x = (self.rect.center().x - size.x / 2.0).min(screen.right() - size.x).max(screen.left());
            let r = Rect::from_min_size(pos2(x, y), size);
            p.rect(r, 4.0, v.window_fill, v.window_stroke, StrokeKind::Inside);
            p.galley(r.min + pad, g, v.strong_text_color());
        }
        self
    }
}

/// 色塊按鈕。
pub fn swatch(ui: &mut Ui, size: egui::Vec2, rgb: Rgb, current: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 3.0, c32(rgb));
        let s = if r.hovered() || current {
            Stroke::new(1.5_f32, ui.visuals().strong_text_color())
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        };
        ui.painter().rect_stroke(rect, 3.0, s, StrokeKind::Inside);
    }
    r
}

/// 從半徑 `r0` 往外繞到 `r1` 的螺旋，單位是圈。
fn spin(r0: f32, r1: f32, from: f32, turns: f32) -> Vec<(f32, f32)> {
    (0..=36).map(|i| {
        let t = i as f32 / 36.0;
        let (a, r) = ((from + turns * t) * TAU, r0 + (r1 - r0) * t);
        (r * a.cos(), r * a.sin())
    }).collect()
}

/// 工具列用的小滑桿，`draw` 在軌道範圍內畫出它代表的意思。回傳新的 0..1。
pub fn gauge(ui: &mut Ui, id: &str, width: f32, value: f32, tip: &str, draw: impl FnOnce(&egui::Painter, Rect)) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    let r = ui.interact(rect, ui.id().with(id), Sense::click_and_drag());
    let track = rect.shrink2(vec2(5.0, 6.0));
    draw(ui.painter(), track);
    let x = track.left() + track.width() * value.clamp(0.0, 1.0);
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(6.0, 18.0));
    ui.painter().rect_stroke(knob, 3.0, Stroke::new(1.0_f32, Color32::from_black_alpha(200)), StrokeKind::Outside);
    ui.painter().rect_filled(knob, 3.0, Color32::WHITE);
    let v = pointer(&r).map(|p| ((p.x - track.left()) / track.width()).clamp(0.0, 1.0));
    r.tip(tip);
    v
}

/// 橫向漸層。
pub fn gradient(g: &egui::Painter, rect: Rect, colors: &[Color32]) {
    let mut m = Mesh::default();
    for (i, c) in colors.iter().enumerate() {
        let x = rect.left() + rect.width() * i as f32 / (colors.len() - 1).max(1) as f32;
        m.colored_vertex(pos2(x, rect.top()), *c);
        m.colored_vertex(pos2(x, rect.bottom()), *c);
        if i > 0 {
            let b = i as u32 * 2;
            m.add_triangle(b - 2, b, b - 1);
            m.add_triangle(b, b + 1, b - 1);
        }
    }
    g.add(Shape::mesh(m));
}

#[derive(Clone, Copy)]
pub enum Icon {
    Close,
    Minimize,
    Settings,
    Palette,
    Plus,
    Embed,
    PopOut,
    Brush,
    Stir,
    Drop,
    Pick,
    Undo,
    Dry,
    Clear,
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    icon_toggle(ui, icon, false, tip)
}

/// `on` 為真時保持按下的底色。
pub fn icon_toggle(ui: &mut Ui, icon: Icon, on: bool, tip: &str) -> Response {
    draw_icon(ui, icon, on, true, tip)
}

/// 不能用的時候變淡，也不會有反應。
pub fn icon_action(ui: &mut Ui, icon: Icon, enabled: bool, tip: &str) -> bool {
    draw_icon(ui, icon, false, enabled, tip).clicked() && enabled
}

fn draw_icon(ui: &mut Ui, icon: Icon, on: bool, enabled: bool, tip: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let v = ui.style().interact(&r);
    if r.hovered() && enabled || on {
        ui.painter().rect_filled(rect, 4.0, v.bg_fill);
    }
    let color = if enabled { v.fg_stroke.color } else { ui.visuals().widgets.inactive.fg_stroke.color.gamma_multiply(0.35) };
    let (g, c, s) = (ui.painter(), rect.center(), Stroke::new(1.5_f32, color));
    let line = |a: (f32, f32), b: (f32, f32)| { g.line_segment([c + vec2(a.0, a.1), c + vec2(b.0, b.1)], s); };
    let place = |p: &[(f32, f32)]| p.iter().map(|p| c + vec2(p.0, p.1)).collect::<Vec<_>>();
    let curve = |p: &[(f32, f32)], w: f32| { g.add(Shape::line(place(p), Stroke::new(w, s.color))); };
    let shape = |p: &[(f32, f32)]| { g.add(Shape::convex_polygon(place(p), s.color, Stroke::NONE)); };
    match icon {
        Icon::Close => { line((-4.5, -4.5), (4.5, 4.5)); line((-4.5, 4.5), (4.5, -4.5)) }
        Icon::Minimize => line((-5.0, 3.5), (5.0, 3.5)),
        Icon::Plus => { line((-5.0, 0.0), (5.0, 0.0)); line((0.0, -5.0), (0.0, 5.0)) }
        Icon::Settings => for (y, x) in [(-4.5, 2.5), (0.0, -2.5), (4.5, 1.0)] {
            line((-6.0, y), (6.0, y));
            g.circle_filled(c + vec2(x, y), 2.4, s.color);
        },
        // 大框裡靠右的小面板；取消則是從框裡往外的箭頭
        Icon::Embed => {
            g.rect_stroke(Rect::from_center_size(c, vec2(13.0, 11.0)), 1.5, s, StrokeKind::Middle);
            g.rect_filled(Rect::from_min_max(c + vec2(1.0, -3.5), c + vec2(4.8, 3.5)), 0.5, s.color);
        }
        Icon::PopOut => {
            for (a, b) in [((-1.0, -4.5), (-5.0, -4.5)), ((-5.0, -4.5), (-5.0, 5.0)), ((-5.0, 5.0), (4.5, 5.0)), ((4.5, 5.0), (4.5, 1.0)),
                ((-0.5, 0.5), (5.0, -5.0)), ((1.5, -5.0), (5.0, -5.0)), ((5.0, -5.0), (5.0, -1.5))] {
                line(a, b);
            }
        }
        Icon::Palette => for (x, y) in [(-3.2, -3.2), (3.2, -3.2), (-3.2, 3.2), (3.2, 3.2)] {
            g.rect_stroke(Rect::from_center_size(c + vec2(x, y), vec2(5.0, 5.0)), 1.0, s, StrokeKind::Middle);
        },
        Icon::Brush => {
            curve(&[(6.0, -6.0), (0.8, -0.8)], 2.0);
            shape(&[(1.6, 1.0), (-1.0, -1.6), (-3.6, 0.2), (-4.4, 2.6), (-6.2, 5.6), (-2.2, 5.4), (0.6, 3.8)]);
        }
        // 往外繞的漩渦：攪拌
        Icon::Stir => curve(&spin(0.8, 6.0, 0.4, 1.85), 1.6),
        Icon::Drop => {
            // 下半是圓，上半收成尖端
            let mut p = vec![(0.0, -6.8)];
            p.extend((0..=16).map(|i| {
                let a = (-30.0 + i as f32 * 15.0).to_radians();
                (4.3 * a.cos(), 2.0 + 4.3 * a.sin())
            }));
            p.push((0.0, -6.8));
            curve(&p, 1.5);
        }
        Icon::Pick => {
            curve(&[(-5.6, 5.6), (-4.6, 2.8), (0.4, -2.2), (2.2, -0.4), (-2.8, 4.6), (-5.6, 5.6)], 1.4);
            line((-1.2, -4.0), (4.0, 1.2));
            curve(&[(1.8, -1.8), (4.0, -4.0)], 4.4);
        }
        Icon::Undo => {
            let mut p = vec![(-5.0, -2.0), (2.0, -2.0)];
            p.extend((0..=8).map(|i| {
                let a = (90.0 - i as f32 * 22.5).to_radians();
                (2.0 + 3.4 * a.cos(), 1.4 - 3.4 * a.sin())
            }));
            p.push((-2.0, 4.8));
            curve(&p, 1.5);
            curve(&[(-2.0, -5.2), (-5.2, -2.0), (-2.0, 1.2)], 1.5);
        }
        // 三道風
        Icon::Dry => for (y, x, up) in [(-1.8, 1.4, -1.0), (1.2, 4.0, -1.0), (4.0, 0.0, 1.0)] {
            let mut p = vec![(-6.0, y), (x, y)];
            p.extend((1..=9).map(|i| {
                let a = (i as f32 * 26.0).to_radians();
                (x + 1.9 * a.sin(), y + up * 1.9 * (1.0 - a.cos()))
            }));
            curve(&p, 1.4);
        },
        Icon::Clear => {
            line((-5.5, -3.6), (5.5, -3.6));
            curve(&[(-2.0, -3.6), (-1.6, -5.8), (1.6, -5.8), (2.0, -3.6)], 1.4);
            curve(&[(-4.2, -3.6), (-3.4, 6.0), (3.4, 6.0), (4.2, -3.6)], 1.5);
            line((-1.4, -0.8), (-1.1, 3.4));
            line((1.4, -0.8), (1.1, 3.4));
        }
    }
    r.tip(tip)
}
