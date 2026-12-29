//! OKLCH / sRGB / HSV 換算。所有計算都用 f64，8-bit 顏色往返不失真。

use std::sync::LazyLock;

pub type Rgb = [u8; 3];

/// 取色面板縱軸的彩度上限（sRGB 色域內最大約 0.323）。
pub const CHROMA_MAX: f64 = 0.33;
/// 彩度與亮度的比值最大約 0.69（純藍）。接近全黑時判定色域的容差會讓上限偏高，畫面板時用它擋住。
pub const DARK_LIMIT: f64 = 0.72;
/// 低於這個彩度時色相沒有意義，沿用上一次的色相。
pub const ACHROMATIC: f64 = 0.0015;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lch {
    pub l: f64,
    pub c: f64,
    /// 角度，0..360
    pub h: f64,
}

impl Lch {
    pub fn new(l: f64, c: f64, h: f64) -> Self {
        Self { l: l.clamp(0.0, 1.0), c: c.max(0.0), h: h.rem_euclid(360.0) }
    }
}

pub fn to_linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn to_gamma(v: f64) -> f64 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// 一個色相。先算好三角函數，同一個色相上要算很多顏色時就不用每次重來。
#[derive(Clone, Copy)]
pub struct Hue([f64; 3]);

impl Hue {
    pub fn new(h: f64) -> Self {
        let (sin, cos) = h.to_radians().sin_cos();
        Self([0.3963377774 * cos + 0.2158037573 * sin, -0.1055613458 * cos - 0.0638541728 * sin, -0.0894841775 * cos - 1.2914855480 * sin])
    }

    #[inline]
    fn linear(&self, l: f64, c: f64) -> [f64; 3] {
        let [l, m, s] = self.0.map(|k| {
            let v = l + k * c;
            v * v * v
        });
        [
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
        ]
    }

    fn holds(&self, l: f64, c: f64) -> bool {
        // 容差約為 1/8 個 8-bit 色階，避免純色因浮點誤差被判成超出色域。
        const EPS: f64 = 1e-4;
        l <= 1.0 + 1e-9 && self.linear(l, c).iter().all(|v| (-EPS..=1.0 + EPS).contains(v))
    }

    /// 這個亮度下，sRGB 能顯示的最大彩度。
    pub fn max_chroma(&self, l: f64) -> f64 {
        if l <= 0.0 || l >= 1.0 {
            return 0.0;
        }
        let (mut lo, mut hi) = (0.0, 0.4);
        for _ in 0..20 {
            let mid = (lo + hi) / 2.0;
            if self.holds(l, mid) { lo = mid } else { hi = mid }
        }
        lo
    }

    /// 已知在色域內時使用，省掉色域檢查（畫面板用）。
    pub fn rgb(&self, l: f64, c: f64) -> Rgb {
        self.linear(l, c).map(to_byte)
    }
}

/// 線性值換成 8-bit。結果和直接算 `to_gamma` 再四捨五入一樣，但不用算次方：
/// 先查表得到差不多的值，再和真正的分界比較。
#[inline]
pub fn to_byte(v: f64) -> u8 {
    const N: usize = 1024;
    // 每個 8-bit 值從哪個線性值開始，以及平方根每 1/N 對應的 8-bit 值
    static TABLE: LazyLock<([f64; 257], [u8; N + 1])> = LazyLock::new(|| {
        let starts = std::array::from_fn(|i| match i {
            0 => f64::NEG_INFINITY,
            256 => f64::INFINITY,
            _ => to_linear((i as f64 - 0.5) / 255.0),
        });
        (starts, std::array::from_fn(|i| (to_gamma((i as f64 / N as f64).powi(2)) * 255.0).round() as u8))
    });
    let (starts, near) = &*TABLE;
    let v = v.clamp(0.0, 1.0);
    let mut i = near[(v.sqrt() * N as f64) as usize] as usize;
    while v >= starts[i + 1] {
        i += 1;
    }
    while v < starts[i] {
        i -= 1;
    }
    i as u8
}

pub fn in_gamut(c: Lch) -> bool {
    Hue::new(c.h).holds(c.l, c.c)
}

/// 指定亮度與色相下，sRGB 能顯示的最大彩度。
pub fn max_chroma(l: f64, h: f64) -> f64 {
    Hue::new(h).max_chroma(l)
}

/// 超出色域時只降低彩度，保持亮度與色相不變。
pub fn clamp_to_gamut(c: Lch) -> Lch {
    if in_gamut(c) { c } else { Lch { c: max_chroma(c.l, c.h).min(c.c), ..c } }
}

pub fn to_rgb(c: Lch) -> Rgb {
    let c = clamp_to_gamut(c);
    Hue::new(c.h).rgb(c.l, c.c)
}

