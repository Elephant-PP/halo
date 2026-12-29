//! 顏料混色：Kubelka–Munk 模型，在 400–700 nm 的 16 個波段上計算吸收與散射。
//!
//! RGB 平均是把光混在一起，藍加黃得到灰色；顏料混合是兩邊的吸收相加，藍加黃得到綠色。
//! 顏料表是依常見顏料的光譜特徵擬合的近似值，不是某個品牌的實測數據。

pub mod oil;
pub mod water;

use crate::color::{to_gamma, to_linear, Rgb};
use std::{collections::VecDeque, sync::LazyLock};

pub const BANDS: usize = 16;
/// 波段反射率換成線性 sRGB：CIE 1931 配色函數 × D65，每列和為 1，全反射就是純白。
const TO_RGB: [[f32; BANDS]; 3] = [
    [0.002723, 0.019732, 0.038926, 0.002090, -0.065098, -0.128852, -0.175079, -0.100604, 0.076900, 0.284587, 0.406485, 0.352374, 0.188336, 0.071167, 0.020428, 0.005885],
    [-0.002365, -0.017860, -0.040048, -0.019259, 0.043514, 0.130835, 0.248559, 0.294532, 0.241008, 0.132991, 0.029786, -0.015547, -0.016127, -0.007208, -0.002174, -0.000638],
    [0.016704, 0.131245, 0.349952, 0.375338, 0.188679, 0.049551, -0.008716, -0.030106, -0.030881, -0.022180, -0.011874, -0.005183, -0.001803, -0.000543, -0.000143, -0.000040],
];

/// 油彩達到這個體積就完全蓋住底色。
const OPAQUE: f32 = 0.16;
/// 水彩的顏料粒子稀疏，散射比油彩弱得多。
const WATER_BODY: f32 = 0.25;
/// 水彩紙的反射率。
pub const PAPER: f32 = 0.93;

const S: usize = BANDS;
const FIX: usize = BANDS + 1;
const VOL: usize = BANDS + 4;
const GRAIN: usize = BANDS + 5;

/// 一份顏料：各波段吸收量、散射量、三個校正色、體積、顆粒感。全是「量」而不是濃度，所以混合就是相加。
/// 多出來的兩格讓長度是 4 的倍數，編譯器才會用 SIMD。
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(align(16))]
pub struct Dab([f32; 24]);

impl Default for Dab {
    fn default() -> Self {
        Self([0.0; 24])
    }
}

impl Dab {
    pub fn volume(&self) -> f32 {
        self.0[VOL]
    }
    #[inline]
    pub fn scale(&mut self, f: f32) {
        self.0.iter_mut().for_each(|v| *v *= f);
    }
    /// 加上 `f` 倍的 `o`。
    #[inline]
    pub fn add(&mut self, o: &Dab, f: f32) {
        self.0.iter_mut().zip(&o.0).for_each(|(v, o)| *v += o * f);
    }
    #[inline]
    pub fn times(&self, f: f32) -> Dab {
        let mut d = *self;
        d.scale(f);
        d
    }
    /// 從這裡移走 `f` 份給 `to`。
    #[inline]
    pub fn give(&mut self, to: &mut Dab, f: f32) {
        to.add(self, f);
        self.scale(1.0 - f);
    }

    /// 塗在反射率為 `base` 的底上看到的顏色（線性 sRGB，可能超出 0..1）。
    /// 顏色以足夠厚的油彩計算，太薄的地方才露出底色。
    #[inline]
    pub fn oil(&self, base: f32) -> [f32; 3] {
        let v = self.0[VOL];
        if v < 1e-4 {
            return [base; 3];
        }
        let c = self.mass();
        let t = (v / OPAQUE).min(1.0);
        let cover = t * t * (3.0 - 2.0 * t);
        c.map(|c| base + (c - base) * cover)
    }

    /// 厚塗的顏色。
    #[inline]
    pub fn mass(&self) -> [f32; 3] {
        let per = 1.0 / most(self.0[S], 1e-9);
        let mut r = [0.0; BANDS];
        for i in 0..BANDS {
            let q = most(self.0[i], 0.0) * per;
            r[i] = 1.0 / (1.0 + q + (q * (q + 2.0)).sqrt());
        }
        let mut c = to_rgb(&r);
        let v = self.0[VOL].max(1e-9);
        (0..3).for_each(|i| c[i] += self.0[FIX + i] / v);
        c
    }

    #[inline]
    pub fn water(&self, paper: f32) -> [f32; 3] {
        to_rgb(&film(&self.0, WATER_BODY, paper))
    }
    /// 同上，但回傳對紙色的對數比例。
    #[inline]
    fn ink(&self, paper: f32) -> [f32; 3] {
        let [r, g, b] = self.water(paper);
        let c = [r, g, b, 1.0].map(|c| ln(most(c, 1e-3) * (1.0 / paper)));
        [c[0], c[1], c[2]]
    }
}

