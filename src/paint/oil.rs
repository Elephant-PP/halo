//! 油彩調色盤：筆刷經過時和盤面互相交換顏料，所以會拖出紋理、越攪越勻，顏料總量不變。
//! 筆毛是一束一束的，壓得重的刮出溝、壓得輕的留下稜；再打上斜光，就看得出厚度與筆觸。

use super::{bumps, cover, ease, encode, encode_fast, lay, noise, row, steer, whole, Area, Dab, Half, Paint, Point, Sheet, Trail, Undo};
use crate::color::Rgb;

/// 盤面顏料太厚時筆刷就放不下去
const THICK: f32 = 2.4;
/// 一份顏料堆多高、畫布織紋多高，單位是格
const PILE: f32 = 2.0;
const WEAVE: f32 = 0.75;
/// 影子最遠落到幾格外
const CAST: usize = 5;
/// 光從左上方來
const LIGHT: [f32; 3] = [-0.50, -0.58, 0.643];

/// 一束筆毛：留下的顏料偏厚（正）還是偏薄（負）、伸得多長、補充新顏料的快慢。
#[derive(Clone, Copy, Default)]
struct Hair {
    lean: f32,
    reach: f32,
    fresh: f32,
}

/// 筆頭橫向每格取幾束
const FINE: f32 = 4.0;
/// 調色刀走動時左右微晃，最多是半徑的幾分之幾；來回刮幾次才會勻
const SWAY: f32 = 0.4;
/// 收刀時最多往回鋪幾步
const TAIL: usize = 40;

#[derive(Clone, Default)]
pub struct Oil {
    sheet: Sheet<Dab>,
    undo: Undo<Half>,
    /// 畫布織紋的高低 0..1，與筆觸力道的緩慢起伏
    cloth: Vec<[f32; 2]>,
    /// 筆頭每一格帶著的顏料；調色刀只有一排，是刀刃的每一格
    brush: Vec<Dab>,
    /// 從筆頭一側到另一側的筆毛
    hairs: Vec<Hair>,
    r: i32,
    trail: Option<Trail>,
    /// 筆毛順著這個方向，還沒移動時為 `None`
    way: Option<Point>,
    /// 調色刀最近走過的位置、刀刃朝哪個方向伸、刀的中心落在刀刃第幾格
    path: Vec<(Point, Point, f32)>,
    /// 走了多遠；越遠筆上的顏料越少
    far: f32,
    strokes: u32,
    /// 筆壓得多輕：0 是壓到底，越接近 1 筆觸越細越薄
    pub light: f32,
    /// 上色時筆刷補充的顏料；攪拌時為 `None`
    supply: Option<Dab>,
    painted: bool,
    /// 上次取走之後變過的範圍
    dirty: Option<Area>,
}

/// 畫布的平織紋：經線與緯線輪流在上，粗細、高低都略有不同。
fn weave(x: f32, y: f32) -> f32 {
    const THREAD: f32 = 4.3;
    let bend = |seed| (bumps(x, y, 17.0, seed) - 0.5) * 3.4;
    let (a, b) = ((x + bend(21)) / THREAD, (y + bend(22)) / THREAD);
    let (i, j) = (whole(a), whole(b));
    let (u, v) = (a - i as f32 - 0.5, b - j as f32 - 0.5);
    let (across, along, id) = if (i + j) & 1 == 0 { (u, v, noise(i, 0, 23)) } else { (v, u, noise(j, 1, 23)) };
    let round = (1.0 - (across / (0.44 + 0.18 * id)).powi(2)).max(0.0).sqrt();
    // 每個交叉點高低不一，看起來才是布而不是網點
    let knot = 0.62 + 0.38 * noise(i, j, 25);
    (round * (1.0 - 1.7 * along * along) * knot + (noise(x as i32, y as i32, 24) - 0.5) * 0.14).clamp(0.0, 1.0)
}

impl Oil {
    pub fn size(&self) -> (usize, usize) {
        (self.sheet.w, self.sheet.h)
    }
    pub fn grow(&mut self, w: usize, h: usize) {
        if self.sheet.grow(w, h) {
            let (w, h) = self.size();
            self.cloth = lay(w, h, |x, y| [weave(x, y), 0.55 + 0.9 * bumps(x, y, 19.0, 26)]);
            self.all_dirty();
        }
    }
    /// 上次呼叫之後變過、需要重畫的範圍。
    pub fn take_dirty(&mut self) -> Option<Area> {
        self.dirty.take()
    }
    fn all_dirty(&mut self) {
        self.dirty = Some([0, 0, self.sheet.w, self.sheet.h]);
    }

