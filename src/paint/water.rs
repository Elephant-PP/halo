//! 水彩紙：水從高處往低處流、帶著顏料走，邊乾邊沉澱。
//! 邊緣乾得快，水會往外補，顏料就積在邊上；乾了之後再畫是疊色，不會混開。

use super::{bumps, cover, ease, encode, lay, least, most, row, slot, steer, Area, Dab, Half, Paint, Sheet, Undo, GAMMA, GRAIN, PAPER, S, VOL};
use crate::color::Rgb;
use eframe::egui::Color32;

/// 比這更淺就算乾了
const DRY: f32 = 0.012;
/// 水面張力：積得不夠深就不會漫到乾的紙上
const HOLD: f32 = 0.55;
const FLOW: f32 = 0.18;
const SPREAD: f32 = 0.075;
const EVAPORATE: f32 = 0.0011;
/// 往邊緣補水的速度，決定乾掉後的邊線有多明顯
const RIM: f32 = 0.30;
/// 離邊緣幾格以內算「靠邊」
const REACH: usize = 5;
/// 取平均時一共看幾格
const WIDTH: usize = 2 * REACH + 1;
/// 緊貼著筆直水邊的乾格，附近有多少是濕的
const EVEN: f32 = REACH as f32 / WIDTH as f32;

/// 棉漿紙略帶暖色
const WARM: [f32; 3] = [PAPER, PAPER * 0.994, PAPER * 0.978];

/// 冷壓紙表面的高低 0..1
fn tooth(x: f32, y: f32) -> f32 {
    let h = bumps(x, y, 3.7, 11) * 0.48 + bumps(x + 31.0, y, 1.9, 12) * 0.34 + bumps(x, y + 17.0, 1.0, 13) * 0.18;
    ((h - 0.5) * 1.7 + 0.5).clamp(0.0, 1.0)
}

/// 乾筆掃過時碰得到多少：越高越先沾到。比紙的起伏細碎，才像顆粒而不是碎片
fn crest(x: f32, y: f32) -> f32 {
    let h = bumps(x, y, 3.7, 11) * 0.2 + bumps(x + 31.0, y, 1.9, 12) * 0.45 + bumps(x, y + 17.0, 1.0, 13) * 0.35;
    ((h - 0.5) * 2.0 + 0.5).clamp(0.0, 1.0)
}

/// 一個像素的紙。
#[derive(Clone, Copy, Default)]
struct Tooth {
    /// 顏色取自這一格與右、下、右下三格，`u`、`v` 是比例；位置略微錯開，水邊才不會是一格一格的
    cell: u32,
    u: f32,
    v: f32,
    /// 高低、斜光、最細的凹點
    high: f32,
    slope: f32,
    speck: f32,
}

/// 一格看起來的樣子：三個通道是顏料對紙色的對數比例，再來是顆粒感、濕度、水面高低。
#[derive(Clone, Copy, Default)]
#[repr(align(16))]
struct Look([f32; 8]);

/// 一排格子之間的邊：往前一格送出幾成顏料、從前一格收回幾成，以及流過多少水。
#[derive(Clone, Default)]
struct Edges {
    out: Vec<f32>,
    back: Vec<f32>,
    flux: Vec<f32>,
}

/// 邊的其中一側：水、紙的高低、附近有多少是濕的。
struct Side<'a> {
    water: &'a [f32],
    paper: &'a [f32],
    inside: &'a [f32],
}

impl Edges {
    fn reset(&mut self, n: usize) {
        for v in [&mut self.out, &mut self.back, &mut self.flux] {
            v.clear();
            v.resize(n, 0.0);
        }
    }

    /// 水位差（含紙的起伏）推著水走，靠邊的往外補水，顏料另外會自己擴散。
    /// 沒有分支，編譯器才能一次算好幾個；結果從第 `at` 個開始放。
    fn fill(&mut self, at: usize, a: Side, c: Side, fibre: &[f32]) {
        let n = fibre.len();
        let (out, back, flux) = (&mut self.out[at..][..n], &mut self.back[at..][..n], &mut self.flux[at..][..n]);
        let (wa, pa, ia) = (&a.water[..n], &a.paper[..n], &a.inside[..n]);
        let (wc, pc, ic) = (&c.water[..n], &c.paper[..n], &c.inside[..n]);
        let pick = |yes: bool, a: f32, b: f32| if yes { a } else { b };
        for x in 0..n {
            let (a, c) = (wa[x], wc[x]);
            let push = FLOW * (a + pa[x] * 0.15 - c - pc[x] * 0.15);
            let on = push > 0.0;
            let (from, to) = (pick(on, a, c), pick(on, c, a));
            // 水淺時被紙吸住，流得慢，水花的前緣才不會散開
            let deep = pick(from < 0.5, from / 0.5, 1.0);
            let push = push * (deep * deep) * (0.55 + 0.45 * fibre[x]);
            // 凹進去的地方先補滿、凸出來的地方難再往前，邊緣才會圓順；
            // 水太淺就漫不過紙面，乾筆的飛白才留得住
            let hold = HOLD * (1.0 + 3.5 * (EVEN - pick(on, ic[x], ia[x])) + 0.35 * (pick(on, pc[x], pa[x]) - 0.5));
            let hold = pick(hold > 0.17, hold, 0.17);
            let blocked = (from <= DRY) | ((to <= DRY) & (from < hold));
            let fall = push.abs() / from;
            let fall = pick(blocked, 0.0, pick(fall < 0.2, fall, 0.2));
            let (go, come) = (pick(on, fall, 0.0), pick(on, 0.0, fall));
            flux[x] = go * a - come * c;
            // 以下只搬顏料：自己擴散，以及被補往水邊的細流帶到邊緣
            let both = (a > DRY) & (c > DRY);
            let mix = SPREAD * pick(a < c, a, c) * fibre[x];
            let rim = RIM * (ia[x] - ic[x]);
            out[x] = go + pick(both, mix / a + pick(rim > 0.0, rim, 0.0), 0.0);
            back[x] = come + pick(both, mix / c + pick(-rim > 0.0, -rim, 0.0), 0.0);
        }
    }
}