/// 兩者取大、取小。標準的 `max`、`min` 要顧慮 NaN，轉成 SIMD 之後多好幾道指令。
#[inline(always)]
fn most(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}
#[inline(always)]
fn least(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// Kubelka–Munk：厚度有限的一層顏料蓋在底上的反射率。
#[inline(always)]
fn film(d: &[f32; 24], body: f32, base: f32) -> [f32; BANDS] {
    let s = most(d[S] * body, 1e-5);
    let per = 1.0 / s;
    let mut r = [0.0; BANDS];
    for i in 0..BANDS {
        let q = most(d[i], 0.0) * per;
        let (a, b) = (1.0 + q, most(q * (q + 2.0), 1e-5).sqrt());
        // e = e^(2bs)，用連續平方近似，才能一次算好幾個波段
        let y = least(b * s, 16.0) * 0.125;
        let mut e = 1.0 + y * (1.0 + y * (0.5 + y * (1.0 / 6.0 + y * (1.0 / 24.0))));
        for _ in 0..4 {
            e *= e;
        }
        // c = b·coth(bs) = n / m；反射率 (1 − base(a − c)) / (a − base + c) 上下同乘 m，就只要除一次
        let (n, m) = (b * (e + 1.0), most(e - 1.0, 1e-6 * e));
        r[i] = (m * (1.0 - base * a) + base * n) / (m * (a - base) + n);
    }
    r
}

/// 自然對數，誤差在百萬分之二以內；只用於大於零的數。
#[inline(always)]
fn ln(x: f32) -> f32 {
    // 尾數落在 √½ 到 √2 之間，展開式才收斂得快
    const HALF: u32 = 0x3F35_04F3;
    let bits = x.to_bits().wrapping_sub(HALF);
    let m = f32::from_bits((bits & 0x7F_FFFF) + HALF);
    let t = (m - 1.0) / (m + 1.0);
    let q = t * t;
    (bits as i32 >> 23) as f32 * std::f32::consts::LN_2 + 2.0 * t * (1.0 + q * (1.0 / 3.0 + q * (0.2 + q * (1.0 / 7.0))))
}

#[inline(always)]
fn to_rgb(r: &[f32; BANDS]) -> [f32; 3] {
    // 分成四組累加，編譯器才會用 SIMD
    TO_RGB.map(|m| {
        let mut sum = [0.0f32; 4];
        for (m, r) in m.chunks_exact(4).zip(r.chunks_exact(4)) {
            (0..4).for_each(|i| sum[i] += m[i] * r[i]);
        }
        sum[0] + sum[1] + sum[2] + sum[3]
    })
}

pub fn encode(c: [f32; 3]) -> Rgb {
    c.map(|v| (to_gamma(v.clamp(0.0, 1.0) as f64) * 255.0).round() as u8)
}

/// 線性值的平方根放大 4096 倍後，對應的 8-bit 值。畫整片顏料用；多留一倍，查表時就不用檢查範圍。
static GAMMA: LazyLock<[u8; 8192]> = LazyLock::new(|| {
    std::array::from_fn(|i| (to_gamma((i as f64 / 4096.0).powi(2).min(1.0)) * 255.0).round() as u8)
});

/// 線性值在 `GAMMA` 表裡的位置。加上 1.5 × 2²³ 之後，尾數的低位正好是四捨五入的整數，比轉型快。
#[inline(always)]
fn slot(v: f32) -> u32 {
    let v = if v > 0.0 { v } else { 0.0 };
    let v = if v < 1.0 { v } else { 1.0 };
    (v.sqrt() * 4096.0 + 12_582_912.0).to_bits() & 0x1FFF
}

/// 線性值轉 8-bit 的快速版本。
pub fn encode_fast(c: [f32; 3]) -> Rgb {
    c.map(|v| GAMMA[slot(v) as usize])
}

// ---------------------------------------------------------------- 調色面共用

/// 左上右下，不含右下。
pub type Area = [usize; 4];

fn cover(area: &mut Option<Area>, b: Area) {
    let a = area.get_or_insert(b);
    *a = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
}

/// 一面格子。只會變大不會變小，視窗縮小再拉大時內容還在。
#[derive(Clone, Default)]
pub struct Sheet<T> {
    pub w: usize,
    pub h: usize,
    pub cells: Vec<T>,
}

impl<T: Copy + Default> Sheet<T> {
    fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }
    pub fn grow(&mut self, w: usize, h: usize) -> bool {
        let (w, h) = (w.max(self.w), h.max(self.h));
        if (w, h) == (self.w, self.h) {
            return false;
        }
        let mut cells = vec![T::default(); w * h];
        for (old, new) in self.cells.chunks_exact(self.w.max(1)).zip(cells.chunks_exact_mut(w)) {
            new[..self.w].copy_from_slice(old);
        }
        *self = Self { w, h, cells };
        true
    }
    pub fn get(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h).then(|| y as usize * self.w + x as usize)
    }
}

/// 半精度的顏料，誤差不到萬分之五，看不出來，記憶體省一半。只給撤銷用。
#[derive(Clone, Copy, Default, PartialEq)]
struct Half([u16; 24]);

impl From<&Dab> for Half {
    fn from(d: &Dab) -> Self {
        Self(d.0.map(|v| {
            // 乘上 2^-112 讓指數對齊，再把尾數四捨五入到 10 位
            let bits = (v.abs().min(65504.0) * f32::from_bits(0x0780_0000)).to_bits();
            (bits + 0x1000 >> 13) as u16 | (v.to_bits() >> 16) as u16 & 0x8000
        }))
    }
}

impl From<Half> for Dab {
    fn from(h: Half) -> Self {
        Self(h.0.map(|v| {
            let size = f32::from_bits((v as u32 & 0x7FFF) << 13) * f32::from_bits(0x7780_0000);
            if v & 0x8000 == 0 { size } else { -size }
        }))
    }
}

