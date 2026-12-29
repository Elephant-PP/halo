//! 自訂快捷欄的頁面。

use super::App;
use crate::{
    lang::t,
    quickbar::{self, Config, Entry, Item, GROUPS, ITEMS},
    tools::Combo,
    widgets::{self as w, Tip},
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontFamily, FontId, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui};

/// 這個頁面自己的狀態。
#[derive(Default)]
pub struct Page {
    pub open: bool,
    /// 正在拖曳排序的項目
    moving: Option<usize>,
    /// 新增按鍵的名稱與錄到的鍵
    pub name: String,
    pub keys: Option<Combo>,
    /// 移除或還原預設之前的內容，可以撤銷
    before: Option<Config>,
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// 帶圖示的小標籤。`icon` 為空時畫成目前顏色的圓點。
fn chip(ui: &mut Ui, icon: Option<char>, text: &str, now: Color32, solid: bool) -> Response {
    let v = ui.visuals().clone();
    let font = FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 34.0, 26.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        let s = if r.is_pointer_button_down_on() { &v.widgets.active } else if r.hovered() { &v.widgets.hovered } else { &v.widgets.inactive };
        let g = ui.painter();
        if solid || r.hovered() {
            g.rect_filled(rect, 5.0, s.bg_fill);
        }
        if !solid {
            g.rect_stroke(rect, 5.0, Stroke::new(1.0_f32, v.widgets.inactive.bg_stroke.color), StrokeKind::Inside);
        }
        let at = pos2(rect.left() + 15.0, rect.center().y);
        match icon {
            Some(ch) => { g.text(at, Align2::CENTER_CENTER, ch, icon_font(14.0), s.fg_stroke.color); }
            None => { g.circle(at, 6.0, now, Stroke::new(1.0_f32, v.weak_text_color())); }
        }
        g.galley_with_override_text_color(pos2(rect.left() + 27.0, rect.center().y - galley.size().y / 2.0), galley, s.fg_stroke.color);
    }
    r
}

fn face(e: &Entry) -> Option<(Option<char>, String, String)> {
    match e {
        Entry::Item(id) => quickbar::find(id).map(|i: &Item| (i.icon, t(i.short).to_owned(), t(i.name).to_owned())),
        Entry::Key { name, keys } => Combo::parse(keys).map(|c| (Some('\u{E765}'), name.clone(), tr!("按下 {0}", c.pretty()))),
    }
}

impl App {
    /// 快捷欄內容改變後存檔並立即生效。
    fn save_bar(&mut self) {
        if let Err(e) = self.bar.save(&self.bar_path) {
            self.say(false, tr!("无法保存快捷栏：{0}", e));
        }
        self.tools.set_bar(self.bar.clone());
    }

