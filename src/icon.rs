//! 圖示直接由程式產生：OKLCH 色相環，邊緣反鋸齒。

use crate::color::{clamp_to_gamut, to_rgb, Lch};

/// 回傳 n×n 的 RGBA（未預乘）。
pub fn ring(n: u32) -> Vec<u8> {
    let c = n as f64 / 2.0;
    let (outer, inner) = (c - 1.0, c * 0.52);
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f64 + 0.5 - c, c - y as f64 - 0.5);
            let d = dx.hypot(dy);
            let a = (outer - d + 0.5).clamp(0.0, 1.0) * (d - inner + 0.5).clamp(0.0, 1.0);
            let [r, g, b] = to_rgb(clamp_to_gamut(Lch::new(0.75, 0.14, dy.atan2(dx).to_degrees())));
            out.extend([r, g, b, (a * 255.0) as u8]);
        }
    }
    out
}