/// 存撤銷資料時一塊的邊長。
const TILE: usize = 16;

/// 最近幾筆之前的樣子。碰到哪一塊才存哪一塊，下筆時不用等整面複製完，也省記憶體。
#[derive(Clone)]
struct Undo<T>(VecDeque<Step<T>>);

#[derive(Clone)]
struct Step<T> {
    /// 這一筆之前有沒有畫過東西
    painted: bool,
    /// 已經存過的塊：一排一個數字，一塊一個位元
    saved: Vec<u128>,
    /// 塊的位置與內容；內容是空的表示那裡原本是空白
    tiles: Vec<(usize, usize, Vec<T>)>,
}

impl<T> Default for Undo<T> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}

impl<T: Copy + Default + PartialEq> Undo<T> {
    const KEEP: usize = 12;

    /// 開始新的一筆。
    fn begin(&mut self, painted: bool) {
        if self.0.len() == Self::KEEP {
            self.0.pop_front();
        }
        self.0.push_back(Step { painted, saved: vec![], tiles: vec![] });
    }

    /// 這個範圍要變了，先存下這一筆還沒存過的塊。`size` 是整面的大小；
    /// `still` 回傳真的塊這次不會變，先不存。
    fn keep(&mut self, (w, h): (usize, usize), [l, t, r, b]: Area, still: impl Fn(Area) -> bool, read: impl Fn(usize) -> T) {
        let Some(step) = self.0.back_mut() else { return };
        step.saved.resize(step.saved.len().max(h.div_ceil(TILE)), 0);
        for ty in t / TILE..b.div_ceil(TILE) {
            for tx in l / TILE..r.div_ceil(TILE) {
                let (x, y) = (tx * TILE, ty * TILE);
                let area = [x, y, (x + TILE).min(w), (y + TILE).min(h)];
                if step.saved[ty] >> tx & 1 == 1 || still(area) {
                    continue;
                }
                step.saved[ty] |= 1 << tx;
                let mut cells = vec![T::default(); TILE * TILE];
                for j in y..area[3] {
                    for i in x..area[2] {
                        cells[(j - y) * TILE + i - x] = read(j * w + i);
                    }
                }
                if cells.iter().all(|c| *c == T::default()) {
                    cells = vec![];
                }
                step.tiles.push((x, y, cells));
            }
        }
    }

    /// 還原到上一筆之前，每一格交給 `write`；回傳動到的範圍，以及那時有沒有畫過東西。
    /// 現在的盤面可能比當時大，多出來的地方是空白。
    fn pop(&mut self, (w, h): (usize, usize), mut write: impl FnMut(usize, T)) -> Option<(Option<Area>, bool)> {
        let step = self.0.pop_back()?;
        let mut area = None;
        for (x, y, cells) in step.tiles {
            let b = [x, y, (x + TILE).min(w), (y + TILE).min(h)];
            cover(&mut area, b);
            for j in y..b[3] {
                for i in x..b[2] {
                    write(j * w + i, cells.get((j - y) * TILE + i - x).copied().unwrap_or_default());
                }
            }
        }
        Some((area, step.painted))
    }

    fn any(&self) -> bool {
        !self.0.is_empty()
    }
}

/// 鋪滿一面：每個位置算一次 `f(x, y)`。分給幾個核心一起算，打開面板、拉大視窗時才不會頓一下。
fn lay<T: Copy + Default + Send>(w: usize, h: usize, f: impl Fn(f32, f32) -> T + Sync) -> Vec<T> {
    let mut all = vec![T::default(); w * h];
    let rows = h.div_ceil(std::thread::available_parallelism().map_or(1, |n| n.get().min(8))).max(1);
    std::thread::scope(|s| {
        for (n, part) in all.chunks_mut(rows * w).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (y, line) in part.chunks_mut(w).enumerate() {
                    for (x, v) in line.iter_mut().enumerate() {
                        *v = f(x as f32, (n * rows + y) as f32);
                    }
                }
            });
        }
    });
    all
}

/// 往下取整。標準的 `floor` 在基本指令集上要呼叫函式庫，鋪紙紋時要算幾百萬次。
#[inline]
fn whole(v: f32) -> i32 {
    let i = v as i32;
    i - (v < i as f32) as i32
}

/// 固定的偽亂數 0..1，同一個位置每次都一樣。
fn noise(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ h >> 15).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ h >> 12).wrapping_mul(0x297A_2D39);
    ((h ^ h >> 15) & 0xFFFF) as f32 / 65535.0
}

/// 平滑的起伏 0..1，`size` 是一個起伏的大小。座標轉個角度，才看不出格子。
fn bumps(x: f32, y: f32, size: f32, seed: u32) -> f32 {
    let (x, y) = ((x * 0.8 + y * 0.6) / size, (y * 0.8 - x * 0.6) / size);
    let (i, j) = (whole(x), whole(y));
    let (u, v) = (ease(x - i as f32), ease(y - j as f32));
    let n = |a, b| noise(i + a, j + b, seed);
    (n(0, 0) * (1.0 - u) + n(1, 0) * u) * (1.0 - v) + (n(0, 1) * (1.0 - u) + n(1, 1) * u) * v
}

