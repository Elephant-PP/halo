//! 從 CSP 的「連接智慧型手機」視窗讀取 QR code。只在使用者按下連接時擷取一次畫面。

use super::protocol::{parse_qr, Pairing};
use crate::win::{capture_luma, virtual_screen, Window};
use windows_sys::Win32::Foundation::RECT;

pub fn scan() -> Result<Pairing, String> {
    let csp: Vec<Window> = Window::all().into_iter().filter(|w| w.exe() == "clipstudiopaint.exe").collect();
    if csp.is_empty() {
        return Err("CSP 未运行。请先打开 CSP".into());
    }
    let mut areas: Vec<RECT> = csp.iter().filter(|w| !w.minimized()).filter_map(|w| w.rect()).collect();
    // 小視窗先掃，QR code 視窗通常最小
    areas.sort_by_key(|r| (r.right - r.left) as i64 * (r.bottom - r.top) as i64);
    areas.push(virtual_screen());
    areas.into_iter().filter_map(capture_luma).find_map(|(w, h, luma)| decode(w, h, &luma))
        .ok_or_else(|| "没有找到二维码。请在 CSP 点击“文件 → 连接智能手机”，让二维码完整显示在屏幕上，再点连接".into())
}

fn decode(w: usize, h: usize, luma: &[u8]) -> Option<Pairing> {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    img.detect_grids().into_iter().find_map(|g| parse_qr(&g.decode().ok()?.1))
}