pub fn from_rgb(rgb: Rgb) -> Lch {
    let [r, g, b] = rgb.map(|v| to_linear(v as f64 / 255.0));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let ll = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let c = a.hypot(bb);
    if rgb[0] == rgb[1] && rgb[1] == rgb[2] {
        return Lch { l: ll.clamp(0.0, 1.0), c: 0.0, h: 0.0 };
    }
    Lch { l: ll.clamp(0.0, 1.0), c, h: bb.atan2(a).to_degrees().rem_euclid(360.0) }
}

const K1: f64 = 0.206;
const K2: f64 = 0.03;
const K3: f64 = (1.0 + K1) / (1.0 + K2);

/// OKLab 的 L 換成視覺上較均勻的 Lr，面板與滑桿的橫軸用它。
pub fn l_to_lr(l: f64) -> f64 {
    let t = K3 * l - K1;
    0.5 * (t + (t * t + 4.0 * K2 * K3 * l).sqrt())
}

pub fn lr_to_l(lr: f64) -> f64 {
    (lr * (lr + K1)) / (K3 * (lr + K2))
}

pub fn hex(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// 接受 `#RRGGBB`、`RRGGBB`、`#RGB`、`RGB`。
pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    match s.len() {
        6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
        3 => Some([(n >> 8) as u8 & 15, (n >> 4) as u8 & 15, n as u8 & 15].map(|v| v * 17)),
        _ => None,
    }
}

/// 各分量都在 0..1。
pub fn rgb_to_hsv(rgb: Rgb) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| v as f64 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max == 0.0 { 0.0 } else { d / max }, max]
}

pub fn hsv_to_rgb([h, s, v]: [f64; 3]) -> Rgb {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = h.fract();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let c = match h as u8 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 兩色是否只差在量化誤差（每個分量最多差 1）。
pub fn nearly_same(a: Rgb, b: Rgb) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_round_trips_exactly() {
        for r in (0..=255).step_by(5) {
            for g in (0..=255).step_by(5) {
                for b in (0..=255).step_by(5) {
                    let rgb = [r as u8, g as u8, b as u8];
                    assert_eq!(to_rgb(from_rgb(rgb)), rgb);
                    assert_eq!(hsv_to_rgb(rgb_to_hsv(rgb)), rgb);
                }
            }
        }
    }

    #[test]
    fn the_quick_encoder_matches_the_formula() {
        let slow = |v: f64| (to_gamma(v.clamp(0.0, 1.0)) * 255.0).round() as u8;
        for i in -2000..=202_000 {
            let v = i as f64 / 200_000.0 + 1.3e-9;
            assert_eq!(to_byte(v), slow(v), "{v}");
        }
        // 暗部一階只差很小的線性值，另外細看
        for i in 0..100_000 {
            let v = i as f64 * 1e-7;
            assert_eq!(to_byte(v), slow(v), "{v}");
        }
    }

    #[test]
    fn known_oklch_values() {
        // CSS Color 4 的公開參考值
        let red = from_rgb([255, 0, 0]);
        assert!((red.l - 0.62796).abs() < 1e-3 && (red.c - 0.25768).abs() < 1e-3);
        assert!((red.h - 29.234).abs() < 0.05);
        let blue = from_rgb([0, 0, 255]);
        assert!((blue.l - 0.45201).abs() < 1e-3 && (blue.h - 264.052).abs() < 0.05);
        assert!((from_rgb([255; 3]).l - 1.0).abs() < 1e-6);
    }

    #[test]
    fn gamut_mapping_keeps_lightness_and_hue() {
        for h in (0..360).step_by(15) {
            for l in [0.1, 0.35, 0.6, 0.85, 0.97] {
                let want = Lch::new(l, 0.33, h as f64);
                let got = clamp_to_gamut(want);
                assert!(in_gamut(got) && got.c < want.c);
                assert_eq!((got.l, got.h), (want.l, want.h));
                // 真正畫出來的 8-bit 顏色亮度也要一致
                assert!((from_rgb(to_rgb(want)).l - l).abs() < 0.006, "l={l} h={h}");
            }
        }
    }

    #[test]
    fn lr_is_inverse() {
        for i in 0..=100 {
            let l = i as f64 / 100.0;
            assert!((lr_to_l(l_to_lr(l)) - l).abs() < 1e-9);
        }
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex(" #ff8000 "), Some([255, 128, 0]));
        assert_eq!(parse_hex("f80"), Some([255, 136, 0]));
        assert_eq!(parse_hex("+12345"), None);
        assert_eq!(parse_hex("#12"), None);
        assert_eq!(parse_hex("颜色"), None);
        assert_eq!(parse_hex(&hex([1, 2, 254])), Some([1, 2, 254]));
    }
}