/// 0 到 1 之間平滑過渡，超出範圍就停在兩端。
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

type Point = (f32, f32);

/// 一排筆毛的變化 0..1，`t` 是橫跨筆觸的位置。
fn row(t: f32, seed: u32) -> f32 {
    let i = whole(t);
    let u = ease(t - i as f32);
    noise(i, 0, seed) * (1.0 - u) + noise(i + 1, 0, seed) * u
}

/// 筆毛慢慢轉向移動的方向；滑鼠只回報整數位置，不能每一步都跟著抖。
/// `way` 是目前的方向，剛走了 `far` 格，`r` 是筆的半徑。
fn steer(way: Option<Point>, (x, y): Point, far: f32, r: f32) -> Point {
    let (ox, oy) = way.unwrap_or((x, y));
    let keep = (-far / (r * 0.35).max(4.0)).exp();
    let (nx, ny) = (ox * keep + x * (1.0 - keep), oy * keep + y * (1.0 - keep));
    let len = nx.hypot(ny);
    // 正好反向時沒有中間值，直接掉頭
    if len > 0.05 { (nx / len, ny / len) } else { (x, y) }
}

/// 筆走過的路線：滑鼠回報的點連成平滑曲線，每隔一段距離停一次。
#[derive(Clone, Copy)]
struct Trail {
    at: Point,
    corner: Point,
    rest: f32,
}

impl Trail {
    fn new(p: Point) -> Self {
        Self { at: p, corner: p, rest: 0.0 }
    }
    /// 往 `to` 前進，回傳沿路每隔 `gap` 的位置。曲線只走到中點，剩下的等下一個點或收筆。
    fn go(&mut self, to: Point, gap: f32) -> Vec<Point> {
        let mid = ((self.corner.0 + to.0) / 2.0, (self.corner.1 + to.1) / 2.0);
        let stops = self.curve(mid, gap);
        self.corner = to;
        stops
    }
    /// 收筆：走完剩下的路，最後一定停在終點。
    fn finish(&mut self, gap: f32) -> Vec<Point> {
        let mut stops = self.curve(self.corner, gap);
        if self.rest > 0.0 {
            stops.push(self.corner);
        }
        stops
    }
    fn curve(&mut self, to: Point, gap: f32) -> Vec<Point> {
        let (from, by) = (self.at, self.corner);
        let far = |a: Point, b: Point| (a.0 - b.0).hypot(a.1 - b.1);
        let n = ((far(from, by) + far(by, to)) / gap * 3.0).ceil().min(12000.0) as i32;
        let (mut last, mut stops) = (from, vec![]);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let on = |a: f32, b: f32, c: f32| (a * (1.0 - t) + b * t) * (1.0 - t) + (b * (1.0 - t) + c * t) * t;
            let p = (on(from.0, by.0, to.0), on(from.1, by.1, to.1));
            self.rest += far(last, p);
            if self.rest >= gap {
                self.rest = (self.rest - gap).min(gap * 0.5);
                stops.push(p);
            }
            last = p;
        }
        self.at = to;
        stops
    }
}

// ---------------------------------------------------------------- 顏色 → 光譜

/// 找一條平滑的反射率曲線，換回來正好是這個線性 sRGB 顏色。
/// 曲線是波長的二次式再壓進 0..1（Jakob & Hanika 2019），三個係數用阻尼牛頓法求。
fn reflectance(rgb: [f64; 3]) -> [f64; BANDS] {
    let t = rgb.map(|v| v.clamp(0.0015, 0.985));
    let u: [f64; BANDS] = std::array::from_fn(|i| (i as f64 * 20.0 - 150.0) / 150.0);
    let curve = |c: &[f64; 3]| u.map(|u| {
        let x = (c[0] * u + c[1]) * u + c[2];
        (0.5 + x / (2.0 * (1.0 + x * x).sqrt()), 0.5 / (1.0 + x * x).powf(1.5))
    });
    let error = |r: &[(f64, f64); BANDS]| -> [f64; 3] {
        std::array::from_fn(|j| r.iter().zip(&TO_RGB[j]).map(|(r, m)| r.0 * *m as f64).sum::<f64>() - t[j])
    };
    let size = |e: &[f64; 3]| e.iter().map(|v| v * v).sum::<f64>();
    let y = 2.0 * (t[0] + t[1] + t[2]) / 3.0 - 1.0;
    let mut c = [0.0, 0.0, y / (1.0 - y * y).sqrt()];
    let mut r = curve(&c);
    let mut e = error(&r);
    let mut damp = 1e-3;
    for _ in 0..80 {
        if size(&e) < 1e-14 {
            break;
        }
        let mut jac = [[0.0; 3]; 3];
        for (row, m) in jac.iter_mut().zip(&TO_RGB) {
            for ((u, r), m) in u.iter().zip(&r).zip(m) {
                let d = r.1 * *m as f64;
                row[0] += d * u * u;
                row[1] += d * u;
                row[2] += d;
            }
        }
        let mut a = [[0.0; 3]; 3];
        let mut b = [0.0; 3];
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] = (0..3).map(|k| jac[k][i] * jac[k][j]).sum();
            }
            b[i] = -(0..3).map(|k| jac[k][i] * e[k]).sum::<f64>();
        }
        let lift = damp * (a[0][0] + a[1][1] + a[2][2]) / 3.0 + 1e-14;
        (0..3).for_each(|i| a[i][i] += lift);
        let d = solve(a, b);
        let next = [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
        let nr = curve(&next);
        let ne = error(&nr);
        if size(&ne) < size(&e) {
            (c, r, e) = (next, nr, ne);
            damp = (damp * 0.2).max(1e-9);
        } else {
            damp = (damp * 6.0).min(1e6);
        }
    }
    r.map(|r| r.0)
}