    /// 排好這一筆的筆毛；每一筆都不一樣。
    fn bristle(&mut self) {
        let size = self.r as f32 + 0.5;
        let row = |t: f32, n: u32| row(t, self.strokes.wrapping_mul(8) + n);
        self.hairs = (0..=(size * 2.0 * FINE) as i32 + 1).map(|i| i as f32 / FINE - size).map(|u| {
            // 兩側擠出稜
            let rim = ease((u.abs() / size - 0.74) / 0.18);
            let grain = (row(u / 4.2, 0) * 0.5 + row(u / 2.0, 1) * 0.5 - 0.5) * 3.7;
            Hair {
                lean: grain * (1.0 - rim) + rim * 0.6,
                reach: size * (1.0 - 0.24 * row(u / 2.4, 2)),
                fresh: (0.10 + 2.2 * row(u / 2.8, 3).powi(2)).min(1.6),
            }
        }).collect();
    }

    /// 開始一筆。`paint` 為 `None` 時只攪拌，不加新顏料。
    pub fn press(&mut self, at: Point, radius: f32, paint: Option<&Paint>) {
        self.undo.begin(self.painted);
        self.r = (radius.round() as i32).clamp(1, 60);
        (self.way, self.far, self.supply) = (None, 0.0, paint.map(|p| p.oil));
        self.path.clear();
        self.painted |= paint.is_some();
        self.strokes = self.strokes.wrapping_add(1);
        self.trail = Some(Trail::new(at));
        let Some(p) = self.supply else {
            self.brush = vec![Dab::default(); (2 * self.middle() + 1) as usize];
            return;
        };
        self.brush = vec![p.times(0.9); (2 * self.r + 1).pow(2) as usize];
        self.bristle();
        // 先輕輕沾上；沒有移動就放開時，才留下一坨
        self.stamp(at, 0.3);
    }

    pub fn drag(&mut self, to: Point) {
        let gap = self.gap();
        if let Some(t) = &mut self.trail {
            let (from, stops) = (t.at, t.go(to, gap));
            self.follow(from, stops);
        }
    }

    /// 收筆。刀上的顏料全部留在收刀的地方，不會越攪越少；畫筆則在筆觸末端留下一道稜。
    pub fn release(&mut self) {
        let gap = self.gap();
        let Some(mut t) = self.trail.take() else { return };
        let from = t.at;
        let stops = t.finish(gap);
        self.follow(from, stops);
        let (r, thin) = (self.r as f32, 1.0 - 0.65 * self.light);
        match (self.supply, self.way) {
            (None, _) => self.wipe(),
            (_, None) => (0..7).for_each(|_| self.stamp(t.at, 0.35)),
            (_, Some((x, y))) => {
                let hairs = std::mem::take(&mut self.hairs);
                self.visit(t.at, |b, c, (i, j), _| {
                    let reach = hairs[(((y * i - x * j + r + 0.5) * FINE).max(0.0) as usize).min(hairs.len() - 1)].reach;
                    let rim = ((reach * thin - i.hypot(j)) / 2.0).clamp(0.0, 1.0);
                    b.give(c, 0.45 * rim * ease(((x * i + y * j) / r - 0.45) / 0.4));
                });
                self.hairs = hairs;
            }
        }
    }

    /// 每走幾格蓋一次印；筆刷大時可以疏一點。
    fn gap(&self) -> f32 {
        (self.r as f32 * 0.08).max(1.0)
    }

    fn follow(&mut self, mut from: Point, stops: Vec<Point>) {
        let gap = self.gap();
        // 筆刷越大，一格盤面被經過的次數越多，每次交換得少一點
        let one = (1.5 / self.r as f32).clamp(0.02, 0.4);
        let rate = 1.0 - (1.0 - one).powf(gap);
        for p in stops {
            let (dx, dy) = (p.0 - from.0, p.1 - from.1);
            let far = dx.hypot(dy);
            if far > 1e-3 {
                self.way = Some(steer(self.way, (dx / far, dy / far), gap, self.r as f32));
            }
            self.far += gap;
            match self.supply {
                Some(_) => self.stamp(p, rate),
                None => self.scrape(from, p),
            }
            from = p;
        }
    }

    /// 筆要從 `from` 動到 `to`：先存下這一帶原本的樣子，並記下需要重畫的範圍。
    fn mark(&mut self, from: Point, to: Point) {
        let (w, h) = self.size();
        let side = |v: f32, by: i32, max: usize| (v.round() as i32 + by).clamp(0, max as i32) as usize;
        let near = self.r + 1;
        let (l, t) = (side(from.0.min(to.0), -near, w), side(from.1.min(to.1), -near, h));
        let to = (from.0.max(to.0), from.1.max(to.1));
        let around = |by: i32| [l, t, side(to.0, by, w), side(to.1, by, h)];
        let b = around(near + 1);
        if b[0] < b[2] && b[1] < b[3] {
            let cells = &self.sheet.cells;
            self.undo.keep((w, h), b, |_| false, |i| Half::from(&cells[i]));
            // 明暗看鄰居的高低，影子往右下落，所以多畫幾格
            cover(&mut self.dirty, around(near + 1 + CAST as i32));
        }
    }

