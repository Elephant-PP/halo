//! 混色面板：油彩調色盤與水彩紙。

use super::*;
use crate::paint::{oil::Oil, water::Water, Paint, PAINTS, PIGMENTS};
use egui::{epaint::RectShape, pos2, Event as Ev, PointerButton, Pos2, TextureOptions};

/// 油彩一格對應螢幕上一個像素，水彩一格對應一個邏輯像素；面板更大時放大顯示，不再增加格子。
const MOST: [[usize; 2]; 2] = [[800, 500], [640, 400]];
/// 比這更矮就塗不了
const LEAST: f32 = 34.0;
const SIZES: (f32, f32) = (3.0, 26.0);
/// 水彩每秒推進的步數
const PACE: f32 = 60.0;
/// 水慢慢散開，隔這麼久推進一次就夠順；筆動過的地方則每一格都跟上
const FLOW: Duration = Duration::from_millis(33);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Tool {
    Brush,
    /// 油彩是調色刀，水彩是清水
    Stir,
    Pick,
}

struct Board {
    tool: Tool,
    /// 0 是目前顏色，之後依序是顏料表
    paint: usize,
    /// 0..1
    size: f32,
    texture: Option<egui::TextureHandle>,
}

#[derive(PartialEq, Clone, Copy)]
enum Hold {
    Stroke,
    /// 正在吸色，記住開始之前的顏色
    Pick(Rgb),
}

pub(super) struct Mixer {
    pub oil: Oil,
    pub water: Water,
    boards: [Board; 2],
    /// 水量 0..1
    wet: f32,
    /// 目前顏色換算成的顏料
    own: Option<(Rgb, Paint)>,
    hold: Option<(PointerButton, Hold)>,
    /// 水彩上次推進的時間、還沒推進的步數，與上次下筆的時間
    clock: Option<Instant>,
    due: f32,
    touched: Option<Instant>,
    dark: bool,
}

impl Default for Mixer {
    fn default() -> Self {
        let board = |size| Board { tool: Tool::Brush, paint: 0, size, texture: None };
        Self {
            oil: Default::default(), water: Default::default(), boards: [board(0.32), board(0.42)],
            wet: 0.5, own: None, hold: None, clock: None, due: 0.0, touched: None, dark: true,
        }
    }
}

