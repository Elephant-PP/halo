//! 快捷欄：在滑鼠位置彈出的小面板。自己繪製，不會搶走繪畫軟體的焦點。

use super::{canvas::{Canvas, Theme}, keys::{key_label, Combo}, Act, Look};
use crate::{
    color::{clamp_to_gamut, DARK_LIMIT, from_rgb, hex, l_to_lr, lr_to_l, to_rgb, Hue, Lch, Rgb, CHROMA_MAX},
    harmony::{ramp, SCHEMES},
    lang::{self, t},
    link::Mode,
    paint::{self, Paint},
    quickbar::{self, Config, Entry},
    win::{self, wide},
};
use std::{cell::RefCell, mem, ptr, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::*, Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*}, System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const PAD: i32 = 8;
const HEAD: i32 = 38;
/// 按鈕的高；方塊字的標籤短，寬度也用這個，拼音文字要寬一點
const TILE: i32 = 50;
const WIDE: i32 = 66;
const PLANE_H: i32 = 104;
const HUE_H: i32 = 14;
const STRIP: i32 = 24;
/// 色塊左邊的說明文字，最窄與最寬
const LABEL: [i32; 2] = [32, 72];
const PALETTE_ROWS: usize = 3;
/// 滑鼠離開這麼遠就關閉
const AWAY: i32 = 56;
const FLASH: Duration = Duration::from_millis(750);

/// 點了之後要做的事，交給外層處理。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Act(Act),
    Item(&'static str),
    Keys(Combo),
    Customize,
}

