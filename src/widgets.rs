//! 取色面板、色相環與滑桿。全部用頂點著色的網格畫，任何尺寸都清晰。

use crate::color::{lr_to_l, l_to_lr, max_chroma, to_rgb_unchecked, Lch, Rgb, CHROMA_MAX};
use eframe::egui::{self, epaint::Mesh, pos2, vec2, Color32, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};
use std::f32::consts::TAU;

pub fn c32([r, g, b]: Rgb) -> Color32 {
    Color32::from_rgb(r, g, b)
}
fn paint(c: Lch) -> Color32 {
    c32(to_rgb_unchecked(c))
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
fn chroma_plane(rect: Rect, column: impl Fn(f64) -> (f64, f64)) -> Shape {
    const COLS: usize = 144;
    const ROWS: usize = 14;
    let mut m = Mesh::default();
    let stride = (ROWS + 2) as u32;
    for i in 0..=COLS {
        let t = i as f64 / COLS as f64;
        let (l, h) = column(t);
        let top = max_chroma(l, h).min(CHROMA_MAX);
        let x = rect.left() + rect.width() * t as f32;
        let y = |c: f64| rect.bottom() - rect.height() * (c / CHROMA_MAX) as f32;
        for j in 0..=ROWS {
            let c = top * j as f64 / ROWS as f64;
            m.colored_vertex(pos2(x, y(c)), paint(Lch { l, c, h }));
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
    Shape::mesh(m)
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
    ui.painter().with_clip_rect(rect).add(chroma_plane(rect, |t| (lr_to_l(t), cur.h)));
    let (r, v) = drag_plane(ui, rect, "lc");
    ring(ui, marker_at(rect, l_to_lr(cur.l), cur.c), 5.0);
    (r, v.map(|(t, c)| Lch { l: lr_to_l(t), c, h: cur.h }))
}

pub fn plane_hc(ui: &mut Ui, rect: Rect, cur: Lch, focused: bool) -> (Response, Option<Lch>) {
    ui.painter().rect_filled(rect, 4.0, track_fill(ui));
    frame(ui, rect, focused);
    ui.painter().with_clip_rect(rect).add(chroma_plane(rect, |t| (cur.l, t * 360.0)));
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
    let mut m = Mesh::default();
    const N: u32 = 144;
    for i in 0..=N {
        let a = i as f32 / N as f32;
        let h = a as f64 * 360.0;
        let c = if follow {
            Lch { l: cur.l, c: cur.c.min(max_chroma(cur.l, h)), h }
        } else {
            Lch { l: 0.75, c: 0.125, h }
        };
        let col = paint(c);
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
    let r = ui.interact(rect, ui.id().with("ring"), Sense::click_and_drag());
    ui.painter().add(Shape::mesh(m));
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

/// 滑桿：軌道顯示調整後會得到的顏色。`color` 回傳 `None` 的部分代表超出色域。
pub fn slider(ui: &mut Ui, rect: Rect, id: &str, value: f64, focused: bool, color: impl Fn(f64) -> Option<Lch>) -> (Response, Option<f64>) {
    let track = rect.shrink2(vec2(6.0, 3.0));
    ui.painter().rect_filled(rect, 4.0, track_fill(ui));
    const N: usize = 96;
    let mut m = Mesh::default();
    for i in 0..=N {
        let t = i as f64 / N as f64;
        let Some(c) = color(t) else { break };
        let x = track.left() + track.width() * t as f32;
        m.colored_vertex(pos2(x, track.top()), paint(c));
        m.colored_vertex(pos2(x, track.bottom()), paint(c));
        if i > 0 {
            let b = i as u32 * 2;
            m.add_triangle(b - 2, b, b - 1);
            m.add_triangle(b, b + 1, b - 1);
        }
    }
    ui.painter().add(Shape::mesh(m));
    frame(ui, rect, focused);
    let r = ui.interact(rect, ui.id().with(id), Sense::click_and_drag());
    let x = track.left() + track.width() * value.clamp(0.0, 1.0) as f32;
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(8.0, rect.height() + 2.0));
    ui.painter().rect_stroke(knob, 3.0, Stroke::new(1.0_f32, Color32::from_black_alpha(200)), StrokeKind::Outside);
    ui.painter().rect_stroke(knob, 3.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Inside);
    let v = pointer(&r).map(|p| ((p.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64);
    (r, v)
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

#[derive(Clone, Copy)]
pub enum Icon {
    Close,
    Minimize,
    Settings,
    Palette,
    Plus,
    Embed,
    PopOut,
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    icon_toggle(ui, icon, false, tip)
}

/// `on` 為真時保持按下的底色。
pub fn icon_toggle(ui: &mut Ui, icon: Icon, on: bool, tip: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let v = ui.style().interact(&r);
    if r.hovered() || on {
        ui.painter().rect_filled(rect, 4.0, v.bg_fill);
    }
    let (g, c, s) = (ui.painter(), rect.center(), Stroke::new(1.5_f32, v.fg_stroke.color));
    let line = |a: (f32, f32), b: (f32, f32)| { g.line_segment([c + vec2(a.0, a.1), c + vec2(b.0, b.1)], s); };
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
    }
    r.tip(tip)
}