/// 往四周多算幾格，不超出整張紙。
fn widen((w, h): (usize, usize), [l, t, r, b]: Area, by: usize) -> Area {
    [l.saturating_sub(by), t.saturating_sub(by), (r + by).min(w), (b + by).min(h)]
}

/// 一趟最多疊幾步；每隔這麼多步重新量一次水邊。
const DEEP: usize = 4;

/// 往下逐排推算時，上一排留下來的東西。
#[derive(Clone, Default)]
struct Rows {
    /// 上一排原本的顏料，錯開一格放
    above: Vec<Dab>,
    up: Edges,
    right: Edges,
    down: Edges,
    /// 這一排每格的水變了多少
    change: Vec<f32>,
}

#[derive(Clone, Default)]
pub struct Water {
    water: Sheet<f32>,
    /// 還浮在水裡的顏料，與已經沉到紙上的
    wash: Sheet<Dab>,
    stain: Sheet<Dab>,
    undo: Undo<(f32, Half, Half)>,
    rows: [Rows; DEEP],
    /// 附近有多少是濕的；越小越靠近邊緣。算的時候先算左右，再算上下
    inside: Vec<f32>,
    across: Vec<f32>,
    /// 紙的高低、乾筆碰得到的程度、筆觸邊緣的不規則、紙纖維帶水的快慢
    paper: Vec<f32>,
    crest: Vec<f32>,
    rough: Vec<f32>,
    fibre: Vec<f32>,
    /// 這一筆在每格已經放了多少，重複經過不會越來越濃
    laid: Vec<f32>,
    r: f32,
    at: Option<(f32, f32)>,
    /// 筆毛順著這個方向；每一筆的筆毛分布都不同
    way: Option<(f32, f32)>,
    strokes: u32,
    load: Option<Dab>,
    amount: f32,
    /// 這一筆走了多遠；越遠筆上的水和顏料越少
    far: f32,
    wetness: f32,
    /// 筆壓得多輕：0 是壓到底，越接近 1 筆觸越細
    pub light: f32,
    painted: bool,
    /// 有水的範圍
    wet: Option<Area>,
    clock: usize,
    /// 筆動過、還沒更新外觀的範圍；水流動的部分在推進時就更新了
    brushed: Option<Area>,
    zoom: f32,
    tooth: Vec<Tooth>,
    look: Vec<Look>,
    /// 上次算顏色時的顏料：藍、綠、紅三個波段的吸收，與散射；沒變就不用重算
    seen: Vec<[f32; 4]>,
    /// 每一排看起來變了的那一段
    spans: Vec<Option<(usize, usize)>>,
    screen: Vec<Color32>,
}

impl Water {
    pub fn size(&self) -> (usize, usize) {
        self.water.size()
    }

    pub fn grow(&mut self, w: usize, h: usize) {
        if !self.water.grow(w.max(2), h.max(2)) {
            return;
        }
        let (w, h) = self.size();
        self.wash.grow(w, h);
        self.stain.grow(w, h);
        for v in [&mut self.laid, &mut self.across, &mut self.inside] {
            *v = vec![0.0; w * h];
        }
        self.seen = vec![[0.0; 4]; w * h];
        self.paper = lay(w, h, tooth);
        self.crest = lay(w, h, crest);
        self.fibre = lay(w, h, |x, y| 0.3 + 1.4 * ease((bumps(x, y, 3.4, 16) - 0.3) / 0.4));
        self.rough = lay(w, h, |x, y| (bumps(x, y, 13.0, 14) - 0.5) * 3.0 + (bumps(x, y, 5.0, 15) - 0.5) * 0.7);
        self.look = vec![Look::default(); w * h];
        self.tooth.clear();
        self.repaint();
        self.remeasure();
    }

    /// 開始一筆。`paint` 為 `None` 時是清水；`wet` 是水量 0..1，越多越淡、流得越遠。
    pub fn press(&mut self, at: (f32, f32), radius: f32, paint: Option<&Paint>, wet: f32) {
        self.undo.begin(self.painted);
        self.laid.fill(0.0);
        self.r = radius.clamp(1.0, 60.0);
        self.load = paint.map(|p| p.water.times(1.15 * (1.0 - wet).powf(1.6) + 0.05));
        self.amount = if paint.is_some() { 0.45 + 0.75 * wet } else { 1.5 };
        self.painted |= paint.is_some();
        (self.far, self.wetness) = (0.0, if paint.is_some() { wet } else { 1.0 });
        (self.at, self.way, self.strokes) = (Some(at), None, self.strokes.wrapping_add(1));
        self.stamp(at);
    }

    pub fn drag(&mut self, to: (f32, f32)) {
        let Some(from) = self.at else { return };
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let far = dx.hypot(dy);
        let steps = (far / (self.r * 0.2).max(1.0)).ceil().min(4000.0);
        for i in 1..=steps as i32 {
            let t = i as f32 / steps;
            self.far += far / steps;
            self.way = Some(steer(self.way, (dx / far, dy / far), far / steps, self.r));
            self.stamp((from.0 + dx * t, from.1 + dy * t));
        }
        self.at = Some(to);
    }

    pub fn release(&mut self) {
        self.at = None;
    }

