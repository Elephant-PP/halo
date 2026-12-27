//! 配色與明暗階梯。都在 OKLCH 裡計算：配色只轉色相，亮度感不變。

use crate::color::{clamp_to_gamut, l_to_lr, lr_to_l, max_chroma, Lch};

pub struct Scheme {
    pub name: &'static str,
    /// 相對目前色相的角度；一定包含 0（原色）。
    pub angles: &'static [f64],
}

pub const SCHEMES: &[Scheme] = &[
    Scheme { name: "互补", angles: &[0.0, 180.0] },
    Scheme { name: "分裂互补", angles: &[0.0, 150.0, 210.0] },
    Scheme { name: "类似", angles: &[-40.0, -20.0, 0.0, 20.0, 40.0] },
    Scheme { name: "三角", angles: &[0.0, 120.0, 240.0] },
    Scheme { name: "四角", angles: &[0.0, 90.0, 180.0, 270.0] },
];

impl Scheme {
    pub fn colors(&self, base: Lch) -> Vec<Lch> {
        self.angles
            .iter()
            .map(|a| clamp_to_gamut(Lch::new(base.l, base.c, base.h + a)))
            .collect()
    }
}

/// 同色相的明暗階梯，由暗到亮，亮度在視覺上等距。
/// 彩度依「目前顏色佔該亮度可用彩度的比例」縮放，所以兩端不會變髒或過曝。
pub fn ramp(base: Lch, steps: usize) -> Vec<Lch> {
    let room = max_chroma(base.l, base.h);
    let ratio = if room > 1e-6 { (base.c / room).min(1.0) } else { 0.0 };
    // 黑白本身沒有可用彩度，彩度比例無從得知，維持灰階。
    let (lo, hi) = (l_to_lr(0.16), l_to_lr(0.97));
    (0..steps)
        .map(|i| {
            let t = if steps > 1 { i as f64 / (steps - 1) as f64 } else { 0.5 };
            let l = lr_to_l(lo + (hi - lo) * t);
            let c = (max_chroma(l, base.h) * ratio).min(base.c.max(0.02) * 1.35);
            Lch { l, c: if ratio == 0.0 { 0.0 } else { c }, h: base.h }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{from_rgb, in_gamut, to_rgb};

    #[test]
    fn schemes_keep_lightness_and_include_base() {
        let base = from_rgb([200, 80, 60]);
        for s in SCHEMES {
            let colors = s.colors(base);
            assert_eq!(colors.len(), s.angles.len());
            assert!(colors.iter().any(|c| to_rgb(*c) == [200, 80, 60]), "{}", s.name);
            for c in colors {
                assert!(in_gamut(c));
                assert_eq!(c.l, base.l);
                assert!((0.0..360.0).contains(&c.h));
            }
        }
    }

    #[test]
    fn ramp_rises_in_even_steps_with_one_hue() {
        for rgb in [[200, 80, 60], [20, 40, 200], [250, 240, 90], [128; 3], [0; 3], [255; 3]] {
            let base = from_rgb(rgb);
            let r = ramp(base, 9);
            assert_eq!(r.len(), 9);
            let steps: Vec<f64> = r.windows(2).map(|w| l_to_lr(w[1].l) - l_to_lr(w[0].l)).collect();
            assert!(steps.iter().all(|s| *s > 0.0 && (s - steps[0]).abs() < 1e-9));
            assert!(r.iter().all(|c| in_gamut(*c) && c.h == base.h));
        }
        assert!(ramp(from_rgb([128; 3]), 9).iter().all(|c| c.c == 0.0));
    }
}