    /// 走過筆頭底下的每一格：筆上的顏料、盤面的顏料、離中心多遠、盤面第幾格。
    fn visit(&mut self, (x, y): Point, mut f: impl FnMut(&mut Dab, &mut Dab, Point, usize)) {
        self.mark((x, y), (x, y));
        let (cx, cy, r, n) = (x.round() as i32, y.round() as i32, self.r, 2 * self.r + 1);
        for j in -r..=r {
            for i in -r..=r {
                if let Some(c) = self.sheet.get(cx + i, cy + j) {
                    let off = ((cx + i) as f32 - x, (cy + j) as f32 - y);
                    f(&mut self.brush[((j + r) * n + i + r) as usize], &mut self.sheet.cells[c], off, c);
                }
            }
        }
    }

    fn stamp(&mut self, at: Point, rate: f32) {
        let (supply, way) = (self.supply, self.way);
        // 筆上的顏料越畫越少，最後變成乾筆，只帶著沾到的顏色走
        let gone = self.far / (self.r as f32 * 60.0 + 400.0);
        let left = 1.0 - 0.8 * ease((gone - 0.3) / 0.3) - 0.2 * ease((gone - 1.0) / 0.5);
        let refill = 1.0 - 0.9f32.powf(self.gap());
        let size = self.r as f32 + 0.5;
        let sharp = 1.0 / (size * 0.3).min(3.5);
        let (thin, rate) = (1.0 - 0.65 * self.light, rate * (1.0 - 0.4 * self.light));
        let (hairs, cloth) = (std::mem::take(&mut self.hairs), std::mem::take(&mut self.cloth));
        self.visit(at, |b, c, (i, j), cell| {
            let d = i.hypot(j);
            let [thread, sway] = cloth[cell];
            // 還沒移動時只是一坨中間高的顏料
            let Hair { lean, reach, fresh } = way.map_or(Hair { lean: 0.75 - 1.4 * (d / size).powi(2), reach: size, fresh: 1.0 }, |(x, y)| {
                let h = hairs[(((y * i - x * j + size) * FINE).max(0.0) as usize).min(hairs.len() - 1)];
                Hair { lean: (h.lean * sway).clamp(-0.72, 0.9), ..h }
            });
            let w = ((reach * thin - d) * sharp).min(1.0);
            if w <= 0.0 {
                return;
            }
            let (v, held) = (c.volume(), b.volume());
            if v + held > 0.0 {
                let room = (1.0 - (v + thread * 0.35) / (THICK * (1.0 + 0.3 * lean))).max(0.0);
                // 筆上顏料少的時候，只碰得到畫布凸起的地方
                let full = (held / 0.5).min(1.0);
                let touch = if way.is_none() { 1.0 } else { ((thread + 1.7 * full - 0.95 + lean * 0.25) / 0.25).clamp(0.0, 1.0) };
                let pick = c.times((rate * w * 0.5 * (1.0 - lean)).min(0.9));
                let put = b.times((rate * w * (1.0 + lean) * room * touch).min(1.0));
                c.add(&pick, -1.0);
                c.add(&put, 1.0);
                b.add(&put, -1.0);
                b.add(&pick, 1.0);
            }
            if let Some(p) = &supply {
                // 每束補到該有的份量；換成新顏料的快慢不同，沾到的顏色才會拖成一絲一絲
                let v = b.volume();
                let want = v + refill * (0.9 * left - v);
                let new = if v < 1e-3 { 1.0 } else { (refill * fresh).min(1.0) };
                b.scale(want * (1.0 - new) / v.max(1e-3));
                b.add(p, want * new);
            }
        });
        (self.hairs, self.cloth) = (hairs, cloth);
    }

    /// 刀刃正中央是第幾格；兩端多留幾格，左右晃動時才夠用。
    fn middle(&self) -> i32 {
        self.r + (self.r as f32 * SWAY).ceil() as i32 + 1
    }
    /// 刀刃有效的半長，與刀的中心現在落在第幾格。
    fn blade(&self) -> (f32, f32) {
        let sway = (bumps(self.far, self.strokes as f32 * 41.0, 26.0, 30) - 0.5) * 2.0 * SWAY * self.r as f32;
        ((self.r as f32 + 0.5) * (1.0 - 0.65 * self.light), self.middle() as f32 + sway)
    }