    fn stamp(&mut self, (x, y): (f32, f32)) {
        let r = self.r * (1.0 - 0.65 * self.light);
        let reach = r.ceil() as i32 + 2;
        let (w, h) = self.size();
        let clip = |v: f32, max: usize| {
            let v = v.round() as i32;
            ((v - reach).clamp(0, max as i32) as usize, (v + reach + 1).clamp(0, max as i32) as usize)
        };
        let ((l, right), (t, bottom)) = (clip(x, w), clip(y, h));
        if l >= right || t >= bottom {
            return;
        }
        self.keep([l, t, right, bottom], None);
        // 筆上的水越畫越少；快乾的時候只掃得到紙面凸起的地方，留下飛白
        let left = 1.0 - 0.6 * ease(self.far / (self.r * 50.0 + 200.0) - 0.25);
        let dry = ((0.36 - self.wetness * left) / 0.36).clamp(0.0, 1.0);
        let bar = dry * 0.72 - 0.12;
        let (wx, wy) = self.way.unwrap_or_default();
        let rough = (r / 8.0).min(1.0);
        let mut touched = None;
        for py in t..bottom {
            for px in l..right {
                let c = py * w + px;
                let (dx, dy) = (px as f32 - x, py as f32 - y);
                let d = (dx * dx + dy * dy).sqrt() + self.rough[c] * rough;
                // 最多就放這麼多；筆觸重疊的地方大多已經放夠了，不用往下算
                let top = (r - d + 0.5).clamp(0.0, 1.0);
                if top <= self.laid[c] {
                    continue;
                }
                // 筆的邊緣壓得輕，飛白先從兩側出現；筆毛乾了會分成一束一束，順著筆觸拖出條紋
                let u = dx * wy - dy * wx;
                let bunch = row(u / 2.6, self.strokes * 4 + 1) * 0.6 + row(u / 1.3, self.strokes * 4 + 2) * 0.4;
                let edge = bar + dry * (0.35 * (d / r - 0.55) + 1.1 * (0.5 - bunch));
                // 沾到的地方顏料是濃的，只有邊緣一點點淡
                let miss = 1.0 - ((self.crest[c] - edge) / (0.05 + 0.15 * dry)).clamp(0.0, 1.0);
                let want = top * (1.0 - miss.powi(3));
                let more = want - self.laid[c];
                if more <= 0.0 {
                    continue;
                }
                self.laid[c] = want;
                let damp = self.water.cells[c] > DRY;
                self.water.cells[c] = (self.water.cells[c] + self.amount * left * (1.0 - 0.8 * dry) * more).min(1.8);
                if let Some(p) = &self.load {
                    self.wash.cells[c].add(p, more * left);
                }
                // 筆刷帶起一部分已經乾掉的顏料，清水比較能洗開
                let lift = more * match self.load {
                    Some(_) => 0.08,
                    // 還沒乾透的一沖就散，乾掉的要多洗幾次
                    None if damp => 0.92,
                    None => 0.45,
                };
                self.stain.cells[c].give(&mut self.wash.cells[c], lift);
                cover(&mut touched, [px, py, px + 1, py + 1]);
            }
        }
        self.clock = 0;
        if let Some(b) = touched {
            cover(&mut self.wet, b);
            cover(&mut self.brushed, b);
        }
    }

    pub fn is_wet(&self) -> bool {
        self.wet.is_some()
    }

    fn widen(&self, area: Area, by: usize) -> Area {
        widen(self.size(), area, by)
    }

    /// 這個範圍要變了，先替上一筆的撤銷存下來。`flow` 是水接下來能流幾格，更遠的地方不會變。
    fn keep(&mut self, area: Area, flow: Option<usize>) {
        let (w, h) = self.size();
        let (water, wash, stain) = (&self.water.cells, &self.wash.cells, &self.stain.cells);
        let still = |tile: Area| flow.is_some_and(|by| {
            let [l, t, r, b] = widen((w, h), tile, by);
            (t..b).all(|y| water[y * w..][l..r].iter().all(|v| *v <= DRY))
        });
        self.undo.keep((w, h), area, still, |i| (water[i], Half::from(&wash[i]), Half::from(&stain[i])));
    }

    /// 往前推進 `n` 小步；回傳是否還是濕的。
    pub fn run(&mut self, mut n: usize) -> bool {
        while let Some(area) = self.wet.filter(|_| n > 0) {
            if self.clock % DEEP == 0 {
                self.find_rim(self.widen(area, 2));
            }
            let now = n.min(DEEP - self.clock % DEEP);
            (n, self.clock) = (n - now, self.clock + now);
            let area = self.widen(area, now);
            self.keep(area, Some(now));
            self.sweep(area, now, n == 0);
        }
        self.wet.is_some()
    }

    /// 一趟往下掃，疊著推進 `steps` 步：前一步算到下一排，這一步就能跟著算這一排。
    /// 整面顏料很大，時間多半花在搬動記憶體；疊著算結果完全一樣，記憶體卻只要繞一圈。
    /// `show` 為真時，最後順便更新每格看起來的樣子。
    fn sweep(&mut self, area @ [l, t, r, b]: Area, steps: usize, show: bool) {
        let mut rows = std::mem::take(&mut self.rows);
        for row in &mut rows[..steps] {
            row.above.clear();
            row.above.resize(r - l + 1, Dab::default());
            row.up.reset(r - l + 1);
        }
        self.wet = None;
        for y in t..b + steps - 1 {
            for (late, row) in rows[..steps].iter_mut().enumerate() {
                let Some(y) = y.checked_sub(late).filter(|y| (t..b).contains(y)) else { continue };
                let wet = self.flow(y, area, row);
                if late + 1 < steps {
                    continue;
                }
                if let Some((from, to)) = wet {
                    cover(&mut self.wet, [from, y, to, y + 1]);
                }
                if show {
                    self.see(y, l, r);
                }
            }
        }
        self.rows = rows;
    }

    /// 每格附近有多少是濕的。紙的外緣不算水邊，所以取樣時停在邊界上。
    fn find_rim(&mut self, [l, t, r, b]: Area) {
        let (w, h) = self.size();
        for y in t.saturating_sub(REACH)..(b + REACH).min(h) {
            let (water, across) = (&self.water.cells[y * w..][..w], &mut self.across[y * w..][..w]);
            // 位置已經往前挪了 REACH，不會變成負數
            let wet = |x: usize| (water[x.saturating_sub(REACH).min(w - 1)] > DRY) as u8 as f32;
            let mut sum: f32 = (l..l + WIDTH).map(wet).sum();
            for x in l..r {
                across[x] = sum / WIDTH as f32;
                sum += wet(x + WIDTH) - wet(x);
            }
        }
        let line = |y: usize| &self.across[y.saturating_sub(REACH).min(h - 1) * w..][l..r];
        let mut sums = vec![0.0f32; r - l];
        for y in t..t + WIDTH {
            sums.iter_mut().zip(line(y)).for_each(|(s, v)| *s += v);
        }
        for y in t..b {
            let inside = &mut self.inside[y * w..][l..r];
            for (((s, v), come), gone) in sums.iter_mut().zip(inside).zip(line(y + WIDTH)).zip(line(y)) {
                *v = *s / WIDTH as f32;
                *s += come - gone;
            }
        }
    }