/// 三元一次方程組（克拉瑪公式）。
fn solve(m: [[f64; 3]; 3], b: [f64; 3]) -> [f64; 3] {
    let det = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(&m);
    std::array::from_fn(|i| {
        let mut n = m;
        (0..3).for_each(|r| n[r][i] = b[r]);
        det(&n) / d
    })
}

// ---------------------------------------------------------------- 顏料

/// 同一支顏料的油彩與水彩版本，體積都是 1。
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub oil: Dab,
    pub water: Dab,
}

impl Paint {
    /// 把螢幕上的顏色當成一支顏料：厚塗的油彩、畫在白紙上的濃水彩，看起來就是這個顏色。
    pub fn digital(rgb: Rgb) -> Self {
        let lin = rgb.map(|v| to_linear(v as f64 / 255.0));
        let r = reflectance(lin);
        let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        // 淺色顏料大多含白，散射強；深色顏料靠吸收。比例參考常見顏料
        let s = 0.04 + 0.96 * y.powf(0.9);
        let mut oil = Dab::default();
        for (k, r) in oil.0.iter_mut().zip(&r) {
            let r = r.clamp(0.004, 0.985);
            *k = ((1.0 - r) * (1.0 - r) / (2.0 * r) * s) as f32;
        }
        oil.0[S] = s as f32;
        oil.0[VOL] = 1.0;
        let got = oil.mass();
        (0..3).for_each(|i| oil.0[FIX + i] = lin[i] as f32 - got[i]);

        // 水彩：反推吸收多少才會讓白紙變成這個顏色
        let mut water = Dab::default();
        water.0[S] = s as f32;
        water.0[VOL] = 1.0;
        water.0[GRAIN] = 0.4;
        for (i, r) in r.iter().enumerate() {
            let look = |k: f32| {
                let mut d = [0.0; 24];
                (d[0], d[S]) = (k, s as f32);
                film(&d, WATER_BODY, PAPER)[0]
            };
            let (mut lo, mut hi) = (0.0f32, 12.0f32);
            for _ in 0..24 {
                let mid = (lo + hi) / 2.0;
                if look(mid) > *r as f32 { lo = mid } else { hi = mid }
            }
            water.0[i] = lo;
        }
        Self { oil, water }
    }

    fn pigment(p: &Pigment) -> Self {
        let mut oil = Dab::default();
        for (i, k) in oil.0[..BANDS].iter_mut().enumerate() {
            *k = (p.curve)(400.0 + 20.0 * i as f32) * p.body;
        }
        oil.0[S] = p.body;
        oil.0[VOL] = 1.0;
        let mut water = oil;
        // 顆粒之間會透出紙色，吸收有上限；再帶一點雜質，畫在紙上才不會像螢光
        water.0[..BANDS].iter_mut().for_each(|k| *k = *k / (0.9 + *k / 2.2) + 0.04);
        let pure = water;
        for (i, k) in water.0[..BANDS].iter_mut().enumerate() {
            let near = &pure.0[i.saturating_sub(4)..(i + 5).min(BANDS)];
            *k += (near.iter().sum::<f32>() / near.len() as f32 - *k).max(0.0) * 0.4;
        }
        water.0[GRAIN] = p.grain;
        Self { oil, water }
    }

    /// 厚塗的樣子。
    pub fn masstone(&self) -> Rgb {
        encode(self.oil.mass())
    }

    /// 顏料色樣從濃到淡：油彩是加白，水彩是加水。`t` 是 0..1。
    pub fn tint(&self, t: f32, water: bool) -> Rgb {
        if water {
            return encode(self.water.times((1.0 - t).powi(2) * 0.94 + 0.06).water(PAPER));
        }
        let mut d = self.oil.times(1.0 - t);
        d.add(&PAINTS[0].oil, t);
        encode(d.mass())
    }
}

/// 兩個顏色依比例像油彩一樣混合。
pub fn mix(a: &Paint, b: &Paint, t: f32) -> Rgb {
    let mut d = a.oil.times(1.0 - t);
    d.add(&b.oil, t);
    encode(d.mass())
}

pub struct Pigment {
    pub name: &'static str,
    /// 各波長的吸收／散射比
    curve: fn(f32) -> f32,
    /// 散射強度，也就是遮蓋力；鈦白為 1
    body: f32,
    /// 水彩乾掉時沉進紙紋的程度：礦物顏料顆粒粗，酞菁與茜紅這類染料幾乎沒有
    grain: f32,
}

/// 短波吸收、長波反射的顏料（黃、紅、土色），在 `at` 附近轉折。
fn edge(l: f32, at: f32, width: f32, hi: f32, lo: f32) -> f32 {
    let t = 1.0 / (1.0 + ((l - at) / width).exp());
    (lo.ln() + (hi.ln() - lo.ln()) * t).exp()
}