    /// 調色刀刮過一段：刀刃的每一格把經過的顏料收上來，留下平平的一層。
    /// 各帶各的顏色往前走，所以拖出一道道色絲；來回多刮幾次，色絲越來越細，最後就勻了。
    fn scrape(&mut self, from: Point, to: Point) {
        let Some((x, y)) = self.way else { return };
        // 從刀上次停下的地方接著刮，中間才不會漏掉；來回刮時刀不翻面，同一端的顏料一直在同一側
        let (from, was) = self.path.last().map_or((from, (-y, x)), |p| (p.0, p.1));
        let side = if was.1 * x - was.0 * y < 0.0 { -1.0 } else { 1.0 };
        let now = (-y * side, x * side);
        self.mark(from, to);
        // 刀刃每一格：留下的偏厚或偏薄、換掉多少原來的顏色、帶得住多少顏料。沿著刀刃變化快，沿著路徑變化慢。
        // 貼緊的地方把顏色帶得很遠，沒貼緊的地方留住原色，兩種交錯就是大理石紋
        let run = self.far;
        let lanes: Vec<_> = (0..self.brush.len()).map(|i| i as f32 + self.strokes as f32 * 41.0).map(|u| {
            let lean = (bumps(u, run * 0.06, 3.4, 27) * 0.7 + bumps(u, run * 0.06, 1.8, 28) * 0.3 - 0.5) * 2.4;
            let firm = ease((bumps(u, run * 0.045, 2.1, 29) - 0.36) / 0.22);
            (lean.clamp(-1.0, 1.0), 0.06 + 0.86 * firm, 2.0 + 16.0 * firm)
        }).collect();
        let (size, middle) = self.blade();
        if self.path.len() == TAIL {
            self.path.remove(0);
        }
        self.path.push((to, now, middle));
        // 轉彎時刀刃外側走得比較遠，每一小步都不能超過一格，才不會漏刮
        let turn = (now.0 - was.0).hypot(now.1 - was.1);
        let steps = (((to.0 - from.0).hypot(to.1 - from.1) + turn * size) / 0.7).ceil().max(1.0);
        for k in 1..=steps as i32 {
            let on = |a: Point, b: Point| (a.0 + (b.0 - a.0) * k as f32 / steps, a.1 + (b.1 - a.1) * k as f32 / steps);
            let (at, e) = (on(from, to), on(was, now));
            let len = e.0.hypot(e.1).max(0.1);
            let mut last = None;
            for u in (-(size * 2.0) as i32..=(size * 2.0) as i32).map(|u| u as f32 * 0.5) {
                let cell = self.sheet.get((at.0 + u * e.0 / len).round() as i32, (at.1 + u * e.1 / len).round() as i32);
                let Some(i) = cell.filter(|_| cell != last) else { continue };
                last = cell;
                let lane = ((u + middle).round().max(0.0) as usize).min(lanes.len() - 1);
                let (lean, swap, hold) = lanes[lane];
                let (b, c, thread) = (&mut self.brush[lane], &mut self.sheet.cells[i], self.cloth[i][0]);
                // 凹處填得多，刮過的面才會平；兩端擠出稜
                let rim = ease((u.abs() - size + 2.6) / 2.0);
                let film = (0.42 + 0.5 * self.light) * (1.0 + 0.4 * lean + 0.8 * rim) - 0.3 * (thread - 0.5);
                c.give(b, swap);
                let v = b.volume();
                if v < 1e-4 {
                    continue;
                }
                // 刀上快沒有顏料時，只掛在織紋凸起的地方
                let touch = ((thread + 2.2 * v.min(1.0) - 0.3) / 0.25).clamp(0.0, 1.0);
                let want = (v * 0.15).min(film) * touch + (v - hold).max(0.0) - c.volume();
                b.give(c, (want / v).clamp(0.0, 1.0));
            }
            // 刀上的顏料也會慢慢混開，並從壓得緊的地方擠到旁邊，留下溝和稜
            for i in 1..lanes.len() {
                let (a, b) = self.brush.split_at_mut(i);
                let (a, b, push) = (&mut a[i - 1], &mut b[0], (lanes[i].0 - lanes[i - 1].0) * 0.05);
                let (mut p, mut q) = (Dab::default(), Dab::default());
                a.give(&mut p, (0.015 + push).clamp(0.0, 0.1));
                b.give(&mut q, (0.015 - push).clamp(0.0, 0.1));
                a.add(&q, 1.0);
                b.add(&p, 1.0);
            }
        }
    }