#[derive(Clone, PartialEq, Debug)]
enum What {
    Close,
    Pin,
    Gear,
    Plane,
    Hue,
    /// 色塊；`rebase` 為假時不改變配色與明暗的基準
    Color { lch: Lch, rgb: Rgb, rebase: bool, tip: String },
    /// 第幾項功能
    Tile(usize),
    Label(&'static str),
    Hint(&'static str),
    /// 色板的捲動位置（上緣與長度，千分比）
    Scroll(i32, i32),
}

struct Cell { what: What, r: [i32; 4] }

#[derive(Clone, Copy, PartialEq)]
enum Drag { No, Plane, Hue, Title { x: i32, y: i32 } }

/// 取色面板的底圖，色相不變就不用重算。
struct Plane { hue: f64, size: (i32, i32), dark: bool, px: Vec<Rgb> }

pub struct Bar {
    cfg: Config,
    look: Look,
    gray: bool,
    hide: bool,
    /// 正在拖曳或連續調整時，以這裡的顏色為準
    cur: Lch,
    rgb: Rgb,
    cols: i32,
    /// 一格的寬度、色塊左邊說明文字的寬度，依語言而定
    tile: i32,
    label: i32,
    cells: Vec<Cell>,
    h: i32,
    hover: Option<usize>,
    down: Option<usize>,
    drag: Drag,
    pinned: bool,
    scroll: usize,
    flash: Option<(String, Instant)>,
    /// 顯示完訊息就關閉
    leaving: bool,
    plane: Option<Plane>,
    dpi: i32,
    opened: Instant,
}

/// 調整亮度、彩度、色相的按鈕按下後的顏色。
fn step(id: &str, c: Lch) -> Option<Lch> {
    let l = |d: f64| lr_to_l((l_to_lr(c.l) + d).clamp(0.0, 1.0));
    Some(clamp_to_gamut(match id {
        "lighter" => Lch { l: l(0.05), ..c },
        "darker" => Lch { l: l(-0.05), ..c },
        "vivid" => Lch::new(c.l, c.c + 0.02, c.h),
        "muted" => Lch::new(c.l, c.c - 0.02, c.h),
        "hue_back" => Lch::new(c.l, c.c, c.h - 10.0),
        "hue_next" => Lch::new(c.l, c.c, c.h + 10.0),
        _ => return None,
    }))
}

impl Bar {
    pub fn new(cfg: Config, look: Look, gray: bool, hide: bool, dpi: i32) -> Self {
        let cur = look.color.unwrap_or(Lch { l: 0.6, c: 0.0, h: 0.0 });
        let rgb = look.rgb;
        let dense = lang::now().dense();
        let c = Canvas::new(1, 1, dpi);
        let label = [tr!("最近"), tr!("明暗"), tr!("过渡"), tr!("配色"), tr!("色板")].into_iter().map(|s| c.width(s, 11) + 8).max();
        let mut b = Self {
            cfg, look, gray, hide, cur, rgb, cols: if dense { 6 } else { 5 },
            tile: if dense { TILE } else { WIDE }, label: label.unwrap_or(0).clamp(LABEL[0], LABEL[1]), cells: vec![], h: 0, hover: None, down: None, drag: Drag::No, pinned: false,
            scroll: 0, flash: None, leaving: false, plane: None, dpi, opened: Instant::now(),
        };
        b.layout();
        b
    }

    fn width(&self) -> i32 {
        2 * PAD + self.cols * self.tile
    }

    /// 功能太多、螢幕放不下時，改成比較寬的版面。
    pub fn fit(&mut self, max: i32) {
        for cols in [6, 8, 10, 12, 16] {
            self.cols = cols * TILE / self.tile + (self.tile > TILE && cols == 6) as i32;
            self.layout();
            if self.h <= max {
                break;
            }
        }
    }

    fn dark(&self) -> bool {
        self.view("dark_theme").unwrap_or(true)
    }

    fn view(&self, key: &str) -> Option<bool> {
        self.look.view.iter().find(|v| v.0 == key).map(|v| v.1)
    }

    fn layout(&mut self) {
        let w = self.width();
        let inner = w - 2 * PAD;
        let mut v: Vec<Cell> = [What::Close, What::Pin, What::Gear].into_iter().enumerate()
            .map(|(i, what)| Cell { what, r: [w - PAD - 28 * (i as i32 + 1), 5, 28, 28] }).collect();
        let (mut y, mut col) = (HEAD, 0);
        for (i, e) in self.cfg.items.iter().enumerate().filter(|(_, e)| e.known()) {
            let block = match e {
                Entry::Item(id) => quickbar::find(id).filter(|x| x.group == 0).map(|x| x.id),
                Entry::Key { .. } => None,
            };
            let Some(id) = block else {
                v.push(Cell { what: What::Tile(i), r: [PAD + col * self.tile, y, self.tile, TILE] });
                col += 1;
                if col == self.cols {
                    (col, y) = (0, y + TILE);
                }
                continue;
            };
            if col > 0 {
                (col, y) = (0, y + TILE);
            }
            y += match id {
                "picker" => {
                    v.push(Cell { what: What::Plane, r: [PAD, y, inner, PLANE_H] });
                    v.push(Cell { what: What::Hue, r: [PAD, y + PLANE_H + 6, inner, HUE_H] });
                    PLANE_H + 6 + HUE_H + 8
                }
                _ => self.strip(id, y, &mut v) + 6,
            };
        }
        if col > 0 {
            y += TILE;
        }
        (self.cells, self.h) = (v, y + PAD - 2);
    }

    /// 一排（色板最多三排）色塊，回傳高度。
    fn strip(&self, id: &'static str, y: i32, out: &mut Vec<Cell>) -> i32 {
        let base = self.look.base.unwrap_or(self.cur);
        let make = |lch: Lch, rebase: bool| {
            let rgb = to_rgb(lch);
            What::Color { lch, rgb, rebase, tip: hex(rgb) }
        };
        let exact = |rgb: Rgb, tip: String| What::Color { lch: from_rgb(rgb), rgb, rebase: true, tip };
        let per = (self.width() - 2 * PAD - self.label + 2) / 26;
        let (label, hint, colors): (_, _, Vec<What>) = match id {
            "recent" => (tr!("最近"), tr!("用过的颜色会出现在这里"), self.look.recent.iter().take(per as usize).map(|c| exact(*c, hex(*c))).collect()),
            "ramp" => (tr!("明暗"), "", ramp(base, 9).into_iter().map(|c| make(c, false)).collect()),
            "mix" => (tr!("过渡"), "", {
                let (a, b) = (Paint::digital(self.look.prev), Paint::digital(self.rgb));
                (0..9).map(|i| exact(match i { 0 => self.look.prev, 8 => self.rgb, _ => paint::mix(&a, &b, i as f32 / 8.0) }, String::new()))
                    .map(|c| if let What::Color { lch, rgb, rebase, .. } = c { What::Color { lch, rgb, rebase, tip: hex(rgb) } } else { c }).collect()
            }),
            "harmony" => (tr!("配色"), "", {
                let mut a: Vec<f64> = SCHEMES.iter().flat_map(|s| s.angles).map(|a| a.rem_euclid(360.0)).collect();
                a.sort_by(f64::total_cmp);
                a.dedup();
                a.into_iter().map(|a| make(clamp_to_gamut(Lch::new(base.l, base.c, base.h + a)), false)).collect()
            }),
            _ => (tr!("色板"), tr!("色板是空的，点“存入色板”加入颜色"), self.look.palette.iter().map(|s| exact(s.color, s.label())).collect()),
        };
        let area = [PAD + self.label, self.width() - 2 * PAD - self.label];
        out.push(Cell { what: What::Label(label), r: [PAD, y, self.label - 7, STRIP] });
        if colors.is_empty() {
            out.push(Cell { what: What::Hint(hint), r: [area[0], y, area[1], STRIP] });
            return STRIP;
        }
        let wraps = id == "palette";
        // 固定大小的色塊排滿為止；階梯類的平均分配寬度
        let n = if wraps || id == "recent" { per } else { colors.len() as i32 };
        let rows = colors.len().div_ceil(n as usize);
        let shown = if wraps { rows.min(PALETTE_ROWS) } else { 1 };
        let skip = self.scroll.min(rows - shown) * n as usize;
        for (i, what) in colors.into_iter().skip(skip).take(shown * n as usize).enumerate() {
            let (c, r) = (i as i32 % n, i as i32 / n);
            let (l, right) = (area[0] + (area[1] + 2) * c / n, area[0] + (area[1] + 2) * (c + 1) / n - 2);
            out.push(Cell { what, r: [l, y + r * (STRIP + 2), right - l, STRIP] });
        }
        let h = shown as i32 * (STRIP + 2) - 2;
        if rows > shown {
            let at = |k: usize| (k * 1000 / rows) as i32;
            out.push(Cell { what: What::Scroll(at(skip / n as usize), at(shown)), r: [PAD + self.label - 7, y, 3, h] });
        }
        h
    }

    /// 主介面更新了狀態。視窗高度改變時回傳 true。
    fn sync(&mut self, look: Look, gray: bool, hide: bool) -> bool {
        if (self.look == look && self.gray == gray && self.hide == hide) || self.drag != Drag::No {
            return false;
        }
        if look.rgb != self.look.rgb || look.color != self.look.color {
            (self.cur, self.rgb) = (look.color.unwrap_or(self.cur), look.rgb);
        }
        (self.look, self.gray, self.hide) = (look, gray, hide);
        self.relayout()
    }

    fn relayout(&mut self) -> bool {
        let old = self.h;
        let keep = |i: Option<usize>, cells: &[Cell]| i.map(|i| cells[i].r);
        let (hover, down) = (keep(self.hover, &self.cells), keep(self.down, &self.cells));
        self.layout();
        let find = |r: Option<[i32; 4]>, cells: &[Cell]| r.and_then(|r| cells.iter().position(|c| c.r == r));
        (self.hover, self.down) = (find(hover, &self.cells), find(down, &self.cells));
        self.h != old
    }

    fn enabled(&self, id: &str) -> bool {
        match id {
            "embed_csp" => matches!(self.look.mode, Some(Mode::CspDirect | Mode::Pick)),
            "dynamic_colorwheel_color" => self.view("enable_color_wheel") == Some(true),
            "fallback" => self.look.mode == Some(Mode::CspDirect),
            "csp5" => self.look.mode == Some(Mode::Pick),
            "export" => !self.look.palette.is_empty(),
            _ => true,
        }
    }

    fn is_on(&self, id: &str) -> bool {
        match id {
            "gray" => self.gray,
            "auto_hide" => self.hide,
            "fallback" => self.look.fallback,
            "csp5" => self.look.csp5,
            _ => {
                let tab = super::tab_of(id).is_some_and(|t| self.look.tab == Some(t));
                let mode = super::mode_of(id).is_some_and(|m| self.look.mode == Some(m));
                tab || mode || self.view(id) == Some(true)
            }
        }
    }

    /// 顏色圓點按鈕按下後會變成的顏色。
    fn dot(&self, id: &str) -> Option<(Lch, Rgb)> {
        match id {
            "swap" => Some((from_rgb(self.look.prev), self.look.prev)),
            "complement" => {
                let c = clamp_to_gamut(Lch::new(self.cur.l, self.cur.c, self.cur.h + 180.0));
                Some((c, to_rgb(c)))
            }
            _ => step(id, self.cur).map(|c| (c, to_rgb(c))),
        }
    }

    fn clickable(&self, i: usize) -> bool {
        match &self.cells[i].what {
            What::Label(_) | What::Hint(_) | What::Scroll(..) => false,
            What::Tile(n) => !matches!(&self.cfg.items[*n], Entry::Item(id) if !self.enabled(id)),
            _ => true,
        }
    }

    fn logical(&self, x: i32, y: i32) -> (i32, i32) {
        ((x * 96).div_euclid(self.dpi), (y * 96).div_euclid(self.dpi))
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.logical(x, y);
        self.cells.iter().position(|c| (c.r[0]..c.r[0] + c.r[2]).contains(&x) && (c.r[1]..c.r[1] + c.r[3]).contains(&y))
            .filter(|i| !matches!(self.cells[*i].what, What::Label(_) | What::Hint(_) | What::Scroll(..)))
    }

    fn set(&mut self, lch: Lch, rgb: Rgb) {
        (self.cur, self.rgb) = (lch, rgb);
        self.relayout();
    }

    /// 取色面板與色相條：依滑鼠位置算出顏色。
    fn drag_color(&mut self, x: i32, y: i32) -> Option<Do> {
        let what = if self.drag == Drag::Plane { What::Plane } else { What::Hue };
        let r = self.cells.iter().find(|c| c.what == what)?.r;
        let k = self.dpi as f64 / 96.0;
        let t = ((x as f64 / k - r[0] as f64) / r[2] as f64).clamp(0.0, 1.0);
        let v = (1.0 - (y as f64 / k - r[1] as f64) / r[3] as f64).clamp(0.0, 1.0);
        let c = if self.drag == Drag::Plane {
            Lch { l: lr_to_l(t), c: v * CHROMA_MAX, h: self.cur.h }
        } else {
            Lch { h: (t * 360.0).min(359.99), ..self.cur }
        };
        let c = clamp_to_gamut(c);
        self.set(c, to_rgb(c));
        Some(Do::Act(Act::Drag(c)))
    }

    fn press(&mut self, x: i32, y: i32) -> Option<Do> {
        self.hover = self.at(x, y);
        self.down = self.hover;
        self.drag = match self.hover.map(|i| &self.cells[i].what) {
            Some(What::Plane) => Drag::Plane,
            Some(What::Hue) => Drag::Hue,
            None if self.logical(x, y).1 < HEAD => Drag::Title { x, y },
            _ => Drag::No,
        };
        matches!(self.drag, Drag::Plane | Drag::Hue).then(|| self.drag_color(x, y)).flatten()
    }

    /// 放開滑鼠。回傳要做的事，以及做完要不要關閉。
    fn release(&mut self, x: i32, y: i32) -> (Option<Do>, bool) {
        if let Some(d) = self.stop_drag() {
            return (Some(d), false);
        }
        let hit = self.at(x, y);
        match self.down.take().filter(|d| Some(*d) == hit && self.clickable(*d)) {
            Some(i) => self.click(i),
            None => (None, false),
        }
    }

    /// 拖曳結束或中斷；選過顏色就要通知主介面收尾。
    fn stop_drag(&mut self) -> Option<Do> {
        matches!(mem::replace(&mut self.drag, Drag::No), Drag::Plane | Drag::Hue).then_some(Do::Act(Act::Commit))
    }

    fn say(&mut self, text: String) {
        self.flash = Some((text, Instant::now()));
        self.leaving = !self.pinned;
    }

    fn click(&mut self, i: usize) -> (Option<Do>, bool) {
        let done = !self.pinned;
        match self.cells[i].what.clone() {
            What::Close => (None, true),
            What::Pin => {
                self.pinned = !self.pinned;
                (None, false)
            }
            What::Gear => (Some(Do::Customize), true),
            What::Color { lch, rgb, rebase, .. } => {
                self.set(lch, rgb);
                (Some(Do::Act(Act::Pick { lch, rgb, rebase })), done)
            }
            What::Tile(n) => match self.cfg.items[n].clone() {
                Entry::Key { keys, .. } => (Combo::parse(&keys).map(Do::Keys), done),
                Entry::Item(id) => {
                    let id = quickbar::find(&id).expect("版面只放認得的功能").id;
                    if let Some((lch, rgb)) = self.dot(id) {
                        self.set(lch, rgb);
                        let small = step(id, lch).is_some();
                        return (Some(Do::Act(if small { Act::Step(lch) } else { Act::Pick { lch, rgb, rebase: true } })), done && !small);
                    }
                    match id {
                        "save" => self.say(tr!("已存入“{0}”", self.look.palette_name)),
                        "copy" => {
                            let ok = win::copy_text(&hex(self.rgb));
                            self.say(if ok { tr!("已复制 {0}", hex(self.rgb)) } else { tr!("复制失败，剪贴板正被其他程序使用").into() });
                            return (None, false);
                        }
                        _ => return (Some(Do::Item(id)), done),
                    }
                    (Some(Do::Item(id)), false)
                }
            },
            _ => (None, false),
        }
    }

    fn wheel(&mut self, up: bool) {
        let per = ((self.width() - 2 * PAD - self.label + 2) / 26) as usize;
        let last = self.look.palette.len().div_ceil(per).saturating_sub(PALETTE_ROWS);
        self.scroll = if up { self.scroll.min(last).saturating_sub(1) } else { (self.scroll + 1).min(last) };
        self.layout();
        self.hover = None;
    }

    /// 標題列顯示的文字：訊息、滑鼠下的功能名稱，或目前的顏色。
    fn caption(&self) -> (String, bool) {
        if let Some((s, _)) = &self.flash {
            return (s.clone(), true);
        }
        let name = self.hover.and_then(|i| Some(match &self.cells[i].what {
            What::Close => tr!("关闭").into(),
            What::Pin => if self.pinned { tr!("取消固定") } else { tr!("固定，用完不自动关闭") }.into(),
            What::Gear => tr!("自定义快捷栏").into(),
            What::Color { tip, .. } => tip.clone(),
            What::Tile(n) => match &self.cfg.items[*n] {
                Entry::Key { name, keys } => format!("{name}  {}", Combo::parse(keys)?.pretty()),
                Entry::Item(id) => t(quickbar::find(id)?.name).into(),
            },
            _ => return None,
        }));
        (name.clone().unwrap_or_else(|| hex(self.rgb)), name.is_none())
    }

    fn paint(&mut self, c: &mut Canvas) {
        let (dark, t) = (self.dark(), Theme::of(self.dark()));
        let g = |v: u8| [v; 3];
        c.fill(g(t.bg));
        // 上一個與目前的顏色
        c.rounded([PAD, 9, 44, 20], 5, self.rgb, Some(g(t.edge)));
        let prev = self.look.prev;
        c.each([PAD + 1, 10, 42, 18], 4, |x, _| (x < 0.5).then_some(prev));
        let (text, strong) = self.caption();
        c.text(&text, [PAD + 52, 0, self.width() - 2 * PAD - 52 - 88, HEAD], 13, strong, g(if strong { t.strong } else { t.text }), DT_LEFT);
        for i in 0..self.cells.len() {
            let r = self.cells[i].r;
            let live = self.clickable(i);
            let hot = live && self.hover == Some(i);
            let sunk = hot && self.down == Some(i);
            let back = |c: &mut Canvas, on: bool, r: [i32; 4]| {
                let fill = if on { t.on } else if sunk { t.raised } else { t.hover };
                if hot || on {
                    c.rounded([r[0] + 1, r[1] + 1, r[2] - 2, r[3] - 2], 6, g(fill), on.then_some(g(t.muted)));
                }
            };
            match self.cells[i].what.clone() {
                What::Close => {
                    back(c, false, r);
                    c.cross(r, g(if hot { t.strong } else { t.muted }));
                }
                What::Pin => {
                    back(c, self.pinned, r);
                    c.icon(if self.pinned { '\u{E840}' } else { '\u{E718}' }, r, 14, g(if hot || self.pinned { t.strong } else { t.muted }));
                }
                What::Gear => {
                    back(c, false, r);
                    c.icon('\u{E70F}', r, 14, g(if hot { t.strong } else { t.muted }));
                }
                What::Plane => self.paint_plane(c, r, dark, &t),
                What::Hue => {
                    c.each(r, 4, |x, _| Some(to_rgb(Lch { l: 0.75, c: 0.125, h: x as f64 * 360.0 })));
                    let x = r[0] as f32 + (self.cur.h / 360.0) as f32 * r[2] as f32;
                    let x = x.clamp(r[0] as f32 + 4.0, (r[0] + r[2]) as f32 - 4.0);
                    marker(c, (x, r[1] as f32 + r[3] as f32 / 2.0), 5.0);
                }
                What::Color { rgb, .. } => {
                    let edge = if rgb == self.rgb { Some(g(t.strong)) } else if hot { Some(g(t.muted)) } else { None };
                    c.rounded(r, 4, rgb, edge);
                }
                What::Label(s) => c.text(s, r, 11, false, g(t.muted), DT_LEFT),
                What::Hint(s) => c.text(s, r, 12, false, g(t.muted), DT_LEFT),
                What::Scroll(top, len) => {
                    c.rounded(r, 1, g(t.raised), None);
                    c.rounded([r[0], r[1] + r[3] * top / 1000, r[2], (r[3] * len / 1000).max(6)], 1, g(t.muted), None);
                }
                What::Tile(n) => {
                    let entry = self.cfg.items[n].clone();
                    let (on, label) = match &entry {
                        Entry::Item(id) => (live && self.is_on(id), quickbar::find(id).map_or("", |x| x.label())),
                        Entry::Key { name, .. } => (false, name.as_str()),
                    };
                    back(c, on, r);
                    let ink = g(if !live { t.edge } else if hot || on { t.strong } else { t.text });
                    let top = [r[0], r[1] + 5, r[2], 24];
                    match &entry {
                        Entry::Item(id) => match self.dot(id) {
                            Some((_, rgb)) => c.dot((r[0] as f32 + r[2] as f32 / 2.0, r[1] as f32 + 17.0), 8.5, rgb, Some(g(t.muted)), false),
                            None => if let Some(ch) = quickbar::find(id).and_then(|x| x.icon) { c.icon(ch, top, 18, ink) },
                        },
                        Entry::Key { keys, .. } => {
                            // 畫成一顆鍵帽，有修飾鍵時加一點提示
                            let k = Combo::parse(keys).unwrap_or_default();
                            let s = key_label(k.key).unwrap_or_default();
                            let w = (c.width(s, 11) + 12).clamp(22, r[2] - 6);
                            let x = r[0] + (r[2] - w) / 2;
                            c.rounded([x, r[1] + 7, w, 21], 4, g(t.muted), None);
                            c.rounded([x, r[1] + 7, w, 19], 4, g(t.raised), Some(g(t.muted)));
                            c.text(s, [x, r[1] + 7, w, 19], 11, true, ink, DT_CENTER);
                        }
                    }
                    // 長一點的標籤縮小一號
                    let size = if self.tile > TILE && c.width(label, 11) > r[2] - 2 { 10 } else { 11 };
                    c.text(label, [r[0] + 1, r[1] + 30, r[2] - 2, 15], size, false, g(if !live { t.edge } else if hot || on { t.strong } else { t.muted }), DT_CENTER);
                }
            }
        }
    }

    /// 橫軸亮度、縱軸彩度，和取色器的面板相同。
    fn paint_plane(&mut self, c: &mut Canvas, r: [i32; 4], dark: bool, t: &Theme) {
        let size = ((r[2] * self.dpi / 96).max(1), (r[3] * self.dpi / 96).max(1));
        let hue = self.cur.h;
        if self.plane.as_ref().is_none_or(|p| (p.hue, p.size, p.dark) != (hue, size, dark)) {
            let (w, h) = size;
            let back = if dark { 58u8 } else { 200 };
            let mut px = vec![[back; 3]; (w * h) as usize];
            let line = Hue::new(hue);
            for x in 0..w {
                let l = lr_to_l((x as f64 + 0.5) / w as f64);
                let top = line.max_chroma(l).min(CHROMA_MAX).min(l * DARK_LIMIT);
                for y in 0..h {
                    let at = (1.0 - (y as f64 + 0.5) / h as f64) * CHROMA_MAX;
                    let a = ((top - at) / CHROMA_MAX * h as f64 + 0.5).clamp(0.0, 1.0);
                    if a > 0.0 {
                        let rgb = line.rgb(l, at.min(top));
                        px[(y * w + x) as usize] = rgb.map(|v| (back as f64 + (v as f64 - back as f64) * a).round() as u8);
                    }
                }
            }
            self.plane = Some(Plane { hue, size, dark, px });
        }
        let p = self.plane.as_ref().expect("上面剛算好");
        c.rounded(r, 4, [t.edge; 3], None);
        c.each(r, 4, |x, y| {
            let (px, py) = (((x * size.0 as f32) as i32).min(size.0 - 1), ((y * size.1 as f32) as i32).min(size.1 - 1));
            Some(p.px[(py * size.0 + px) as usize])
        });
        let x = r[0] as f32 + l_to_lr(self.cur.l) as f32 * r[2] as f32;
        let y = (r[1] + r[3]) as f32 - (self.cur.c / CHROMA_MAX).min(1.0) as f32 * r[3] as f32;
        let inside = |v: f32, lo: i32, len: i32| v.clamp(lo as f32 + 2.0, (lo + len) as f32 - 2.0);
        marker(c, (inside(x, r[0], r[2]), inside(y, r[1], r[3])), 5.0);
    }
}

/// 黑白雙圈，在任何顏色上都看得見。
fn marker(c: &mut Canvas, (x, y): (f32, f32), r: f32) {
    let k = c.dpi as f32 / 96.0;
    let (x, y, r) = (x * k, y * k, r * k);
    let area = |r: f32| [x - r, y - r, x + r, y + r];
    c.shape(area(r + 2.0 * k), [20; 3], |px, py| ((px - x).hypot(py - y) - r).abs() - 1.7 * k);
    c.shape(area(r + 2.0 * k), [255; 3], |px, py| ((px - x).hypot(py - y) - r).abs() - 0.9 * k);
}

thread_local!(static OPEN: RefCell<Option<(HWND, Bar)>> = const { RefCell::new(None) });

fn with<T>(f: impl FnOnce(&mut Bar) -> T) -> Option<T> {
    OPEN.with(|o| o.try_borrow_mut().ok()?.as_mut().map(|b| f(&mut b.1)))
}

fn window() -> Option<HWND> {
    OPEN.with(|o| o.try_borrow().ok()?.as_ref().map(|b| b.0))
}

/// 某一點離視窗多遠（像素）；在裡面是 0。
fn distance(h: HWND, (x, y): (i32, i32)) -> i32 {
    let Some(r) = win::Window(h).rect() else { return 0 };
    (r.left - x).max(x - r.right + 1).max(r.top - y).max(y - r.bottom + 1).max(0)
}

/// 開著，而且蓋住這一點。
pub fn covers(at: (i32, i32)) -> bool {
    window().is_some_and(|h| distance(h, at) == 0)
}

pub fn close() {
    let Some((h, mut b)) = OPEN.with(|o| o.try_borrow_mut().ok()?.take()) else { return };
    if let Some(d) = b.stop_drag() {
        super::perform(d);
    }
    super::bar_state(false);
    unsafe { DestroyWindow(h) };
}

fn resize(h: HWND) {
    if let Some((w, hh)) = with(|b| (b.width() * b.dpi / 96, b.h * b.dpi / 96)) {
        unsafe { SetWindowPos(h, ptr::null_mut(), 0, 0, w, hh, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

/// 定時檢查：同步狀態、訊息到時間、滑鼠離開。
fn tick(h: HWND) {
    let (look, gray, hide) = super::snapshot();
    let away = distance(h, win::cursor());
    let pressed = unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } < 0;
    let mut resized = false;
    let out = with(|b| {
        resized = b.sync(look, gray, hide);
        if b.flash.as_ref().is_some_and(|f| f.1.elapsed() > FLASH) {
            b.flash = None;
            if mem::take(&mut b.leaving) && !b.pinned {
                return true;
            }
        }
        let far = away > AWAY * b.dpi / 96;
        !b.pinned && b.drag == Drag::No && b.opened.elapsed() > Duration::from_millis(250) && (far || pressed && away > 0)
    });
    if out == Some(true) {
        return close();
    }
    if resized {
        resize(h);
    }
    unsafe { InvalidateRect(h, ptr::null(), 0) };
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
    match msg {
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE | WM_POINTERACTIVATE => return MA_NOACTIVATE as _,
        // 數位筆：關掉「長按等於右鍵」與筆勢，拖曳才會立刻開始
        0x02CC => return 0x0001_0001,
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            with(|b| {
                let mut c = Canvas::new(b.width(), b.h, b.dpi);
                b.paint(&mut c);
                BitBlt(dc, 0, 0, c.w, c.h, c.dc, 0, 0, SRCCOPY);
            });
            EndPaint(h, &ps);
            return 0;
        }
        WM_TIMER => {
            tick(h);
            return 0;
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            let job = with(|b| match b.drag {
                Drag::Title { x: fx, y: fy } => {
                    if let Some(r) = win::Window(h).rect() {
                        SetWindowPos(h, ptr::null_mut(), r.left + x - fx, r.top + y - fy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    None
                }
                Drag::No => {
                    b.hover = b.at(x, y);
                    None
                }
                _ => b.drag_color(x, y),
            });
            if let Some(d) = job.flatten() {
                super::perform(d);
            }
        }
        WM_MOUSELEAVE => { with(|b| b.hover = None); }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(h);
            if let Some(d) = with(|b| b.press(x, y)).flatten() {
                super::perform(d);
            }
        }
        WM_LBUTTONUP => {
            let (job, done) = with(|b| b.release(x, y)).unwrap_or((None, false));
            ReleaseCapture();
            super::bar_state(with(|b| !b.pinned) == Some(true));
            if done {
                close();
            }
            if let Some(d) = job {
                super::perform(d);
            }
            if done {
                return 0;
            }
        }
        WM_CAPTURECHANGED => {
            if let Some(d) = with(|b| { b.down = None; b.stop_drag() }).flatten() {
                super::perform(d);
            }
        }
        WM_MOUSEWHEEL => {
            with(|b| b.wheel((w >> 16) as i16 > 0));
        }
        WM_CLOSE => {
            close();
            return 0;
        }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    InvalidateRect(h, ptr::null(), 0);
    0
}

/// 在 `at`（滑鼠位置）打開。標題列對準滑鼠，不會一打開就誤點到功能。
pub fn open(at: (i32, i32), cfg: Config, look: Look, gray: bool, hide: bool) {
    close();
    let (dpi, area) = win::monitor_at(at);
    let mut b = Bar::new(cfg, look, gray, hide, dpi);
    let px = |v: i32| v * dpi / 96;
    b.fit((area.bottom - area.top) * 96 / dpi - 16);
    let (w, h, m) = (px(b.width()), px(b.h), px(8));
    let x = (at.0 - w / 2).min(area.right - w - m).max(area.left + m);
    let y = (at.1 - px(HEAD / 2)).min(area.bottom - h - m).max(area.top + m);
    let edge = Theme::of(b.dark()).edge;
    unsafe {
        let inst = GetModuleHandleW(ptr::null());
        let class = wide("HaloBar");
        let wc = WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW), ..mem::zeroed() };
        RegisterClassW(&wc); // 重複註冊會失敗，無妨
        let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), wide(tr!("Halo 快捷栏")).as_ptr(), WS_POPUP,
            x, y, w, h, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
        if hwnd.is_null() {
            return;
        }
        for (attr, v) in [(33, 2u32), (34, u32::from_le_bytes([edge, edge, edge, 0]))] {
            DwmSetWindowAttribute(hwnd, attr, &v as *const _ as _, 4);
        }
        // 數位筆：關掉長按變右鍵與輕撥手勢，點下去才不會延遲
        SetPropW(hwnd, wide("MicrosoftTabletPenServiceProperty").as_ptr(), 0x0001_0019 as _);
        OPEN.set(Some((hwnd, b)));
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, 30, None);
    }
    super::bar_state(true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lang::Lang, palette::Swatch, quickbar::ITEMS};

    fn look() -> Look {
        let rgb = [200, 96, 72];
        Look {
            mode: Some(Mode::CspDirect), ready: true, view: vec![("dark_theme", true), ("embed_csp", true)],
            color: Some(from_rgb(rgb)), rgb, prev: [40, 90, 200], base: Some(from_rgb(rgb)),
            recent: vec![rgb, [40, 90, 200], [240, 210, 160], [90, 60, 50], [20, 130, 110]],
            palette: (0..47u8).map(|i| Swatch::new([i * 5, 255 - i * 4, i * 3 + 40])).collect(), palette_name: "我的色板".into(),
            tab: Some(3), ..Default::default()
        }
    }
    fn bar(ids: &[&str]) -> Bar {
        let items = ids.iter().map(|i| Entry::Item(i.to_string())).collect();
        Bar::new(Config { items, ..Default::default() }, look(), false, false, 96)
    }
    /// 點一下某個功能
    fn tap(b: &mut Bar, id: &str) -> (Option<Do>, bool) {
        let r = b.cells.iter().find(|c| matches!(c.what, What::Tile(n) if b.cfg.items[n] == Entry::Item(id.into()))).unwrap_or_else(|| panic!("{id}")).r;
        b.press(r[0] + 5, r[1] + 5);
        b.release(r[0] + 6, r[1] + 6)
    }

    #[test]
    fn everything_fits_without_overlap() {
        let mut all: Vec<Entry> = ITEMS.iter().map(|i| Entry::Item(i.id.into())).collect();
        all.insert(9, Entry::Key { name: "撤销".into(), keys: "^z".into() });
        all.insert(10, Entry::Item("from_the_future".into()));
        for (items, max) in [(Config::default().items, 900), (all.clone(), 900), (all, 560), (vec![], 900)] {
            let mut b = Bar::new(Config { items, ..Default::default() }, look(), false, false, 144);
            b.fit(max);
            assert!(b.h <= max, "{} > {max}", b.h);
            for (i, a) in b.cells.iter().enumerate() {
                let [x, y, w, h] = a.r;
                assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= b.width() && y + h <= b.h, "{:?} {:?}", a.what, a.r);
                for c in &b.cells[..i] {
                    let o = c.r;
                    assert!(x >= o[0] + o[2] || o[0] >= x + w || y >= o[1] + o[3] || o[1] >= y + h, "{:?} 疊到 {:?}", a.what, c.what);
                }
            }
        }
    }

    #[test]
    fn every_button_does_something() {
        for i in ITEMS.iter().filter(|i| i.group > 0) {
            let mut b = bar(&[i.id]);
            let on = b.enabled(i.id);
            let (job, _) = tap(&mut b, i.id);
            assert_eq!(job.is_some(), on && i.id != "copy", "{}", i.id);
            if let Some(Do::Item(id)) = job {
                assert!(super::super::item_known(id), "{id} 沒有對應的動作");
            }
        }
    }

    #[test]
    fn small_steps_stay_open_and_picks_close() {
        let mut b = bar(&["lighter", "swap", "gray", "ramp"]);
        let l = b.cur.l;
        let (job, closes) = tap(&mut b, "lighter");
        assert!(matches!(job, Some(Do::Act(Act::Step(c))) if c.l > l) && !closes);
        assert!(b.cur.l > l);
        let (job, closes) = tap(&mut b, "swap");
        assert!(matches!(job, Some(Do::Act(Act::Pick { rgb: [40, 90, 200], .. }))) && closes);
        // 固定之後用完不關閉
        let mut b = bar(&["gray"]);
        b.click(1);
        assert!(b.pinned);
        assert_eq!(tap(&mut b, "gray"), (Some(Do::Item("gray")), false));
        // 明暗階梯不改變基準
        let mut b = bar(&["ramp"]);
        let i = b.cells.iter().position(|c| matches!(c.what, What::Color { .. })).unwrap();
        assert!(matches!(b.click(i), (Some(Do::Act(Act::Pick { rebase: false, .. })), true)));
    }

    #[test]
    fn dragging_the_picker_changes_color_and_commits_once() {
        let mut b = bar(&["picker"]);
        let r = b.cells.iter().find(|c| c.what == What::Plane).unwrap().r;
        assert!(matches!(b.press(r[0] + 150, r[1] + 80), Some(Do::Act(Act::Drag(_)))));
        // 拖曳中主介面回報的舊狀態不能蓋掉
        let rgb = b.rgb;
        b.sync(Look { rgb: [1, 2, 3], ..look() }, false, false);
        assert_eq!(b.rgb, rgb);
        assert!(matches!(b.drag_color(r[0] + 900, r[1] - 900), Some(Do::Act(Act::Drag(c))) if c.l <= 1.0));
        assert_eq!(b.release(0, 0), (Some(Do::Act(Act::Commit)), false));
        assert_eq!(b.stop_drag(), None);
    }

    #[test]
    fn palette_scrolls_to_the_last_color() {
        let mut b = bar(&["palette"]);
        let shown = |b: &Bar| b.cells.iter().filter_map(|c| match &c.what { What::Color { rgb, .. } => Some(*rgb), _ => None }).collect::<Vec<_>>();
        assert_eq!((shown(&b).len(), shown(&b)[0]), (30, look().palette[0].color));
        for _ in 0..9 {
            b.wheel(false);
        }
        assert_eq!(*shown(&b).last().unwrap(), look().palette[46].color);
        b.wheel(true);
        assert_eq!(b.scroll, 1);
    }

    /// 設定 HALO_SHOT 時畫成 PPM，供人檢查外觀；HALO_LANG 選語言。
    #[test]
    fn labels_fit_and_every_state_paints() {
        let mut long = vec![];
        for l in Lang::ALL {
            lang::set(l);
            let c = Canvas::new(1, 1, 144);
            let (tile, size) = if l.dense() { (TILE, 11) } else { (WIDE, 10) };
            for i in ITEMS.iter().filter(|i| i.group > 0) {
                let w = c.width(i.label(), size);
                if w > tile - 2 {
                    long.push(format!("{l:?} {}：{w}", i.label()));
                }
            }
            for s in [tr!("最近"), tr!("明暗"), tr!("过渡"), tr!("配色"), tr!("色板")] {
                if c.width(s, 11) > LABEL[1] - 8 {
                    long.push(format!("{l:?} {s}：{}", c.width(s, 11)));
                }
            }
        }
        assert!(long.is_empty(), "標籤太長：{long:#?}");
        lang::set(Lang::Hans);
        lang::set(std::env::var("HALO_LANG").ok().and_then(|l| Lang::from_code(&l)).unwrap_or(Lang::Hans));
        let mut list = vec![];
        for dark in [true, false] {
            let mut l = look();
            l.view[0].1 = dark;
            let mut cfg = Config::default();
            cfg.items.push(Entry::Key { name: "撤销".into(), keys: "^z".into() });
            cfg.items.push(Entry::Key { name: "画笔".into(), keys: "b".into() });
            let mut b = Bar::new(cfg, l.clone(), true, false, 144);
            b.hover = b.cells.iter().position(|c| c.what == What::Tile(4));
            list.push(b);
            let mut b = Bar::new(Config { items: ITEMS.iter().map(|i| Entry::Item(i.id.into())).collect(), ..Default::default() }, l, false, true, 144);
            b.fit(560);
            b.pinned = true;
            b.flash = Some((tr!("已存入“{0}”", tr!("我的色板")), Instant::now()));
            list.push(b);
        }
        for (i, mut b) in list.into_iter().enumerate() {
            let mut c = Canvas::new(b.width(), b.h, b.dpi);
            b.paint(&mut c);
            let (w, h) = (c.w, c.h);
            let px = c.pixels();
            assert!(px.iter().any(|p| *p != px[0]));
            if let Ok(dir) = std::env::var("HALO_SHOT") {
                let mut o = format!("P6 {w} {h} 255\n").into_bytes();
                px.iter().for_each(|p| o.extend(&p.to_be_bytes()[1..]));
                std::fs::write(format!("{dir}/bar_{i}.ppm"), o).unwrap();
            }
        }
    }
}