    pub fn bar_settings(&mut self, ui: &mut Ui) {
        let old = self.bar.clone();
        let now = w::c32(self.cur.rgb);
        egui::ScrollArea::vertical().id_salt("bar").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let head = |ui: &mut Ui, t: &str| {
                ui.add_space(6.0);
                ui.label(RichText::new(t).strong());
            };
            let note = |ui: &mut Ui, t: &str| w::prose(ui, t, |t| t.weak());

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("快捷栏")).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    if ui.button(tr!("完成")).clicked() {
                        (self.settings, self.page.open) = (false, false);
                    }
                });
            });
            let key = self.tools.bar_key();
            note(ui, &match key {
                Some(k) if k.is_pair() => {
                    let l = k.labels();
                    let (last, rest) = l.split_last().expect("至少有兩個鍵");
                    tr!("同时按下 {0} 和 {1}，快捷栏就会出现在鼠标位置。再按一次、按 Esc 或把鼠标移开就会关闭。", rest.join(" + "), last)
                }
                Some(_) => tr!("按下快捷键，快捷栏就会出现在鼠标位置。再按一次、按 Esc 或把鼠标移开就会关闭。").into(),
                None => tr!("还没有设置快捷键。也可以从左上角的 Halo 菜单里打开。").into(),
            });
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(24.0);
                ui.label(tr!("快捷键"));
                keycaps(ui, key);
                if ui.button(tr!("修改")).clicked() {
                    self.tools.ask_bar_key();
                }
            });
            if key.is_some_and(Combo::is_pair) {
                ui.checkbox(&mut self.bar.everywhere, tr!("在所有程序里都能呼出"))
                    .tip(tr!("平时只在绘画软件和 Halo 里有效，不影响在别处打字"));
            }

            head(ui, tr!("已放入"));
            note(ui, tr!("拖动可以排序，点击移除。"));
            self.chosen(ui, now);
            ui.horizontal_wrapped(|ui| {
                let undo = self.page.before.is_some();
                if ui.add_enabled(undo, egui::Button::new(tr!("撤销"))).clicked() {
                    if let Some(b) = self.page.before.take() {
                        self.bar.items = b.items;
                    }
                }
                if ui.add_enabled(self.bar.items != Config::default().items, egui::Button::new(tr!("恢复默认"))).clicked() {
                    self.page.before = Some(self.bar.clone());
                    self.bar.items = Config::default().items;
                }
            });

            head(ui, tr!("自己的按键"));
            note(ui, tr!("做成按钮，点一下就替你按下绘画软件里的快捷键，例如撤销、画笔、水平翻转。"));
            ui.horizontal_wrapped(|ui| {
                let label = self.page.keys.map_or(tr!("录制按键…").to_owned(), Combo::pretty);
                // 太窄時名稱自己佔一行
                let width = ui.available_width();
                let rest = width - w::button_width(ui, &label) - w::button_width(ui, tr!("添加")) - 20.0;
                let field = if rest < 80.0 { width - 8.0 } else { rest.min(150.0) };
                ui.add(egui::TextEdit::singleline(&mut self.page.name).hint_text(tr!("名称")).desired_width(field).char_limit(12));
                if ui.button(label).tip(tr!("点击后按下想用的键")).clicked() {
                    self.tools.record();
                }
                let ready = self.page.keys.is_some();
                if ui.add_enabled(ready, egui::Button::new(tr!("添加"))).clicked() {
                    self.add_key();
                }
            });

            head(ui, tr!("可以添加"));
            for (g, name) in GROUPS.iter().enumerate() {
                let left: Vec<&Item> = ITEMS.iter().filter(|i| i.group == g && !self.bar.has(i.id)).collect();
                if left.is_empty() {
                    continue;
                }
                note(ui, t(name));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for i in left {
                        if chip(ui, i.icon, t(i.short), now, false).tip(t(i.name)).clicked() {
                            self.bar.items.push(Entry::Item(i.id.into()));
                            self.page.before = None;
                        }
                    }
                });
            }
            ui.add_space(8.0);
        });
        if self.bar != old {
            self.save_bar();
        }
    }

    pub fn add_key(&mut self) {
        let Some(k) = self.page.keys.take() else { return };
        let name = std::mem::take(&mut self.page.name).trim().to_owned();
        // 沒取名就用按鍵本身當名稱
        let name = if name.is_empty() { k.pretty() } else { name };
        self.bar.items.push(Entry::Key { name, keys: k.to_text() });
        self.page.before = None;
    }

    /// 已經放進快捷欄的項目：拖曳排序、點擊移除。
    fn chosen(&mut self, ui: &mut Ui, now: Color32) {
        let mut spots: Vec<(usize, Rect)> = vec![];
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            for (i, e) in self.bar.items.iter().enumerate() {
                let Some((icon, text, tip)) = face(e) else { continue };
                let r = chip(ui, icon, &text, now, true).tip(tip);
                spots.push((i, r.rect));
                if r.clicked() {
                    remove = Some(i);
                }
                if r.drag_started_by(egui::PointerButton::Primary) {
                    self.page.moving = Some(i);
                }
            }
            if spots.is_empty() {
                ui.weak(tr!("还没有内容，从下面点选添加。"));
            }
        });
        if let Some(from) = self.page.moving {
            let p = ui.input(|i| i.pointer.latest_pos());
            let to = p.and_then(|p| spots.iter().find(|s| s.1.expand(2.0).contains(p))).copied().filter(|s| s.0 != from);
            if let Some((to, r)) = to {
                let x = if to > from { r.right() + 2.0 } else { r.left() - 2.0 };
                ui.painter().vline(x, r.y_range(), Stroke::new(2.0_f32, ui.visuals().strong_text_color()));
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                if let Some((to, _)) = to {
                    self.bar.shift(from, to);
                }
                self.page.moving = None;
            }
        } else if let Some(i) = remove {
            self.page.before = Some(self.bar.clone());
            self.bar.items.remove(i);
        }
    }
}

/// 把快捷鍵畫成鍵帽。
fn keycaps(ui: &mut Ui, key: Option<Combo>) {
    let Some(k) = key else {
        ui.weak(tr!("未设置"));
        return;
    };
    ui.spacing_mut().item_spacing.x = 4.0;
    for (i, s) in k.labels().into_iter().enumerate() {
        if i > 0 {
            ui.weak("+");
        }
        let v = ui.visuals().widgets.inactive;
        let galley = ui.painter().layout_no_wrap(s.to_owned(), FontId::proportional(13.0), ui.visuals().strong_text_color());
        let (rect, _) = ui.allocate_exact_size(vec2((galley.size().x + 12.0).max(24.0), 23.0), Sense::hover());
        ui.painter().rect_filled(rect, 4.0, v.bg_stroke.color);
        ui.painter().rect(rect.with_max_y(rect.bottom() - 2.0), 4.0, v.bg_fill, v.bg_stroke, StrokeKind::Inside);
        ui.painter().galley(rect.center() - galley.size() / 2.0 - vec2(0.0, 1.0), galley, Color32::WHITE);
    }
}