    /// 收刀：刀上剩的顏料沿著剛才走過的路鋪回去，在停下的地方留下一道稜。
    fn wipe(&mut self) {
        let (size, (w, h)) = (self.blade().0, self.size());
        let path = std::mem::take(&mut self.path);
        // 畫到外面的部分會留在盤邊，所以那裡也要記下來
        let inside = |p: Point| (p.0.clamp(0.0, w as f32 - 1.0), p.1.clamp(0.0, h as f32 - 1.0));
        path.iter().for_each(|p| self.mark(inside(p.0), inside(p.0)));
        for (lane, mut b) in std::mem::take(&mut self.brush).into_iter().enumerate() {
            // 只剩一點點也要攤開，不然會留下一條細線
            let n = ((b.volume() / 0.45).ceil() as usize + 4).min(path.len());
            for (k, (at, e, middle)) in path.iter().rev().take(n).enumerate() {
                let u = (lane as f32 - middle).clamp(-size, size);
                let (i, j) = ((at.0 + u * e.0).round(), (at.1 + u * e.1).round());
                let c = j.clamp(0.0, h as f32 - 1.0) as usize * w + i.clamp(0.0, w as f32 - 1.0) as usize;
                b.give(&mut self.sheet.cells[c], 1.0 / (n - k) as f32);
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        self.trail = None;
        let (w, h) = self.size();
        let cells = &mut self.sheet.cells;
        let Some((area, painted)) = self.undo.pop((w, h), |i, c| cells[i] = c.into()) else { return false };
        self.painted = painted;
        if let Some([l, t, r, b]) = area {
            cover(&mut self.dirty, [l.saturating_sub(1), t.saturating_sub(1), (r + 1 + CAST).min(w), (b + 1 + CAST).min(h)]);
        }
        true
    }
    pub fn can_undo(&self) -> bool {
        self.undo.any()
    }
    pub fn clear(&mut self) {
        self.undo.begin(self.painted);
        let (all, cells) = ([0, 0, self.sheet.w, self.sheet.h], &self.sheet.cells);
        self.undo.keep(self.sheet.size(), all, |_| false, |i| Half::from(&cells[i]));
        self.all_dirty();
        self.sheet.cells.fill(Dab::default());
        self.painted = false;
    }
    /// 盤面上顏料的總量。
    #[cfg(test)]
    pub fn amount(&self) -> f32 {
        self.sheet.cells.iter().map(Dab::volume).sum()
    }
    pub fn is_empty(&self) -> bool {
        !self.painted
    }

    /// 這個位置的顏色，取周圍一小塊的平均；沒有顏料時為 `None`。
    pub fn pick(&self, (x, y): Point) -> Option<Rgb> {
        let mut sum = Dab::default();
        for (i, j) in (-1..=1).flat_map(|j| (-1..=1).map(move |i| (i, j))) {
            if let Some(c) = self.sheet.get(x as i32 + i, y as i32 + j) {
                sum.add(&self.sheet.cells[c], 1.0);
            }
        }
        (sum.volume() > 0.15).then(|| encode(sum.mass()))
    }

    /// 畫出一塊：顏料本色，加上斜光、反光與影子。平坦的地方就是顏料本來的顏色。
    pub fn draw(&self, [l, t, r, b]: Area, base: f32) -> Vec<Rgb> {
        let (w, h) = self.size();
        let (x0, y0) = (l.saturating_sub(CAST), t.saturating_sub(CAST));
        let (x1, y1) = ((r + 1).min(w), (b + 1).min(h));
        let wide = x1 - x0;
        // 顏料薄時順著畫布起伏，厚了就把織紋填平
        let high: Vec<f32> = (y0..y1).flat_map(|y| (x0..x1).map(move |x| y * w + x)).map(|i| {
            let v = self.sheet.cells[i].volume();
            v * PILE + self.cloth[i][0] * WEAVE * (1.0 - 0.9 * ease(v / 0.9))
        }).collect();
        let half = {
            let z = LIGHT[2] + 1.0;
            let n = (LIGHT[0] * LIGHT[0] + LIGHT[1] * LIGHT[1] + z * z).sqrt();
            [LIGHT[0] / n, LIGHT[1] / n, z / n]
        };
        let tight = |v: f32| {
            let v = v * v;
            let v = v * v;
            let v = v * v;
            let broad = v;
            let v = v * v;
            let v = v * v;
            (broad, v * v)
        };
        let flat = tight(half[2]);
        let mut out = Vec::with_capacity((r - l) * (b - t));
        for y in t..b {
            let row = (y - y0) * wide;
            let up = if y > y0 { row - wide } else { row };
            let down = if y + 1 < y1 { row + wide } else { row };
            for x in l..r {
                let i = x - x0;
                let (left, right) = (i.saturating_sub(1), (i + 1).min(wide - 1));
                let cell = &self.sheet.cells[y * w + x];
                let here = high[row + i];
                // 坡度，斜角的鄰居也算進來才不會有鋸齒
                let gx = (high[row + right] - high[row + left]) * 0.34 + (high[up + right] - high[up + left] + high[down + right] - high[down + left]) * 0.08;
                let gy = (high[down + i] - high[up + i]) * 0.34 + (high[down + left] - high[up + left] + high[down + right] - high[up + right]) * 0.08;
                let n = 1.0 / (1.0 + gx * gx + gy * gy).sqrt();
                let lit = ((LIGHT[2] - gx * LIGHT[0] - gy * LIGHT[1]) * n / LIGHT[2]).max(0.0);
                let shine = tight(((half[2] - gx * half[0] - gy * half[1]) * n).max(0.0));
                // 往光來的方向找，有沒有更高的東西擋住
                let mut hidden = 0.0f32;
                for k in 1..=CAST.min(i).min(y - y0) {
                    hidden = hidden.max(high[row + i - k * wide - k] - here - 0.62 * k as f32);
                }
                let light = (0.34 + 0.66 * lit) * (1.0 - 0.55 * ease(hidden / 1.1));
                let v = cell.volume();
                let gloss = (v / 0.5).min(1.0) * ((shine.0 - flat.0).max(0.0) * 0.08 + (shine.1 - flat.1).max(0.0) * 0.55);
                let color = if v < 1e-3 { [base; 3] } else { cell.oil(base) };
                out.push(encode_fast(color.map(|c| c.max(0.0) * light + gloss)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::from_rgb;

    const YELLOW: Rgb = [255, 216, 0];
    const BLUE: Rgb = [0, 80, 180];

    fn board() -> Oil {
        let mut o = Oil::default();
        o.grow(120, 80);
        o
    }
    fn stroke(o: &mut Oil, paint: Option<Rgb>, r: f32, path: &[(f32, f32)]) {
        o.press(path[0], r, paint.map(Paint::digital).as_ref());
        path[1..].iter().for_each(|p| o.drag(*p));
        o.release();
    }

    #[test]
    fn a_dab_keeps_its_exact_color() {
        let mut o = board();
        assert_eq!(o.pick((40.0, 40.0)), None);
        for c in [YELLOW, BLUE, [255; 3], [0; 3], [123, 45, 67]] {
            o.clear();
            stroke(&mut o, Some(c), 8.0, &[(40.0, 40.0)]);
            assert_eq!(o.pick((40.0, 40.0)), Some(c), "點一下就能吸到原色");
        }
        assert_eq!(o.pick((5.0, 5.0)), None);
    }

    #[test]
    fn stirring_turns_blue_and_yellow_into_an_even_green() {
        let mut o = board();
        stroke(&mut o, Some(YELLOW), 12.0, &[(45.0, 40.0)]);
        stroke(&mut o, Some(BLUE), 12.0, &[(65.0, 40.0)]);
        let before = o.amount();
        let circle: Vec<_> = (0..160).map(|i| {
            let a = i as f32 * 0.4;
            (55.0 + 12.0 * a.cos(), 40.0 + 10.0 * a.sin())
        }).collect();
        stroke(&mut o, None, 10.0, &circle);
        assert!((o.amount() - before).abs() < before * 1e-3, "攪拌不會讓顏料變多或變少");
        let spots: Vec<_> = [(48.0, 40.0), (55.0, 36.0), (62.0, 42.0)].iter().map(|p| from_rgb(o.pick(*p).unwrap())).collect();
        for c in &spots {
            assert!((115.0..190.0).contains(&c.h) && c.c > 0.05, "{c:?}");
            assert!((c.l - spots[0].l).abs() < 0.05, "要攪得均勻：{spots:?}");
        }
    }

    #[test]
    fn a_smear_drags_paint_along() {
        let mut o = board();
        stroke(&mut o, Some(BLUE), 8.0, &[(30.0, 40.0)]);
        assert_eq!(o.pick((52.0, 40.0)), None);
        stroke(&mut o, None, 7.0, &[(30.0, 40.0), (60.0, 40.0)]);
        assert!(o.pick((48.0, 40.0)).is_some());
        // 畫到外面不會出錯
        stroke(&mut o, Some(YELLOW), 30.0, &[(-10.0, -10.0), (200.0, 90.0)]);
    }

    #[test]
    fn undo_and_growing() {
        let mut o = board();
        assert!(!o.undo() && o.is_empty());
        stroke(&mut o, Some(BLUE), 8.0, &[(40.0, 40.0)]);
        assert!(matches!(o.take_dirty(), Some([0, 0, 120, 80])) && o.take_dirty().is_none());
        stroke(&mut o, None, 4.0, &[(60.0, 50.0), (70.0, 50.0)]);
        assert_eq!(o.take_dirty(), Some([55, 45, 81, 61]), "只重畫動到的地方");
        assert!(o.undo());
        o.grow(200, 60);
        assert_eq!(o.size(), (200, 80));
        assert_eq!(o.pick((40.0, 40.0)), Some(BLUE), "放大後內容留在原位");
        assert!(o.undo() && o.is_empty() && !o.can_undo());
        assert_eq!(o.size(), (200, 80), "撤銷不會把盤面變回小的");
    }

    #[test]
    fn undo_brings_back_exactly_what_was_there() {
        let mut o = board();
        let mut past = vec![];
        for i in 0..30 {
            past.push((o.sheet.cells.clone(), o.is_empty()));
            let at = |n: i32| (((i * 37 + n * 53) % 200 - 40) as f32, ((i * 29 + n * 41) % 140 - 30) as f32);
            let path: Vec<_> = (0..4).map(at).collect();
            match i % 7 {
                6 => o.clear(),
                n => stroke(&mut o, (n % 2 == 0).then_some(if n == 0 { BLUE } else { YELLOW }), 3.0 + 4.0 * n as f32, &path),
            }
            if i == 10 {
                o.grow(131, 90);
                past.clear();
            }
        }
        for n in 0..12 {
            let (cells, empty) = past.pop().unwrap();
            let before = o.draw([0, 0, 131, 90], 0.12);
            o.take_dirty();
            assert!(o.undo());
            assert!(o.sheet.cells.iter().zip(&cells).all(|(a, b)| a.0.iter().zip(&b.0).all(|(a, b)| (a - b).abs() <= b.abs() * 5e-4 + 1e-7)), "第 {n} 次撤銷");
            assert_eq!(o.is_empty(), empty);
            // 沒有列在重畫範圍裡的地方，看起來真的沒有變
            let [l, t, r, b] = o.take_dirty().unwrap_or_default();
            let same = |i: usize| (l..r).contains(&(i % 131)) && (t..b).contains(&(i / 131));
            assert!(before.iter().zip(o.draw([0, 0, 131, 90], 0.12)).enumerate().all(|(i, (a, b))| same(i) || *a == b));
        }
        assert!(!o.undo(), "只留最近十二筆");
    }

    /// 筆觸中段橫切面上每一格的厚度。
    fn section(o: &Oil, x: usize, y: std::ops::Range<usize>) -> Vec<f32> {
        y.map(|y| o.sheet.cells[y * o.sheet.w + x].volume()).collect()
    }
    fn spread(v: &[f32]) -> f32 {
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn bristles_leave_ridges_that_run_along_the_stroke() {
        let mut o = Oil::default();
        o.grow(200, 80);
        stroke(&mut o, Some(BLUE), 14.0, &[(20.0, 40.0), (180.0, 40.0)]);
        let across = spread(&section(&o, 100, 30..51));
        let along: f32 = (30..51).map(|y| spread(&o.sheet.cells[y * 200 + 80..y * 200 + 120].iter().map(Dab::volume).collect::<Vec<_>>())).sum::<f32>() / 21.0;
        assert!(across > 0.12 && across > along * 1.5, "橫切面起伏 {across}，順著筆觸 {along}");
        assert!(section(&o, 100, 30..51).iter().all(|v| *v > 0.1), "蘸飽顏料時蓋得住底");
    }

    #[test]
    fn a_long_stroke_runs_dry_and_only_catches_the_weave() {
        let mut o = Oil::default();
        o.grow(1200, 60);
        stroke(&mut o, Some(BLUE), 10.0, &[(20.0, 30.0), (1180.0, 30.0)]);
        let bare = |x: usize| (x..x + 60).flat_map(|x| section(&o, x, 25..36)).filter(|v| *v < 0.05).count() as f32 / 660.0;
        assert_eq!(bare(100), 0.0);
        assert!((0.15..0.95).contains(&bare(900)), "乾筆要有飛白，也不能完全沒有顏色：{}", bare(900));
    }

    #[test]
    fn pressing_lightly_makes_a_thinner_line() {
        let width = |light: f32| {
            let mut o = Oil::default();
            o.grow(200, 80);
            o.light = light;
            stroke(&mut o, Some(BLUE), 20.0, &[(20.0, 40.0), (180.0, 40.0)]);
            section(&o, 100, 0..80).iter().filter(|v| **v > 0.1).count()
        };
        assert!(width(0.0) > 32 && width(0.8) < 24, "{} {}", width(0.0), width(0.8));
    }

    #[test]
    fn light_never_changes_the_color_of_flat_paint() {
        let mut o = board();
        for c in [YELLOW, BLUE, [200, 40, 40]] {
            o.sheet.cells.fill(Paint::digital(c).oil.times(1.2));
            for px in o.draw([20, 20, 100, 60], 0.12) {
                // 殘留一點織紋的明暗，肉眼看不出來；用線性光比較，暗部才不會放大差異
                let lin = |v: u8| crate::color::to_linear(v as f64 / 255.0);
                assert!(px.iter().zip(c).all(|(a, b)| (lin(*a) - lin(b)).abs() < 0.03), "{px:?} {c:?}");
            }
        }
    }

    #[test]
    fn the_knife_marbles_first_and_blends_later() {
        // 回傳攪拌範圍內，左右相鄰幾格之間色相的平均差異
        let streaks = |turns: usize| {
            let mut o = board();
            stroke(&mut o, Some(YELLOW), 14.0, &[(46.0, 40.0)]);
            stroke(&mut o, Some(BLUE), 14.0, &[(70.0, 42.0)]);
            let ring: Vec<_> = (0..turns * 14).map(|i| i as f32 * 0.45).map(|a| (58.0 + 13.0 * a.cos(), 41.0 + 10.0 * a.sin())).collect();
            stroke(&mut o, None, 14.0, &ring);
            let hue = |x: i32, y: i32| from_rgb(o.pick((x as f32, y as f32)).unwrap()).h;
            (30..52).map(|y| (hue(48, y) - hue(48, y + 3)).abs()).sum::<f64>() / 22.0
        };
        let (marbled, even) = (streaks(3), streaks(14));
        assert!(marbled > 5.0 && even < marbled * 0.3, "先有一道道色絲，攪久了才勻：{marbled} {even}");
    }

    #[test]
    fn scraping_leaves_no_gaps_and_keeps_all_the_paint() {
        let mut o = Oil::default();
        o.grow(200, 120);
        stroke(&mut o, Some(BLUE), 40.0, &[(60.0, 60.0), (150.0, 60.0)]);
        let before = o.amount();
        // 大刀每一步隔好幾格，加上轉彎與中途停頓
        stroke(&mut o, None, 30.0, &[(60.0, 50.0), (75.0, 52.0), (76.0, 52.0), (110.0, 70.0), (140.0, 60.0), (120.0, 45.0)]);
        assert!((o.amount() - before).abs() < before * 1e-3);
        let bare = (35..85).flat_map(|y| (70..130).map(move |x| y * 200 + x)).filter(|i| o.sheet.cells[*i].volume() < 0.08).count();
        assert!(bare < 30, "刮過的地方不該漏掉整行：{bare}");
    }

    /// 用最大的筆快速揮過整個盤面，量每一段要多久。
    #[test]
    #[ignore]
    fn speed() {
        let mut o = Oil::default();
        o.grow(544, 320);
        for r in [10.0, 20.0, 39.0] {
            let t = std::time::Instant::now();
            o.press((60.0, 60.0), r, Some(&Paint::digital(BLUE)));
            let press = t.elapsed();
            let t = std::time::Instant::now();
            (0..40).for_each(|i| o.drag((if i % 2 == 0 { 480.0 } else { 60.0 }, 60.0 + 5.0 * i as f32)));
            let drag = t.elapsed() / 168;
            o.release();
            o.take_dirty();
            println!("半徑 {r}：下筆 {press:.1?}，每移動 100 格 {drag:.2?}");
        }
        let t = std::time::Instant::now();
        for _ in 0..20 { std::hint::black_box(o.draw([100, 100, 200, 200], 0.12)); }
        println!("重畫 100×100 格 {:.2?}", t.elapsed() / 20);
    }

    #[test]
    fn redrawing_only_what_changed_gives_the_same_picture() {
        let mut o = board();
        let (w, h) = o.size();
        o.take_dirty();
        let mut seen = o.draw([0, 0, w, h], 0.12);
        for (paint, r, path) in [(Some(BLUE), 9.0, [(20.0, 20.0), (90.0, 30.0)]), (Some(YELLOW), 6.0, [(60.0, 10.0), (50.0, 70.0)]), (None, 8.0, [(30.0, 30.0), (80.0, 50.0)])] {
            stroke(&mut o, paint, r, &path);
            let a @ [l, t, r, b] = o.take_dirty().unwrap();
            for (i, c) in o.draw(a, 0.12).into_iter().enumerate() {
                seen[(t + i / (r - l)) * w + l + i % (r - l)] = c;
            }
            assert!(b <= h && seen == o.draw([0, 0, w, h], 0.12), "影子與明暗也要在重畫的範圍內");
        }
    }
}