/// 一個吸收帶，短波側與長波側的寬度可以不同。
fn band(l: f32, at: f32, height: f32, left: f32, right: f32) -> f32 {
    let x = (l - at) / if l < at { left } else { right };
    height * (-0.5 * x * x).exp()
}

/// 第一支固定是鈦白。
pub const PIGMENTS: [Pigment; 12] = [
    Pigment { name: "钛白", body: 1.0, grain: 0.2, curve: |l| 0.0012 + 0.05 * (-(l - 400.0) / 9.0).exp() },
    Pigment { name: "柠檬黄", body: 0.42, grain: 0.2, curve: |l| edge(l, 491.0, 7.5, 6.0, 0.004) },
    Pigment { name: "镉黄", body: 0.40, grain: 0.35, curve: |l| edge(l, 523.0, 8.5, 8.0, 0.004) },
    Pigment { name: "土黄", body: 0.30, grain: 0.6, curve: |l| edge(l, 536.0, 20.0, 6.0, 0.24) },
    Pigment { name: "镉红", body: 0.32, grain: 0.4, curve: |l| edge(l, 596.0, 7.5, 11.0, 0.014) },
    Pigment { name: "茜红", body: 0.040, grain: 0.08, curve: |l| 0.20 + band(l, 540.0, 60.0, 42.0, 25.0) + band(l, 440.0, 18.0, 45.0, 45.0) },
    Pigment { name: "熟赭", body: 0.14, grain: 0.85, curve: |l| edge(l, 582.0, 23.0, 17.0, 0.62) },
    Pigment { name: "熟褐", body: 0.10, grain: 0.75, curve: |l| edge(l, 590.0, 50.0, 36.0, 4.2) },
    Pigment { name: "群青", body: 0.048, grain: 1.0, curve: |l| 0.16 + band(l, 600.0, 36.0, 46.0, 46.0) + band(l, 555.0, 9.0, 45.0, 40.0) + band(l, 400.0, 0.5, 25.0, 25.0) },
    Pigment { name: "酞菁蓝", body: 0.015, grain: 0.08, curve: |l| 0.55 + band(l, 620.0, 170.0, 38.0, 38.0) + band(l, 690.0, 150.0, 32.0, 60.0) + band(l, 560.0, 16.0, 30.0, 30.0) + band(l, 400.0, 5.0, 30.0, 25.0) },
    Pigment { name: "翠绿", body: 0.055, grain: 0.8, curve: |l| 0.26 + band(l, 615.0, 26.0, 45.0, 60.0) + band(l, 432.0, 14.0, 34.0, 30.0) + band(l, 690.0, 9.0, 40.0, 60.0) },
    Pigment { name: "象牙黑", body: 0.055, grain: 0.6, curve: |l| 30.0 - (l - 400.0) * 0.02 },
];

