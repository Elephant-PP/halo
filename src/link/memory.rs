//! 直接寫入模式（SAI2 / SAI1 / 優動漫）。
//!
//! 前景色是程式裡位置固定的全域變數。使用者把滑鼠停在色塊上按一次 M，
//! 我們就知道目前的顏色，在主模組的可寫區段裡找出同樣的值；
//! 若有多個，換個顏色再按一次取交集。之後只要記住位移，不必注入程式碼。

use crate::{color::Rgb, config::Ini, win::{Process, Window}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    Bgr,
    Rgb,
}

impl Order {
    fn arrange(self, [r, g, b]: Rgb) -> [u8; 3] {
        match self {
            Order::Bgr => [b, g, r],
            Order::Rgb => [r, g, b],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub offset: usize,
    pub order: Order,
}

/// 灰色或紅藍相同的顏色分不出 RGB / BGR，黑白更是到處都是，不能拿來定位。
pub fn usable_for_search([r, g, b]: Rgb) -> bool {
    r.abs_diff(b) >= 24 && r.abs_diff(g).max(g.abs_diff(b)) >= 24
}

pub fn find(regions: &[(usize, Vec<u8>)], rgb: Rgb) -> Vec<Spot> {
    let mut out = vec![];
    for (base, data) in regions {
        for order in [Order::Bgr, Order::Rgb] {
            let want = order.arrange(rgb);
            // 顏色存成 32 位元整數，必定對齊 4；第 4 個位元組是透明度或 0
            out.extend(data.chunks_exact(4).enumerate()
                .filter(|(_, c)| c[..3] == want && matches!(c[3], 0 | 0xFF))
                .map(|(i, _)| Spot { offset: base + i * 4, order }));
        }
    }
    out
}

/// 逐步縮小的定位過程。
#[derive(Default)]
pub struct Search {
    found: Option<(u32, Vec<Spot>)>,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Bound(Spot),
    /// 換個顏色再按一次
    Again(usize),
    NotFound,
}

impl Search {
    pub fn step(&mut self, pid: u32, regions: &[(usize, Vec<u8>)], rgb: Rgb) -> Step {
        let mut now = find(regions, rgb);
        if let Some((p, prev)) = self.found.take() {
            if p == pid {
                now.retain(|s| prev.contains(s));
            }
        }
        match now[..] {
            [] => Step::NotFound,
            [one] => Step::Bound(one),
            _ => {
                let n = now.len();
                self.found = Some((pid, now));
                Step::Again(n)
            }
        }
    }
}

pub struct Target {
    pub section: &'static str,
    pub name: &'static str,
    matches: fn(Window) -> bool,
}

impl Target {
    fn main_window(&self) -> Option<Window> {
        Window::largest(|w| (self.matches)(w))
    }
}

pub const SAI2: Target = Target { section: "sai2", name: "SAI2", matches: |w| w.exe() == "sai2.exe" };
pub const SAI1: Target = Target { section: "sai1", name: "SAI1", matches: |w| w.exe() == "sai.exe" };
// 優動漫各版本的執行檔名不同，與原版一樣認標題
pub const UDM: Target = Target { section: "udm", name: "优动漫", matches: |w| w.title().contains("优动漫") };

pub struct Writer {
    proc: Process,
    window: Window,
    spot: Spot,
    order: Order,
}

impl Writer {
    pub fn open(t: &Target, ini: &Ini) -> Result<Self, String> {
        let name = crate::lang::t(t.name);
        let window = t.main_window().ok_or_else(|| tr!("{0} 未运行", name))?;
        let offset = ini.get(t.section, "offset").and_then(|s| usize::from_str_radix(s.trim_start_matches("0x"), 16).ok())
            .ok_or_else(|| tr!("还没有绑定 {0}：把鼠标停在 {0} 的前景色色块上，按 M 键", name))?;
        let order = if ini.get(t.section, "order") == Some("rgb") { Order::Rgb } else { Order::Bgr };
        let proc = Process::open(window.pid()).ok_or_else(|| denied(name))?;
        if ini.get(t.section, "stamp") != Some(proc.stamp().as_str()) {
            return Err(tr!("{0} 的版本已改变，请重新把鼠标停在前景色色块上按 M 键", name));
        }
        Ok(Self { proc, window, spot: Spot { offset, order }, order })
    }

    pub fn alive(&self) -> bool {
        self.proc.alive()
    }

    pub fn get(&self) -> Option<Rgb> {
        let mut b = [0; 3];
        self.proc.read(self.proc.base + self.spot.offset, &mut b).then(|| self.order.arrange(b))
    }

    pub fn set(&self, rgb: Rgb) -> bool {
        let ok = self.proc.write(self.proc.base + self.spot.offset, &self.order.arrange(rgb));
        self.window.redraw();
        ok
    }
}

pub fn denied(name: &str) -> String {
    tr!("无法访问 {0}。如果它以管理员身份运行，取色器也需要以管理员身份运行", name)
}

pub fn bind(t: &Target, search: &mut Search, pos: (i32, i32), ini: &mut Ini) -> Result<String, String> {
    let name = crate::lang::t(t.name);
    let w = Window::at(pos).filter(|w| (t.matches)(*w))
        .ok_or_else(|| tr!("鼠标下面不是 {0} 的窗口，请停在它的前景色色块上再按 M 键", name))?;
    let rgb = crate::win::pixel(pos).ok_or(tr!("读不到鼠标下的颜色"))?;
    if !usable_for_search(rgb) {
        return Err(tr!("请先在 {0} 里选一个鲜艳的颜色（比如橙色），再把鼠标停在前景色色块上按 M 键", name));
    }
    let proc = Process::open(w.pid()).ok_or_else(|| denied(name))?;
    match search.step(proc.pid, &proc.globals(), rgb) {
        Step::Bound(s) => {
            ini.set(t.section, "offset", format!("0x{:X}", s.offset));
            ini.set(t.section, "order", if s.order == Order::Rgb { "rgb" } else { "bgr" });
            ini.set(t.section, "stamp", proc.stamp());
            Ok(tr!("{0} 绑定成功", name))
        }
        Step::Again(n) => Err(tr!("找到 {0} 个可能的位置。请在 {1} 里换一个鲜艳的颜色，再按一次 M 键", n, name)),
        Step::NotFound => Err(tr!("没有找到这个颜色，请确认鼠标停在前景色色块上，然后重试").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(words: &[[u8; 4]]) -> Vec<(usize, Vec<u8>)> {
        vec![(0x1000, words.concat())]
    }

    #[test]
    fn search_narrows_to_the_real_variable() {
        let mut s = Search::default();
        let orange = [240, 130, 20];
        let first = mem(&[[0; 4], [20, 130, 240, 255], [20, 130, 240, 0], [240, 130, 20, 7]]);
        assert_eq!(s.step(1, &first, orange), Step::Again(2));
        let second = mem(&[[0; 4], [200, 90, 30, 255], [20, 130, 240, 0], [0; 4]]);
        assert_eq!(s.step(1, &second, [30, 90, 200]), Step::Bound(Spot { offset: 0x1004, order: Order::Bgr }));
        // 綁定後狀態清空；換了行程也不沿用舊候選
        assert_eq!(s.step(1, &first, orange), Step::Again(2));
        assert_eq!(s.step(2, &second, [30, 90, 200]), Step::Bound(Spot { offset: 0x1004, order: Order::Bgr }));
        assert_eq!(s.step(2, &second, [1, 2, 99]), Step::NotFound);
    }

    #[test]
    fn ambiguous_colors_are_refused() {
        for c in [[0; 3], [255; 3], [128, 128, 128], [200, 10, 200], [250, 250, 240]] {
            assert!(!usable_for_search(c), "{c:?}");
        }
        assert!(usable_for_search([240, 130, 20]));
    }

    /// 對自己的行程做完整流程：找到全域變數、改寫、讀回。
    #[test]
    fn reads_and_writes_a_live_process() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COLOR: AtomicU32 = AtomicU32::new(0xFF_F0_82_14);
        let p = Process::open(std::process::id()).unwrap();
        assert!(p.alive() && p.stamp().len() > 9);
        let want = &COLOR as *const _ as usize - p.base;
        let hits = find(&p.globals(), [0xF0, 0x82, 0x14]);
        assert!(hits.contains(&Spot { offset: want, order: Order::Bgr }));
        assert!(p.write(p.base + want, &Order::Bgr.arrange([1, 2, 3])));
        assert_eq!(COLOR.load(Ordering::SeqCst), 0xFF_01_02_03);
    }
}