    /// 推進一排：水帶著顏料流動，接著蒸發與沉澱。越淺沉得越快，紙的凹處留住較多顏料，乾了就全部留下。
    /// 直接改在原地，上一排原本的樣子留在 `rows`；回傳這一排還濕著的那一段。
    fn flow(&mut self, y: usize, [l, _, r, b]: Area, Rows { above, up, right, down, change }: &mut Rows) -> Option<(usize, usize)> {
        const NONE: Dab = Dab([0.0; 24]);
        let (w, n, at) = (self.water.w, r - l, y * self.water.w + l);
        let side = |i: usize| Side { water: &self.water.cells[i..], paper: &self.paper[i..], inside: &self.inside[i..] };
        right.reset(n + 1);
        right.fill(1, side(at), side(at + 1), &self.fibre[at..at + n - 1]);
        down.reset(n + 1);
        if y + 1 < b {
            down.fill(0, side(at), side(at + w), &self.fibre[at..at + n]);
        }
        change.resize(n, 0.0);
        for x in 0..n {
            change[x] = up.flux[x] + right.flux[x] - right.flux[x + 1] - down.flux[x];
        }
        let (here, below) = self.wash.cells[at..].split_at_mut(n);
        let below = if y + 1 < b { &below[w - n..][..n] } else { &[] };
        let (water, stain) = (&mut self.water.cells[at..][..n], &mut self.stain.cells[at..][..n]);
        let (paper, inside) = (&self.paper[at..][..n], &self.inside[at..][..n]);
        let mut wet: Option<(usize, usize)> = None;
        for x in 0..n {
            let rise = change[x];
            // 乾的格子沒有浮著的顏料，也沒有水流過
            if water[x] <= DRY && rise == 0.0 {
                continue;
            }
            let depth = most(water[x] + rise, 0.0);
            let own = here[x];
            let keep = most(1.0 - right.out[x + 1] - down.out[x] - right.back[x] - up.back[x], 0.0);
            let (east, south) = (here.get(x + 1).unwrap_or(&NONE), below.get(x).unwrap_or(&NONE));
            // 左邊那格剛算完，原本的樣子已經放進 `above`
            let (west, north) = (&above[x], &above[x + 1]);
            let from = [right.back[x + 1], down.back[x], right.out[x], up.out[x]];
            let mut d = NONE;
            for i in 0..24 {
                d.0[i] = own.0[i] * keep + east.0[i] * from[0] + south.0[i] * from[1] + west.0[i] * from[2] + north.0[i] * from[3];
            }
            above[x + 1] = own;
            let stain = &mut stain[x];
            if depth <= DRY {
                water[x] = 0.0;
                stain.add(&d, 1.0);
                here[x] = NONE;
                continue;
            }
            // 水漫進還沒乾透的地方，會把剛沉下去的顏料再帶走；停下來的地方就是水花的邊
            if rise > 0.0045 && depth - rise > DRY {
                stain.give(&mut d, least((rise - 0.0045) * 14.0, 0.8));
            }
            water[x] = depth - EVAPORATE * (1.0 + 1.0 * (1.0 - inside[x]));
            d.give(stain, least(0.0016 * (1.4 - 0.8 * paper[x]) / most(depth, 0.08), 1.0));
            here[x] = d;
            wet = Some((wet.map_or(l + x, |s| s.0), l + x + 1));
        }
        std::mem::swap(up, down);
        wet
    }

    /// 立刻吹乾：顏料全部留在原地。
    pub fn dry(&mut self) {
        let (w, h) = self.size();
        let water = &self.water.cells;
        let dry = |[l, t, r, b]: Area| (t..b).all(|y| water[y * w..][l..r].iter().all(|v| *v <= 0.0));
        let (wash, stain) = (&self.wash.cells, &self.stain.cells);
        self.undo.keep((w, h), [0, 0, w, h], dry, |i| (water[i], Half::from(&wash[i]), Half::from(&stain[i])));
        for ((w, p), s) in self.water.cells.iter_mut().zip(&mut self.wash.cells).zip(&mut self.stain.cells) {
            if *w > 0.0 {
                *w = 0.0;
                p.give(s, 1.0);
            }
        }
        self.wet = None;
        self.brushed = Some([0, 0, w, h]);
    }