impl Mixer {
    /// 畫出整個面板；回傳吸到的顏色，以及開始吸色之前的顏色。
    pub fn show(&mut self, ui: &mut Ui, water: bool, now: Rgb, dark: bool) -> Option<(Rgb, Rgb)> {
        if self.own.is_none_or(|(c, _)| c != now) {
            self.own = Some((now, Paint::digital(now)));
        }
        if self.dark != dark {
            self.dark = dark;
            self.boards[0].texture = None;
        }
        ui.spacing_mut().item_spacing.y = 4.0;
        self.paints(ui, water, now);
        self.tools(ui, water);
        let (rect, _) = ui.allocate_exact_size(ui.available_size().max(vec2(1.0, 1.0)), Sense::hover());
        if rect.height() < LEAST {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, tr!("把面板拉高一点就能涂抹"), egui::FontId::proportional(12.0), ui.visuals().weak_text_color());
            return None;
        }
        self.surface(ui, water, rect, now)
    }

    fn paint(&self, i: usize) -> Paint {
        if i == 0 { self.own.expect("show 一開始就算好了").1 } else { PAINTS[i - 1] }
    }

    /// 顏料色票：上半是厚塗，下半是加白或加水之後的樣子。
    fn paints(&mut self, ui: &mut Ui, water: bool, now: Rgb) {
        const GAP: f32 = 3.0;
        // 水彩用紙的白，不放鈦白
        let list: Vec<usize> = (0..=PIGMENTS.len()).filter(|i| !(water && *i == 1)).collect();
        let width = ui.available_width();
        let per = if width / list.len() as f32 >= 17.0 { list.len() } else { list.len().div_ceil(2) };
        let w = ((width - GAP * (per + 1) as f32) / per as f32).min(34.0);
        for row in list.chunks(per) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for i in row.iter().copied() {
                    let (rect, r) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
                    let name = if i == 0 { tr!("当前颜色 {0}", hex(now)) } else { lang::t(PIGMENTS[i - 1].name).to_owned() };
                    let paint = self.paint(i);
                    let board = &mut self.boards[water as usize];
                    if r.clicked() {
                        board.paint = i;
                        board.tool = Tool::Brush;
                    }
                    let on = board.paint == i && board.tool == Tool::Brush;
                    let g = ui.painter();
                    let top = if i == 0 { now } else if water { paint.tint(0.12, true) } else { paint.masstone() };
                    g.rect_filled(rect, 3.0, w::c32(top));
                    if i > 0 {
                        let low = rect.with_min_y(rect.bottom() - 7.0);
                        let tint = paint.tint(if water { 0.62 } else { 0.7 }, water);
                        g.rect_filled(low, egui::CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, w::c32(tint));
                    }
                    let v = ui.visuals();
                    let s = if on || r.hovered() { egui::Stroke::new(2.0_f32, v.strong_text_color()) } else { v.widgets.noninteractive.bg_stroke };
                    g.rect_stroke(rect, 3.0, s, egui::StrokeKind::Inside);
                    if on {
                        g.rect_stroke(rect.shrink(2.0), 2.0, egui::Stroke::new(1.0_f32, v.panel_fill), egui::StrokeKind::Inside);
                    }
                    r.tip(name);
                    if i == 0 {
                        ui.add_space(GAP);
                    }
                }
            });
        }
    }

    fn tools(&mut self, ui: &mut Ui, water: bool) {
        let own = self.paint(self.boards[water as usize].paint);
        let busy = self.hold.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            let board = &mut self.boards[water as usize];
            let (stir, tip) = if water { (Icon::Drop, tr!("清水笔：把颜色洗淡、晕开")) } else { (Icon::Stir, tr!("调色刀：把颜料搅匀")) };
            for (tool, icon, tip) in [(Tool::Brush, Icon::Brush, tr!("画笔：放上选中的颜料")), (Tool::Stir, stir, tip), (Tool::Pick, Icon::Pick, tr!("吸取颜色，也可以直接点右键"))] {
                if w::icon_toggle(ui, icon, board.tool == tool, tip).clicked() {
                    board.tool = tool;
                }
            }
            // 稍微窄一點的視窗：滑桿縮短，工具仍然排成一行
            let (icons, sliders) = if water { (6.0, 2.0) } else { (5.0, 1.0) };
            let left = (ui.max_rect().width() - icons * 26.0 - (sliders + 1.0) * 6.0) / sliders - 2.0;
            let slider = if left < 40.0 { 58.0 } else { left.min(58.0) };
            ui.add_space(4.0);
            let ink = ui.visuals().widgets.inactive.fg_stroke.color.gamma_multiply(0.6);
            let new = w::gauge(ui, "size", slider, board.size, tr!("笔刷大小，也可以在下面滚动滚轮"), |g, r| {
                g.add(egui::Shape::convex_polygon(vec![r.left_center(), r.right_top(), r.right_bottom()], ink, egui::Stroke::NONE));
            });
            board.size = new.unwrap_or(board.size);
            if water {
                ui.add_space(4.0);
                let new = w::gauge(ui, "wet", slider, self.wet, tr!("水量：越多越淡，晕得越开"), |g, r| {
                    let colors: Vec<_> = (0..=10).map(|i| w::c32(own.tint(i as f32 / 10.0, true))).collect();
                    w::gradient(g, r, &colors);
                });
                self.wet = new.unwrap_or(self.wet);
            }
            ui.add_space(4.0);
            let any = if water { self.water.can_undo() } else { self.oil.can_undo() };
            if w::icon_action(ui, Icon::Undo, any && !busy, tr!("撤销上一笔")) {
                self.undo(water);
            }
            if water && w::icon_action(ui, Icon::Dry, self.water.is_wet() && !busy, tr!("立即吹干")) {
                self.water.dry();
            }
            let empty = if water { self.water.is_empty() } else { self.oil.is_empty() };
            if w::icon_action(ui, Icon::Clear, !empty && !busy, tr!("清空，可以撤销")) {
                if water { self.water.clear() } else { self.oil.clear() }
            }
        });
    }

    pub fn undo(&mut self, water: bool) {
        if self.hold.is_none() {
            if water { self.water.undo() } else { self.oil.undo() };
        }
    }

    fn surface(&mut self, ui: &mut Ui, water: bool, rect: Rect, now: Rgb) -> Option<(Rgb, Rgb)> {
        // 對齊螢幕像素，紋理才不會糊
        let dpi = ui.ctx().pixels_per_point();
        let snap = |p: Pos2| pos2((p.x * dpi).round() / dpi, (p.y * dpi).round() / dpi);
        let rect = Rect::from_min_max(snap(rect.min), snap(rect.max));
        let most = MOST[water as usize];
        let least = if water { 1.0 } else { 1.0 / dpi };
        let scale = (rect.width() / most[0] as f32).max(rect.height() / most[1] as f32).max(least);
        // 一次多留一點，拉大視窗時不用每一格都重來
        let cells = |v: f32, most: usize| ((v / scale).ceil() as usize).next_multiple_of(32).min(most);
        let (w, h) = (cells(rect.width(), most[0]), cells(rect.height(), most[1]));
        if water {
            self.water.grow(w, h);
            self.water.zoom((dpi * scale).clamp(1.0, 2.0));
        } else {
            self.oil.grow(w, h);
        }
        let r = ui.interact(rect, ui.id().with(("surface", water)), Sense::click_and_drag());
        let hit = self.input(ui, water, rect, scale, now);
        self.advance(ui, water);
        self.render(ui, water);

        let (w, h) = if water { self.water.size() } else { self.oil.size() };
        let seen = Rect::from_min_max(Pos2::ZERO, pos2(rect.width() / scale / w as f32, rect.height() / scale / h as f32));
        let board = &self.boards[water as usize];
        let g = ui.painter().with_clip_rect(rect.expand(1.0));
        if let Some(t) = &board.texture {
            g.add(RectShape::filled(rect, 4.0, Color32::WHITE).with_texture(t.id(), seen));
        }
        g.rect_stroke(rect, 4.0, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
        let empty = if water { self.water.is_empty() } else { self.oil.is_empty() };
        if empty && self.hold.is_none() {
            let text = if water { tr!("选一支颜料，在纸上晕染\n右键吸取颜色") } else { tr!("选几支颜料，在这里涂抹混合\n右键吸取颜色") };
            let color = Color32::from_gray(if water || !self.dark { 100 } else { 205 });
            let mut job = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(12.5), color, rect.width() - 12.0);
            job.halign = egui::Align::Center;
            let text = ui.fonts(|f| f.layout_job(job));
            g.galley(rect.center() - vec2(0.0, text.size().y / 2.0), text, color);
        }
        if let Some(p) = r.hover_pos().filter(|p| rect.contains(*p)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            if board.tool != Tool::Pick {
                let radius = SIZES.0 + (SIZES.1 - SIZES.0) * board.size;
                g.circle_stroke(p, radius + 1.0, egui::Stroke::new(1.0_f32, Color32::from_white_alpha(150)));
                g.circle_stroke(p, radius, egui::Stroke::new(1.0_f32, Color32::from_black_alpha(170)));
            }
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 {
                let board = &mut self.boards[water as usize];
                board.size = (board.size + wheel / 400.0).clamp(0.0, 1.0);
            }
        }
        hit
    }

    /// 依序處理這一格收到的每個事件：筆畫得快也不會斷，輕點也不會漏。
    fn input(&mut self, ui: &Ui, water: bool, rect: Rect, scale: f32, now: Rgb) -> Option<(Rgb, Rgb)> {
        let mut hit = None;
        let at = |p: Pos2| ((p.x - rect.left()) / scale, (p.y - rect.top()) / scale);
        let on_top = |p: Pos2| rect.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|l| l == ui.layer_id());
        for e in ui.input(|i| i.events.clone()) {
            match e {
                // 數位筆的壓力，緊接在後面的就是同一點的滑鼠事件；滑鼠沒有壓力，視為壓到底。
                // 提筆時壓力回報為 0，沿用最後的壓力，點一下才不會縮成一小點
                Ev::Touch { force, phase: egui::TouchPhase::Start | egui::TouchPhase::Move, .. } => {
                    let light = 1.0 - force.map_or(1.0, |f| f.clamp(0.0, 1.0)).powf(0.6);
                    (self.oil.light, self.water.light) = (light, light);
                }
                Ev::PointerButton { pos, button, pressed: true, modifiers } if self.hold.is_none() && on_top(pos) => {
                    let board = &self.boards[water as usize];
                    if button == PointerButton::Secondary || modifiers.alt || board.tool == Tool::Pick {
                        self.hold = Some((button, Hold::Pick(now)));
                        hit = self.pick(water, at(pos)).map(|c| (c, now)).or(hit);
                    } else if button == PointerButton::Primary {
                        let paint = (board.tool == Tool::Brush).then(|| self.paint(board.paint));
                        let radius = (SIZES.0 + (SIZES.1 - SIZES.0) * board.size) / scale;
                        self.hold = Some((button, Hold::Stroke));
                        if water {
                            self.water.press(at(pos), radius, paint.as_ref(), self.wet);
                        } else {
                            self.oil.press(at(pos), radius, paint.as_ref());
                        }
                    }
                }
                Ev::PointerMoved(pos) => match self.hold {
                    Some((_, Hold::Stroke)) => if water { self.water.drag(at(pos)) } else { self.oil.drag(at(pos)) },
                    Some((_, Hold::Pick(before))) => hit = self.pick(water, at(pos)).map(|c| (c, before)).or(hit),
                    None => {}
                },
                Ev::PointerButton { button, pressed: false, .. } if self.hold.is_some_and(|h| h.0 == button) => self.let_go(),
                _ => {}
            }
        }
        // 放開的事件可能被別的視窗收走
        if self.hold.is_some_and(|(b, _)| !ui.input(|i| i.pointer.button_down(b))) {
            self.let_go();
        }
        hit
    }

    #[cfg(test)]
    pub fn oil_paint(&self) -> usize {
        self.boards[0].paint
    }

    fn let_go(&mut self) {
        if let Some((_, Hold::Stroke)) = self.hold.take() {
            self.water.release();
            self.oil.release();
        }
        (self.oil.light, self.water.light) = (0.0, 0.0);
    }

    fn pick(&self, water: bool, at: (f32, f32)) -> Option<Rgb> {
        if water { self.water.pick(at) } else { self.oil.pick(at) }
    }

    /// 水彩隨時間流動、變乾；乾了就不再重畫。
    fn advance(&mut self, ui: &Ui, water: bool) {
        if !(water && self.water.is_wet()) {
            self.clock = None;
            return;
        }
        let now = Instant::now();
        let dt = self.clock.replace(now).map_or(0.0, |t| (now - t).as_secs_f32()).min(0.25);
        self.due += dt * PACE;
        // 湊滿兩步左右再一起推進，比一步一步來省一半
        if self.due >= 1.5 {
            let n = self.due.round();
            self.due -= n;
            self.water.run(n as usize);
        }
        // 剛下筆時水流得快，之後只是慢慢變乾，不用一直重畫
        if self.hold.is_some() {
            self.touched = Some(now);
        }
        let lively = self.touched.is_some_and(|t| now - t < Duration::from_secs(3));
        // egui 會提早一格的時間醒來，先加回去
        let early = Duration::from_secs_f32(ui.input(|i| i.predicted_dt));
        ui.ctx().request_repaint_after(early + if lively { FLOW } else { FLOW * 6 });
    }

    /// 只重畫變過的範圍。
    fn render(&mut self, ui: &Ui, water: bool) {
        let (w, h) = if water { self.water.pixels() } else { self.oil.size() };
        let texture = &mut self.boards[water as usize].texture;
        let fresh = texture.as_ref().is_none_or(|t| t.size() != [w, h]);
        let picture = if water {
            if fresh {
                self.water.repaint();
            }
            self.water.picture()
        } else {
            // 上過底色的畫布：中性灰，不影響判斷顏色
            let base = if self.dark { 0.12 } else { 0.62 };
            let dirty = self.oil.take_dirty();
            let area = if fresh { Some([0, 0, w, h]) } else { dirty };
            area.map(|a| (a, self.oil.draw(a, base).into_iter().map(super::w::c32).collect()))
        };
        let Some(([l, t, r, b], pixels)) = picture else { return };
        let image = egui::ColorImage { size: [r - l, b - t], pixels };
        match texture {
            Some(texture) if !fresh => texture.set_partial([l, t], image, TextureOptions::LINEAR),
            _ => *texture = Some(ui.ctx().load_texture(if water { "water" } else { "oil" }, image, TextureOptions::LINEAR)),
        }
    }
}

#[cfg(test)]
impl Mixer {
    pub fn choose(&mut self, water: bool, tool: Tool, paint: usize) {
        let b = &mut self.boards[water as usize];
        (b.tool, b.paint) = (tool, paint);
    }
}