pub static PAINTS: LazyLock<Vec<Paint>> = LazyLock::new(|| PIGMENTS.iter().map(Paint::pigment).collect());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::from_rgb;

    fn named(n: &str) -> &'static Paint {
        &PAINTS[PIGMENTS.iter().position(|p| p.name == n).unwrap()]
    }

    /// OKLab 距離，0.02 左右就看不太出差別。
    fn distance(a: Rgb, b: Rgb) -> f64 {
        let lab = |c| {
            let c = from_rgb(c);
            let (s, k) = c.h.to_radians().sin_cos();
            [c.l, c.c * k, c.c * s]
        };
        lab(a).iter().zip(lab(b)).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
    }

    #[test]
    fn a_screen_color_becomes_paint_and_back_unchanged() {
        for r in [0, 1, 60, 128, 200, 255] {
            for g in [0, 33, 128, 254, 255] {
                for b in [0, 7, 128, 190, 255] {
                    let p = Paint::digital([r, g, b]);
                    assert_eq!(p.masstone(), [r, g, b]);
                    assert_eq!(encode_fast(p.oil.oil(0.5)), [r, g, b]);
                    assert_eq!(encode_fast(p.oil.times(0.4).oil(0.0)), [r, g, b], "顏色與厚薄無關");
                    // 白紙上畫不出比紙更亮的顏色，其餘要接近
                    let w = encode(p.water.water(PAPER));
                    let near = w.iter().zip([r, g, b]).all(|(a, b)| a.abs_diff(b) <= 5); // 極暗的顏色差一兩階，OKLab 就很大
                    assert!(near || distance(w, [r, g, b]) < 0.03, "{:?} → {w:?}", [r, g, b]);
                }
            }
        }
    }

    #[test]
    fn mixes_like_paint_not_like_light() {
        let hue = |a: Rgb, b: Rgb| from_rgb(mix(&Paint::digital(a), &Paint::digital(b), 0.5)).h;
        let green = |h: f64| (110.0..175.0).contains(&h);
        assert!(green(hue([0, 80, 180], [255, 216, 0])), "藍加黃是綠");
        assert!(green(hue([0, 0, 255], [255, 255, 0])));
        assert!((40.0..75.0).contains(&hue([210, 32, 32], [255, 216, 0])), "紅加黃是橙");
        let gray = from_rgb(mix(&Paint::digital([0; 3]), &Paint::digital([255; 3]), 0.5));
        assert!(gray.c < 0.004 && (0.35..0.6).contains(&gray.l), "{gray:?}");
        // 混合比例連續變化，兩端就是原色
        let (a, b) = (Paint::digital([30, 60, 200]), Paint::digital([250, 240, 90]));
        assert_eq!((mix(&a, &b, 0.0), mix(&a, &b, 1.0)), ([30, 60, 200], [250, 240, 90]));
        let l: Vec<f64> = (0..=10).map(|i| from_rgb(mix(&a, &b, i as f32 / 10.0)).l).collect();
        assert!(l.windows(2).all(|w| w[1] > w[0]), "{l:?}");
    }

    /// 畫過油畫的人都熟悉的幾種調法。
    #[test]
    fn pigments_behave_like_the_real_ones() {
        let m = |a, b| from_rgb(mix(named(a), named(b), 0.5));
        let vivid = m("酞菁蓝", "柠檬黄");
        let dull = m("群青", "柠檬黄");
        assert!((130.0..175.0).contains(&vivid.h) && vivid.c > dull.c * 1.8, "酞菁藍調出鮮綠，群青調出灰綠：{vivid:?} {dull:?}");
        assert!(m("群青", "熟赭").c < 0.03 && m("群青", "熟赭").l < 0.42, "群青加熟赭是中性深灰");
        assert!((90.0..125.0).contains(&m("象牙黑", "镉黄").h), "黑加黃偏橄欖綠");
        assert!((290.0..340.0).contains(&m("群青", "茜红").h), "群青加茜紅是紫");
        // 加白之後透明顏料反而更鮮豔
        let green = named("翠绿");
        assert!(from_rgb(green.tint(0.3, false)).c > from_rgb(green.masstone()).c * 1.2);
        for (p, name) in PAINTS.iter().zip(PIGMENTS.iter().map(|p| p.name)) {
            for water in [false, true] {
                let l: Vec<f64> = (0..=8).map(|i| from_rgb(p.tint(i as f32 / 8.0, water)).l).collect();
                assert!(l.windows(2).all(|w| w[1] >= w[0] - 0.004), "{name} 應該越來越淡：{l:?}");
            }
        }
    }

    #[test]
    fn layers_are_physical() {
        let (red, white) = (Paint::digital([200, 30, 30]), Paint::digital([255; 3]));
        for d in [red.water, white.water, PAINTS[8].water] {
            for x in [0.0, 0.01, 0.3, 1.0, 6.0] {
                assert!(film(&d.times(x).0, WATER_BODY, PAPER).iter().all(|r| (0.0..=1.0).contains(r)));
            }
            // 疊得越厚越暗，沒有顏料就是白紙
            let l = |x: f32| from_rgb(encode(d.times(x).water(PAPER))).l;
            assert!(l(2.0) <= l(1.0) + 1e-3 && l(1.0) <= l(0.3) + 1e-3);
        }
        assert_eq!(encode(Dab::default().water(PAPER)), encode([PAPER; 3]));
        assert_eq!(encode(Dab::default().oil(0.25)), encode([0.25; 3]), "沒有顏料就是底色");
        // 近似的指數要夠準：和雙精度公式比較
        for (k, s, base) in [(0.5f64, 0.3f64, 0.9f64), (0.01, 1.0, 0.1), (3.0, 0.02, 0.93), (0.0, 0.5, 0.0), (8.0, 1.0, 0.5)] {
            let mut d = [0.0; 24];
            (d[0], d[S]) = (k as f32, s as f32);
            let a = 1.0 + k / s;
            let b = (a * a - 1.0).max(1e-9).sqrt();
            let c = b / (b * s).tanh();
            let want = (1.0 - base * (a - c)) / (a - base + c);
            let got = film(&d, 1.0, base as f32)[0] as f64;
            assert!((got - want).abs() < 2e-3, "{k} {s} {base}: {got} {want}");
        }
    }

    /// 設定 HALO_SHOT=資料夾 時存成圖片，供人檢查質感；同時量測速度。
    fn shot(name: &str, w: usize, h: usize, px: Vec<Rgb>) {
        if let Ok(dir) = std::env::var("HALO_SHOT") {
            let mut f = format!("P6 {w} {h} 255\n").into_bytes();
            f.extend(px.concat());
            std::fs::write(format!("{dir}/{name}.ppm"), f).unwrap();
        }
    }

    #[test]
    fn oil_surface() {
        let mut o = oil::Oil::default();
        o.grow(544, 320);
        let mut line = |paint: Option<&str>, r: f32, path: &[(f32, f32)]| {
            o.press(path[0], r, paint.map(named));
            path[1..].iter().for_each(|p| o.drag(*p));
            o.release();
        };
        let zigzag = |x: f32, y: f32, high: f32| -> Vec<_> { (0..=60).map(|i| i as f32 / 60.0).map(|t| (x + 105.0 * t, y + high * (t * 34.0).sin())).collect() };
        let ring = |x: f32, y: f32, r: f32, n: i32| -> Vec<_> { (0..n).map(|i| i as f32 * 0.35).map(|a| (x + r * a.cos(), y + r * 0.8 * a.sin())).collect() };
        let t = std::time::Instant::now();
        line(Some("镉黄"), 13.0, &zigzag(30.0, 48.0, 16.0));
        line(Some("酞菁蓝"), 13.0, &zigzag(115.0, 50.0, 16.0));
        line(Some("钛白"), 13.0, &zigzag(275.0, 48.0, 16.0));
        line(Some("茜红"), 11.0, &zigzag(295.0, 52.0, 12.0));
        line(Some("镉红"), 16.0, &[(30.0, 120.0), (90.0, 112.0), (200.0, 124.0)]);
        line(Some("土黄"), 9.0, &[(30.0, 155.0), (120.0, 150.0), (520.0, 158.0)]);
        for (i, n) in ["钛白", "柠檬黄", "镉红", "熟赭", "群青", "翠绿", "象牙黑"].into_iter().enumerate() {
            line(Some(n), 6.0, &[(430.0 + 15.0 * i as f32, 22.0)]);
        }
        line(Some("群青"), 14.0, &[(260.0, 118.0), (330.0, 110.0)]);
        line(Some("钛白"), 14.0, &[(320.0, 122.0), (400.0, 114.0)]);
        line(None, 14.0, &ring(325.0, 118.0, 26.0, 60));
        line(Some("柠檬黄"), 20.0, &[(460.0, 80.0)]);
        line(Some("酞菁蓝"), 16.0, &[(490.0, 105.0)]);
        line(None, 12.0, &ring(475.0, 92.0, 14.0, 26));
        line(Some("茜红"), 26.0, &[(40.0, 215.0), (180.0, 200.0), (180.0, 235.0), (40.0, 250.0), (50.0, 285.0), (180.0, 270.0)]);
        line(Some("钛白"), 12.0, &[(60.0, 190.0), (90.0, 240.0), (160.0, 300.0)]);
        line(Some("群青"), 10.0, &(0..=80).map(|i| i as f32 / 80.0).map(|t| (220.0 + 300.0 * t, 245.0 + 45.0 * (t * 20.0).sin())).collect::<Vec<_>>());
        line(Some("熟赭"), 5.0, &[(230.0, 190.0), (300.0, 200.0), (380.0, 186.0), (520.0, 200.0)]);
        let drawn = t.elapsed();
        for (name, base) in [("oil_dark", 0.12), ("oil_light", 0.62)] {
            let t = std::time::Instant::now();
            let px = o.draw([0, 0, 544, 320], base);
            println!("油彩：所有筆觸 {drawn:.0?}，整面上色 {:.1?}", t.elapsed());
            shot(name, 544, 320, px);
        }
    }

    #[test]
    fn water_surface() {
        let mut s = water::Water::default();
        s.grow(362, 212);
        s.zoom(1.5);
        let line = |s: &mut water::Water, paint: Option<&str>, r: f32, wet: f32, path: &[(f32, f32)]| {
            s.press(path[0], r, paint.map(named), wet);
            path[1..].iter().for_each(|p| s.drag(*p));
            s.release();
        };
        let steps = |s: &mut water::Water, n: usize| (0..n).take_while(|_| s.run(1)).count();
        let save = |s: &mut water::Water, name: &str| {
            s.repaint();
            let ([_, _, w, h], px) = s.picture().unwrap();
            shot(name, w, h, px.iter().map(|c| [c.r(), c.g(), c.b()]).collect());
        };
        for (i, n) in ["群青", "熟赭", "酞菁蓝", "茜红", "翠绿", "熟褐"].into_iter().enumerate() {
            let x = 22.0 + i as f32 * 58.0;
            line(&mut s, Some(n), 13.0, 0.45, &[(x, 22.0), (x + 28.0, 26.0), (x, 34.0), (x + 28.0, 40.0)]);
        }
        line(&mut s, Some("镉黄"), 16.0, 0.55, &[(24.0, 85.0), (70.0, 80.0)]);
        line(&mut s, Some("酞菁蓝"), 16.0, 0.55, &[(88.0, 82.0), (130.0, 88.0)]);
        line(&mut s, Some("群青"), 22.0, 0.7, &[(175.0, 85.0), (250.0, 85.0)]);
        line(&mut s, Some("茜红"), 13.0, 0.5, &[(290.0, 80.0), (345.0, 88.0)]);
        line(&mut s, Some("酞菁蓝"), 11.0, 0.08, &[(20.0, 125.0), (170.0, 122.0)]);
        line(&mut s, Some("镉红"), 7.0, 0.5, &[(190.0, 122.0), (345.0, 126.0)]);
        steps(&mut s, 90);
        line(&mut s, Some("茜红"), 5.0, 0.4, &[(232.0, 78.0), (245.0, 95.0)]);
        steps(&mut s, 60);
        save(&mut s, "water_wet");
        steps(&mut s, 330);
        line(&mut s, None, 5.0, 1.0, &[(318.0, 84.0)]);
        line(&mut s, None, 5.0, 1.0, &[(200.0, 82.0)]);
        let t = std::time::Instant::now();
        let n = steps(&mut s, usize::MAX);
        println!("水彩：每步 {:.2?}", t.elapsed() / n.max(1) as u32);
        // 乾了再疊色
        line(&mut s, Some("镉黄"), 12.0, 0.5, &[(20.0, 165.0), (345.0, 161.0)]);
        steps(&mut s, usize::MAX);
        for (i, n) in ["酞菁蓝", "群青", "茜红", "熟赭", "翠绿"].into_iter().enumerate() {
            let x = 50.0 + i as f32 * 65.0;
            line(&mut s, Some(n), 11.0, 0.5, &[(x, 150.0), (x + 6.0, 195.0)]);
        }
        steps(&mut s, usize::MAX);
        save(&mut s, "water_dry");
    }
}