    fn remeasure(&mut self) {
        let w = self.water.w;
        (self.wet, self.clock) = (None, 0);
        for (i, v) in self.water.cells.iter().enumerate() {
            if *v > DRY {
                cover(&mut self.wet, [i % w, i / w, i % w + 1, i / w + 1]);
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        self.at = None;
        let size = self.size();
        let (water, wash, stain) = (&mut self.water.cells, &mut self.wash.cells, &mut self.stain.cells);
        let back = self.undo.pop(size, |i, (w, p, s)| (water[i], wash[i], stain[i]) = (w, p.into(), s.into()));
        let Some((area, painted)) = back else { return false };
        self.painted = painted;
        self.remeasure();
        if let Some(b) = area {
            cover(&mut self.brushed, b);
        }
        true
    }
    pub fn can_undo(&self) -> bool {
        self.undo.any()
    }
    pub fn clear(&mut self) {
        let (w, h) = self.size();
        self.undo.begin(self.painted);
        self.keep([0, 0, w, h], None);
        self.water.cells.fill(0.0);
        self.wash.cells.fill(Dab::default());
        self.stain.cells.fill(Dab::default());
        (self.wet, self.painted) = (None, false);
        self.brushed = Some([0, 0, w, h]);
    }
    pub fn is_empty(&self) -> bool {
        !self.painted
    }

    fn total(&self, i: usize) -> Dab {
        let mut d = self.wash.cells[i];
        d.add(&self.stain.cells[i], 1.0);
        d
    }

    /// 這個位置的顏色；沒畫過的地方為 `None`。
    pub fn pick(&self, (x, y): (f32, f32)) -> Option<Rgb> {
        let (mut sum, mut n) = (Dab::default(), 0.0);
        for (i, j) in (-1..=1).flat_map(|j| (-1..=1).map(move |i| (i, j))) {
            if let Some(d) = self.water.get(x as i32 + i, y as i32 + j).map(|c| self.total(c)) {
                // 顏料多的格子算得多，飛白與半遮的邊緣才不會把顏色沖淡
                sum.add(&d, d.volume());
                n += d.volume();
            }
        }
        (n > 0.02).then(|| encode(sum.times(1.0 / n).water(PAPER)))
    }

    /// 一格畫成幾個像素。計算用的格子不變，紙紋與顆粒畫得比格子細。
    pub fn zoom(&mut self, zoom: f32) {
        if self.zoom == zoom && !self.tooth.is_empty() {
            return;
        }
        self.zoom = zoom;
        let ((w, h), (pw, ph)) = (self.size(), self.pixels());
        self.tooth = lay(pw, ph, |px, py| {
            let (x, y) = (px / zoom, py / zoom);
            let high = tooth(x, y);
            let stray = |seed| (bumps(x, y, 2.6, seed) - 0.5) * 1.1;
            let split = |v: f32, max: usize| {
                let v = v.clamp(0.0, (max - 1) as f32);
                let i = (v as usize).min(max - 2);
                (i, v - i as f32)
            };
            let (i, u) = split((px + 0.5) / zoom - 0.5 + stray(19), w);
            let (j, v) = split((py + 0.5) / zoom - 0.5 + stray(20), h);
            Tooth {
                cell: (j * w + i) as u32,
                u,
                v,
                high: high - 0.5,
                // 光從左上來，朝光的坡亮、背光的坡暗
                slope: tooth(x + 0.45, y + 0.45) - high,
                speck: bumps(x, y, 0.95, 17) * 0.6 + bumps(x + 9.0, y, 1.7, 18) * 0.4 - 0.5,
            }
        });
        self.screen = vec![Color32::WHITE; pw * ph];
        self.repaint();
    }
    /// 整張紙畫出來有多大。
    pub fn pixels(&self) -> (usize, usize) {
        let (w, h) = self.size();
        ((w as f32 * self.zoom).round() as usize, (h as f32 * self.zoom).round() as usize)
    }

    /// 下次整張重畫。
    pub fn repaint(&mut self) {
        let (w, h) = self.size();
        self.brushed = Some([0, 0, w, h]);
        self.spans = vec![Some((0, w)); h];
    }

    /// 畫出變過的地方，回傳它在畫面上的位置與像素；沒有變就是 `None`。
    pub fn picture(&mut self) -> Option<(Area, Vec<Color32>)> {
        if let Some([l, t, r, b]) = self.brushed.take() {
            (t..b).for_each(|y| self.see(y, l, r));
        }
        let [l, t, r, b] = self.shade()?;
        let w = self.pixels().0;
        Some(([l, t, r, b], (t..b).flat_map(|y| &self.screen[y * w + l..y * w + r]).copied().collect()))
    }

    /// 更新第 `y` 排每格看起來的樣子，記下哪些變了。變得太少、眼睛看不出來的就先不管。
    fn see(&mut self, y: usize, l: usize, r: usize) {
        let row = y * self.water.w;
        let cut = row + l..row + r;
        let (wash, stain) = (&self.wash.cells[cut.clone()], &self.stain.cells[cut.clone()]);
        let (water, inside) = (&self.water.cells[cut.clone()], &self.inside[cut.clone()]);
        let (look, seen) = (&mut self.look[cut.clone()], &mut self.seen[cut]);
        for x in 0..r - l {
            let (wash, stain, old) = (&wash[x], &stain[x], &mut look[x].0);
            // 顏料沒有移動就不用重算，等乾的時候大多數格子都是這樣。
            // 各波段分開比，兩種顏料此消彼長、總量不變時才不會漏掉
            let sum = |n: usize| wash.0[n] + stain.0[n];
            let (volume, key) = (sum(VOL), [sum(2), sum(6), sum(10), sum(S)]);
            let moved = (0..4).fold(false, |m, n| m | ((key[n] - seen[x][n]).abs() > 0.0015 + 0.003 * key[n]));
            // 濕度；顆粒是乾的過程中慢慢沉出來的；表面張力讓水在邊緣隆起，中間才是平的
            let wet = least(water[x] * 4.0, 1.0);
            let (grain, bead) = (stain.0[GRAIN] / most(volume, 1e-3), wet * ease((inside[x] - 0.58) / 0.34));
            // 反光是直接加上去的，在很暗的顏色上特別明顯，所以水面高低抓得比較緊
            if !moved && (grain - old[3]).abs() < 0.003 && (wet - old[4]).abs() < 0.003 && (bead - old[5]).abs() < 0.0008 {
                continue;
            }
            if moved {
                seen[x] = key;
                let mut d = *wash;
                d.add(stain, 1.0);
                let ink = if volume < 1e-4 { [0.0; 3] } else { d.ink(PAPER) };
                old[..3].copy_from_slice(&ink);
            }
            (old[3], old[4], old[5]) = (grain, wet, bead);
            let span = self.spans[y].get_or_insert((l + x, l + x + 1));
            *span = (span.0.min(l + x), span.1.max(l + x + 1));
        }
    }

    /// 重畫看起來變了的格子；回傳畫面上動到的範圍。
    fn shade(&mut self) -> Option<Area> {
        let ((w, _), (pw, ph), k) = (self.size(), self.pixels(), self.zoom);
        let first = |v: usize| (v.saturating_sub(2) as f32 * k) as usize;
        let last = |v: usize, max: usize| (((v + 2) as f32 * k).ceil() as usize).min(max);
        // 每個像素會取附近兩格以內的顏色，所以往外多畫一點
        let mut lines = vec![(usize::MAX, 0); ph];
        for (y, span) in self.spans.iter_mut().enumerate() {
            let Some((l, r)) = span.take() else { continue };
            for line in &mut lines[first(y).min(ph)..last(y + 1, ph)] {
                *line = (line.0.min(first(l)), line.1.max(last(r, pw)));
            }
        }
        let mut area = None;
        for (y, (l, r)) in lines.into_iter().enumerate().filter(|(_, (l, r))| l < r) {
            let line = y * pw + l..y * pw + r;
            draw_row(&self.look, w, &self.tooth[line.clone()], &mut self.screen[line]);
            cover(&mut area, [l, y, r, y + 1]);
        }
        area
    }
}

/// 畫一排像素。先把附近四格混起來攤成一排一排的數字，再一次算好幾個像素的明暗。
fn draw_row(look: &[Look], w: usize, paper: &[Tooth], out: &mut [Color32]) {
    const N: usize = 64;
    let gamma = &*GAMMA;
    let (mut ink, mut tone) = ([[0.0f32; N]; 3], [[0u32; N]; 3]);
    let [mut grain, mut wet, mut bead, mut high, mut slope, mut speck] = [[0.0f32; N]; 6];
    let (mut more, mut light, mut shine) = ([0.0f32; N], [0.0f32; N], [0.0f32; N]);
    let clamp = |v: f32, low: f32, top: f32| least(most(v, low), top);
    for (paper, out) in paper.chunks(N).zip(out.chunks_mut(N)) {
        for (x, p) in paper.iter().enumerate() {
            let i = p.cell as usize;
            let (top, low) = (&look[i..i + 2], &look[i + w..i + w + 2]);
            let part = [(1.0 - p.u) * (1.0 - p.v), p.u * (1.0 - p.v), (1.0 - p.u) * p.v, p.u * p.v];
            let mut m = [0.0f32; 8];
            for n in 0..8 {
                m[n] = top[0].0[n] * part[0] + top[1].0[n] * part[1] + low[0].0[n] * part[2] + low[1].0[n] * part[3];
            }
            (ink[0][x], ink[1][x], ink[2][x], grain[x], wet[x]) = (m[0], m[1], m[2], m[3], m[4]);
            // 水面隆起處的坡度
            bead[x] = low[1].0[5] - top[0].0[5];
            (high[x], slope[x], speck[x]) = (p.high, p.slope, p.speck);
        }
        for x in 0..N {
            // 凹處顏料多、凸處少；沒乾時顏色深一點，水把紙紋蓋住一些
            let ink = (1.0 - high[x] * (0.14 + 0.45 * grain[x]) - speck[x] * (0.10 + 0.95 * grain[x])) * (1.0 + 0.12 * wet[x]);
            more[x] = clamp(ink, 0.1, 9.0) * (1.0 / 256.0);
            // 朝左上的一側反光，另一側有淡淡的影子
            light[x] = 1.0 + slope[x] * 0.26 * (1.0 - 0.7 * wet[x]) + clamp(bead[x] * 0.35, -0.09, 0.0);
            shine[x] = clamp(bead[x] * 0.6 - 0.03, 0.0, 0.14) * (0.8 - high[x]);
        }
        for c in 0..3 {
            let (ink, tone) = (&ink[c], &mut tone[c]);
            for x in 0..N {
                // e^(ink × more)，用連續平方
                let mut e = clamp(1.0 + ink[x] * more[x], 0.0, 2.0);
                for _ in 0..8 {
                    e *= e;
                }
                tone[x] = slot(e * WARM[c] * light[x] + shine[x]);
            }
        }
        for (x, out) in out.iter_mut().enumerate() {
            *out = Color32::from_rgb(gamma[tone[0][x] as usize & 0x1FFF], gamma[tone[1][x] as usize & 0x1FFF], gamma[tone[2][x] as usize & 0x1FFF]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::from_rgb;

    const YELLOW: Rgb = [255, 216, 0];
    const BLUE: Rgb = [0, 80, 180];

    fn sheet() -> Water {
        let mut w = Water::default();
        w.grow(120, 80);
        w
    }
    fn stroke(w: &mut Water, paint: Option<Rgb>, wet: f32, path: &[(f32, f32)]) {
        w.press(path[0], 10.0, paint.map(Paint::digital).as_ref(), wet);
        path[1..].iter().for_each(|p| w.drag(*p));
        w.release();
    }
    fn pigment(w: &Water) -> f32 {
        w.wash.cells.iter().chain(&w.stain.cells).map(Dab::volume).sum()
    }
    fn whole(w: &mut Water) -> Vec<Color32> {
        w.repaint();
        w.picture().unwrap().1
    }
    fn settle(w: &mut Water) -> usize {
        (0..5000).find(|_| !w.run(1)).expect("總會乾")
    }

    #[test]
    fn more_water_means_lighter() {
        let l = |wet| {
            let mut w = sheet();
            stroke(&mut w, Some(BLUE), wet, &[(30.0, 40.0), (90.0, 40.0)]);
            w.dry();
            from_rgb(w.pick((60.0, 40.0)).unwrap()).l
        };
        assert!(l(0.0) < l(0.4) && l(0.4) < l(0.8) && l(0.8) < l(1.0));
        // 幾乎不加水時接近選的顏色
        assert!((l(0.0) - from_rgb(BLUE).l).abs() < 0.05, "{} {}", l(0.0), from_rgb(BLUE).l);
    }

    #[test]
    fn it_dries_without_losing_pigment_and_darkens_at_the_edge() {
        let mut w = sheet();
        stroke(&mut w, Some(BLUE), 0.6, &[(35.0, 40.0), (85.0, 40.0)]);
        let before = pigment(&w);
        let steps = settle(&mut w);
        assert!((250..1500).contains(&steps), "約 5 到 20 秒乾：{steps}");
        assert!((pigment(&w) - before).abs() < before * 2e-3, "{before} {}", pigment(&w));
        // 每一直行從外往內找最濃的地方，和中間比
        let (mut rim, mut middle) = (0.0, 0.0);
        for x in 45..75 {
            let v = |y: usize| w.total(y * 120 + x).volume();
            rim += (0..36).map(v).fold(0.0, f32::max);
            middle += (37..44).map(v).sum::<f32>() / 7.0;
        }
        assert!(rim > middle * 1.8, "邊緣要有積色：{rim} {middle}");
    }

    #[test]
    fn paint_running_off_the_paper_leaves_no_line_there() {
        let mut w = sheet();
        stroke(&mut w, Some(BLUE), 0.6, &[(0.0, 40.0), (119.0, 40.0)]);
        settle(&mut w);
        let v = |x: usize| (36..44).map(|y| w.total(y * 120 + x).volume()).sum::<f32>();
        assert!(v(0) < v(60) * 1.3, "{} {}", v(0), v(60));
    }

    #[test]
    fn wet_colors_bleed_but_dry_ones_glaze() {
        let mut w = sheet();
        stroke(&mut w, Some(YELLOW), 0.5, &[(30.0, 40.0), (55.0, 40.0)]);
        stroke(&mut w, Some(BLUE), 0.5, &[(65.0, 40.0), (90.0, 40.0)]);
        for _ in 0..240 {
            w.run(1);
        }
        let bleed = from_rgb(w.pick((60.0, 40.0)).unwrap());
        assert!((110.0..225.0).contains(&bleed.h), "交界處混出綠色：{bleed:?}");

        let mut w = sheet();
        stroke(&mut w, Some(YELLOW), 0.3, &[(30.0, 40.0), (90.0, 40.0)]);
        w.dry();
        let single = from_rgb(w.pick((40.0, 40.0)).unwrap());
        stroke(&mut w, Some(BLUE), 0.7, &[(60.0, 25.0), (60.0, 55.0)]);
        settle(&mut w);
        let over = from_rgb(w.pick((60.0, 40.0)).unwrap());
        assert!((110.0..200.0).contains(&over.h) && over.l < single.l, "疊色變綠也變深：{over:?}");
        assert!((from_rgb(w.pick((40.0, 40.0)).unwrap()).h - single.h).abs() < 3.0, "沒疊到的地方不變");
    }

    #[test]
    fn clean_water_washes_and_undo_restores() {
        let mut w = sheet();
        assert!(w.is_empty() && !w.undo());
        assert_eq!(w.pick((60.0, 40.0)), None);
        stroke(&mut w, Some(BLUE), 0.2, &[(60.0, 40.0)]);
        w.dry();
        let dark = from_rgb(w.pick((60.0, 40.0)).unwrap()).l;
        for _ in 0..3 {
            stroke(&mut w, None, 1.0, &[(60.0, 40.0)]);
            settle(&mut w);
        }
        assert!(from_rgb(w.pick((60.0, 40.0)).unwrap()).l > dark + 0.03, "清水把顏色洗淡");
        w.grow(150, 90);
        assert!(w.undo() && w.undo() && w.undo());
        assert_eq!(w.size(), (150, 90), "撤銷不會把紙變回小的");
        assert!((from_rgb(w.pick((60.0, 40.0)).unwrap()).l - dark).abs() < 1e-6);
        assert!(w.undo() && w.is_empty() && !w.can_undo());
        stroke(&mut w, Some(BLUE), 1.0, &[(-20.0, -5.0), (300.0, 300.0)]);
        w.run(1);
        w.clear();
        assert!(w.is_empty() && !w.is_wet());
    }

    /// 所有的狀態。
    fn state(w: &Water) -> (Vec<f32>, Vec<Dab>, Vec<Dab>, Option<Area>) {
        (w.water.cells.clone(), w.wash.cells.clone(), w.stain.cells.clone(), w.wet)
    }

    #[test]
    fn several_steps_in_one_pass_equal_single_steps() {
        let mut a = sheet();
        stroke(&mut a, Some(BLUE), 0.7, &[(-5.0, 20.0), (100.0, 30.0), (118.0, 78.0)]);
        let mut b = a.clone();
        for n in [2, 4, 1, 3, 12, 7, 40, 200, 5, 2000] {
            let wet = a.run(n);
            assert_eq!(wet, (0..n).fold(true, |_, _| b.run(1)), "{n}");
            assert!(state(&a) == state(&b), "{n}");
        }
        assert!(!a.is_wet());
    }

    #[test]
    fn undo_brings_back_exactly_what_was_there() {
        let near = |a: &[Dab], b: &[Dab]| a.iter().zip(b).all(|(a, b)| a.0.iter().zip(&b.0).all(|(a, b)| (a - b).abs() <= b.abs() * 5e-4 + 1e-7));
        let mut w = sheet();
        let mut past = vec![];
        for i in 0..30 {
            past.push((state(&w), w.is_empty()));
            let at = |n: i32| ((i * 37 + n * 53) % 160 - 20, (i * 29 + n * 41) % 120 - 20);
            let path: Vec<_> = (0..3).map(at).map(|(x, y)| (x as f32, y as f32)).collect();
            match i % 9 {
                5 => w.clear(),
                n => stroke(&mut w, (n != 3).then_some(if n % 2 == 0 { BLUE } else { YELLOW }), n as f32 / 9.0, &path),
            }
            w.run(i as usize * 7 % 50);
            if i % 4 == 1 {
                w.dry();
            }
            if i == 12 {
                w.grow(130, 97);
                past.clear();
            }
        }
        let mut n = 0;
        while w.undo() {
            let ((water, wash, stain, wet), empty) = past.pop().unwrap();
            assert!(w.water.cells == water && near(&w.wash.cells, &wash) && near(&w.stain.cells, &stain), "第 {n} 次撤銷");
            assert!(w.wet == wet || water.iter().all(|v| *v <= DRY), "{:?} {wet:?}", w.wet);
            assert_eq!(w.is_empty(), empty);
            n += 1;
            // 撤銷之後水還會繼續流，再往前撤銷也要正確
            w.run(3);
        }
        assert_eq!(n, 12);
    }

    #[test]
    fn a_dry_brush_leaves_bits_of_paper() {
        let bare = |wet: f32| {
            let mut w = sheet();
            stroke(&mut w, Some(BLUE), wet, &[(20.0, 40.0), (100.0, 40.0)]);
            settle(&mut w);
            (35..46).flat_map(|y| (40..80).map(move |x| y * 120 + x)).filter(|i| w.total(*i).volume() < 0.02).count()
        };
        assert_eq!(bare(0.5), 0, "水夠的時候沒有飛白");
        assert!((60..380).contains(&bare(0.05)), "{}", bare(0.05));
    }

    #[test]
    fn water_dropped_on_damp_paint_pushes_it_into_a_ring() {
        // 回傳：中央與外圈的顏料，相對於沒滴水時的濃度
        let drop = |after: i32| {
            let mut w = sheet();
            stroke(&mut w, Some(BLUE), 0.5, &[(45.0, 30.0), (75.0, 30.0), (75.0, 50.0), (45.0, 50.0), (60.0, 40.0)]);
            for _ in 0..after {
                w.run(1);
            }
            let mut plain = w.clone();
            w.press((60.0, 40.0), 5.0, None, 1.0);
            w.release();
            settle(&mut w);
            settle(&mut plain);
            let ring = |w: &Water, r: f32| (0..24).map(|a| a as f32 * 0.2618).map(|a| w.total((40.0 + a.sin() * r) as usize * 120 + (60.0 + a.cos() * r) as usize).volume()).sum::<f32>();
            (ring(&w, 3.0) / ring(&plain, 3.0), (8..13).map(|r| ring(&w, r as f32) / ring(&plain, r as f32)).fold(0.0, f32::max))
        };
        let (middle, rim) = drop(480);
        assert!(middle < 0.75 && rim > 1.2, "半乾時滴水，中間變淡、外圈積色：{middle} {rim}");
    }

    #[test]
    fn heavy_pigments_granulate_and_stains_stay_smooth() {
        let texture = |name: &str| {
            let paint = &crate::paint::PAINTS[crate::paint::PIGMENTS.iter().position(|p| p.name == name).unwrap()];
            let mut w = sheet();
            w.zoom(1.5);
            w.press((20.0, 40.0), 14.0, Some(paint), 0.5);
            w.drag((100.0, 40.0));
            w.release();
            settle(&mut w);
            let px = whole(&mut w);
            let v: Vec<f64> = (52..68).flat_map(|y| (70..110).map(move |x| y * 180 + x)).map(|i| px[i]).map(|c| from_rgb([c.r(), c.g(), c.b()]).l).collect();
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt() / (1.0 - mean)
        };
        assert!(texture("群青") > texture("酞菁蓝") * 1.4, "{} {}", texture("群青"), texture("酞菁蓝"));
    }

    /// 整張紙都是濕的，量每一步與重畫要多久。
    #[test]
    #[ignore]
    fn speed() {
        let time = |name: &str, n: u32, f: &mut dyn FnMut()| {
            let t = std::time::Instant::now();
            (0..n).for_each(|_| f());
            println!("{name} {:.2?}", t.elapsed() / n);
        };
        let mut w = Water::default();
        time("鋪紙", 1, &mut || {
            w.grow(362, 212);
            w.zoom(1.5);
        });
        w.press((0.0, 20.0), 40.0, Some(&Paint::digital(BLUE)), 0.6);
        [(362.0, 20.0), (362.0, 80.0), (0.0, 80.0), (0.0, 140.0), (362.0, 140.0), (362.0, 200.0), (0.0, 200.0)].iter().for_each(|p| w.drag(*p));
        w.release();
        time("第一次畫", 1, &mut || { w.picture(); });
        time("一次走一步", 100, &mut || { w.run(1); });
        time("一次走四步", 25, &mut || { w.run(4); });
        time("顏料都變了，整面重畫", 1, &mut || { w.seen.fill([-1.0; 4]); w.repaint(); w.picture(); });
        time("顏料沒變，整面重畫", 20, &mut || { whole(&mut w); });
        for (name, wait) in [("剛畫完", 0), ("3 秒後", 180), ("6 秒後", 180)] {
            w.run(wait);
            let (mut step, mut draw) = (0.0, 0.0);
            for _ in 0..15 {
                let t = std::time::Instant::now();
                w.run(2);
                step += t.elapsed().as_secs_f64() * 1e3 / 15.0;
                let t = std::time::Instant::now();
                w.picture();
                draw += t.elapsed().as_secs_f64() * 1e3 / 15.0;
            }
            println!("{name}：每次更新 流動兩步 {step:.2} ms、重畫 {draw:.2} ms");
        }
        time("在濕紙上下筆", 1, &mut || w.press((100.0, 100.0), 12.0, None, 0.6));
        time("之後的第一步", 1, &mut || { w.run(1); });
        time("大筆每移動 100 格", 8, &mut || {
            w.press((40.0, 60.0), 26.0, Some(&Paint::digital(BLUE)), 0.6);
            [140.0, 240.0, 340.0].iter().for_each(|x| w.drag((*x, 60.0)));
        });
        time("撤銷", 1, &mut || { w.undo(); });
    }

    #[test]
    fn redrawing_only_what_changed_gives_the_same_picture() {
        for zoom in [1.0, 1.5, 2.0] {
            let mut w = sheet();
            w.zoom(zoom);
            let (pw, ph) = w.pixels();
            assert_eq!((pw, ph), ((120.0 * zoom) as usize, (80.0 * zoom) as usize));
            let ([0, 0, r, b], mut seen) = w.picture().unwrap() else { panic!() };
            assert_eq!((r, b), (pw, ph));
            assert_eq!(w.picture(), None, "沒有變就不用重畫");
            let show = |w: &mut Water, seen: &mut Vec<Color32>| {
                let Some(([l, t, r, _], px)) = w.picture() else { return 0 };
                for (i, c) in px.iter().enumerate() {
                    seen[(t + i / (r - l)) * pw + l + i % (r - l)] = *c;
                }
                px.len()
            };
            w.press((30.0, 40.0), 10.0, Some(&Paint::digital(BLUE)), 0.6);
            show(&mut w, &mut seen);
            for i in 0..40 {
                w.drag((31.5 + 1.5 * i as f32, 40.0 - 0.3 * i as f32));
                w.run(i % 3);
                assert!(show(&mut w, &mut seen) > 0);
            }
            w.release();
            for i in 0..40 {
                w.run(i % 7);
                show(&mut w, &mut seen);
            }
            assert!(seen == whole(&mut w), "{zoom}");
            w.undo();
            show(&mut w, &mut seen);
            assert!(seen == whole(&mut w) && seen.iter().all(|c| c.r() > 200), "{zoom}：撤銷後是白紙");
        }
    }
}
