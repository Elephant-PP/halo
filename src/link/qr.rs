//! 從 CSP 的「連接智慧型手機」視窗讀取二維碼。圖像只在本機辨識，不會存檔。

use super::{door::CSP, protocol::{parse_qr, Pairing}};
use crate::win::{capture_luma, virtual_screen, Window};
use std::collections::HashMap;
use windows_sys::Win32::Foundation::RECT;

/// 使用者按下「連接」：CSP 的視窗由小到大，再找不到就看整個螢幕。
pub fn scan() -> Option<Pairing> {
    let mut areas: Vec<RECT> = windows().into_iter().map(|(_, r)| r).collect();
    areas.push(virtual_screen());
    areas.into_iter().filter_map(capture_luma).find_map(|(w, h, luma)| decode(w, h, &luma))
}

/// CSP 看得見的視窗，小的在前；二維碼視窗通常最小。
fn windows() -> Vec<(Window, RECT)> {
    let mut v: Vec<(Window, RECT)> = Window::all().into_iter()
        .filter(|w| !w.minimized() && w.exe() == CSP)
        .filter_map(|w| Some((w, w.rect()?))).collect();
    v.sort_by_key(|(_, r)| (r.right - r.left) as i64 * (r.bottom - r.top) as i64);
    v
}

/// 自動尋找。畫面沒有變就不重新辨識；主視窗很大，隔幾次才看一次正中間。
#[derive(Default)]
pub struct Peek {
    seen: HashMap<isize, u64>,
    turn: u32,
}

impl Peek {
    const SMALLEST: i32 = 120;
    const LARGEST: i32 = 1200;

    pub fn look(&mut self) -> Option<Pairing> {
        self.turn = self.turn.wrapping_add(1);
        let all = windows();
        self.seen.retain(|h, _| all.iter().any(|(w, _)| w.0 as isize == *h));
        for (w, mut r) in all {
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            if width.min(height) < Self::SMALLEST {
                continue;
            }
            if width.max(height) > Self::LARGEST {
                if self.turn % 4 != 0 {
                    continue;
                }
                let middle = |a: i32, b: i32| {
                    let half = (b - a).min(Self::LARGEST) / 2;
                    ((a + b) / 2 - half, (a + b) / 2 + half)
                };
                (r.left, r.right) = middle(r.left, r.right);
                (r.top, r.bottom) = middle(r.top, r.bottom);
            }
            // 先看螢幕；被蓋住或讀不到螢幕時，直接向視窗要畫面
            let screen = capture_luma(r);
            let covered = || w.capture_luma().and_then(|(w, h, luma)| decode(w, h, &luma));
            let found = match screen {
                Some((_, _, luma)) if self.seen.insert(w.0 as isize, digest(&luma)) == Some(digest(&luma)) => continue,
                Some((width, height, luma)) => decode(width, height, &luma).or_else(covered),
                None => covered(),
            };
            if let Some(p) = found {
                self.seen.remove(&(w.0 as isize)); // 沒連成的話，下次再認一次
                return Some(p);
            }
        }
        None
    }
}

fn digest(b: &[u8]) -> u64 {
    b.chunks(8).fold(b.len() as u64, |h, c| {
        let mut v = [0; 8];
        v[..c.len()].copy_from_slice(c);
        (h.rotate_left(5) ^ u64::from_le_bytes(v)).wrapping_mul(0x517C_C1B7_2722_0A95)
    })
}

fn decode(w: usize, h: usize, luma: &[u8]) -> Option<Pairing> {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    img.detect_grids().into_iter().find_map(|g| parse_qr(&g.decode().ok()?.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OpenCV 產生的二維碼，內容與 CSP 的格式相同，45×45 格，每個字元四格。
    const CODE: &str = "fe48c4438bfc150f2d4c906e91380af4bb75f35d2cb5dba465f933aec14c747a8107faaaaaaaafe00e83139b00fbb83ff125562f6aaab8e3ede60e2e39bca1620b15eb4766cb2f11057849a001e45dbff867d09892946c9f553faedf3225405020c628f067c7bd7b3e58b572a1eb53a5c4ffdefd20f96c710c692c5faba7aaf4eb0d13811d9d15bfa93fe50fc185aa927889ec91495a4a7d41ebe9152c41b44adb741cd8eda9c30a0c6a7b85c5d212bc6453bb66629eb47749868f4adc526142de025c5b0cf314793f24f9b51afc24f980572c616c67faa6ea90ab5043ad1fb517bae9afc51f85d4a264fcbf2eb94cfd0a8305a2b23fb9cfeb1e0e22a90";

    #[test]
    fn reads_a_code_the_way_it_appears_on_screen() {
        let cells: Vec<bool> = CODE.chars().flat_map(|c| (0..4).rev().map(move |i| c.to_digit(16).unwrap() >> i & 1 == 1)).collect();
        for scale in [3, 4, 5] {
            // 對話框裡：周圍有灰底，碼不在正中間
            let (w, h) = (45 * scale + 170, 45 * scale + 130);
            let mut luma = vec![240u8; w * h];
            for y in 0..53 * scale {
                for x in 0..53 * scale {
                    let (cx, cy) = ((x / scale).wrapping_sub(4), (y / scale).wrapping_sub(4));
                    let dark = cx < 45 && cy < 45 && cells[cy * 45 + cx];
                    luma[(y + 30) * w + x + 60] = if dark { 20 } else { 255 };
                }
            }
            let p = decode(w, h, &luma).expect("認不出來");
            assert_eq!((p.port, p.password.as_str(), p.generation.as_str()), (32035, "PassWord1", "G#1:2022.12"), "{scale}");
        }
        assert!(decode(300, 200, &vec![255; 300 * 200]).is_none());
    }
}
