//! 自己繪製的小視窗共用的畫布與配色，和取色器的介面一致。

use crate::{color::Rgb, lang, win::wide};
use std::{mem, ptr, sync::OnceLock};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*};

pub struct Theme { pub bg: u8, pub raised: u8, pub hover: u8, pub edge: u8, pub text: u8, pub strong: u8, pub muted: u8, pub deep: u8, pub on: u8, pub warn: Rgb }

impl Theme {
    pub fn of(dark: bool) -> Self {
        if dark {
            Theme { bg: 32, raised: 50, hover: 66, edge: 74, text: 206, strong: 244, muted: 150, deep: 22, on: 96, warn: [226, 176, 104] }
        } else {
            Theme { bg: 236, raised: 218, hover: 204, edge: 176, text: 52, strong: 12, muted: 96, deep: 250, on: 172, warn: [140, 82, 10] }
        }
    }
}

/// 系統的圖示字型；Windows 11 與 Windows 10 的名稱不同，都沒有時不畫圖示。
pub fn icon_font() -> Option<&'static str> {
    static FONT: OnceLock<Option<&'static str>> = OnceLock::new();
    *FONT.get_or_init(|| ["Segoe Fluent Icons", "Segoe MDL2 Assets"].into_iter().find(|name| unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        let font = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0, 0, 0, wide(name).as_ptr());
        let old = SelectObject(dc, font as _);
        let mut b = [0u16; 64];
        let n = GetTextFaceW(dc, b.len() as i32, b.as_mut_ptr());
        SelectObject(dc, old);
        DeleteObject(font as _);
        DeleteDC(dc);
        String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]) == *name
    }))
}

/// 32 位元點陣圖。圓角自己算反鋸齒，文字交給 GDI。座標都是 96 DPI 的邏輯單位。
pub struct Canvas { pub dc: HDC, bmp: HBITMAP, old: HGDIOBJ, px: *mut u32, pub w: i32, pub h: i32, pub dpi: i32 }

impl Canvas {
    pub fn new(w: i32, h: i32, dpi: i32) -> Self {
        let (w, h) = (w * dpi / 96, h * dpi / 96);
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            let mut bi: BITMAPINFO = mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..mem::zeroed() };
            let mut bits = ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            assert!(!bits.is_null(), "無法建立點陣圖");
            let old = SelectObject(dc, bmp as _);
            SetBkMode(dc, TRANSPARENT as i32);
            Self { dc, bmp, old, px: bits as _, w, h, dpi }
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // GDI 可能還有沒畫完的文字
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.px, (self.w * self.h) as usize)
        }
    }

    pub fn s(&self, v: i32) -> f32 {
        v as f32 * self.dpi as f32 / 96.0
    }

    pub fn fill(&mut self, c: Rgb) {
        self.pixels().fill(u32::from_be_bytes([0, c[0], c[1], c[2]]));
    }

    pub fn blend(&mut self, x: i32, y: i32, c: Rgb, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let p = unsafe { &mut *self.px.add((y * self.w + x) as usize) };
        let [_, r, g, b] = p.to_be_bytes();
        let m = |old: u8, new: u8| (old as f32 + (new as f32 - old as f32) * a.min(1.0)).round() as u8;
        *p = u32::from_be_bytes([0, m(r, c[0]), m(g, c[1]), m(b, c[2])]);
    }

    /// 依「到圖形邊緣的距離」上色，負值在裡面。
    pub fn shape(&mut self, [l, t, r, b]: [f32; 4], c: Rgb, dist: impl Fn(f32, f32) -> f32) {
        unsafe { GdiFlush() };
        for y in t.floor() as i32 - 1..=b.ceil() as i32 {
            for x in l.floor() as i32 - 1..=r.ceil() as i32 {
                self.blend(x, y, c, 0.5 - dist(x as f32 + 0.5, y as f32 + 0.5));
            }
        }
    }

    pub fn rounded(&mut self, [x, y, w, h]: [i32; 4], radius: i32, fill: Rgb, edge: Option<Rgb>) {
        let (l, t, r, b) = (self.s(x).round(), self.s(y).round(), self.s(x + w).round(), self.s(y + h).round());
        let rad = self.s(radius);
        let dist = move |inset: f32| move |px: f32, py: f32| {
            let (hw, hh, k) = ((r - l) / 2.0 - inset, (b - t) / 2.0 - inset, (rad - inset).max(0.0));
            let dx = (px - (l + r) / 2.0).abs() - hw + k;
            let dy = (py - (t + b) / 2.0).abs() - hh + k;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - k
        };
        if let Some(e) = edge {
            self.shape([l, t, r, b], e, dist(0.0));
        }
        let line = if edge.is_some() { self.s(1).round().max(1.0) } else { 0.0 };
        self.shape([l, t, r, b], fill, dist(line));
    }

    pub fn cross(&mut self, [x, y, w, h]: [i32; 4], c: Rgb) {
        let (cx, cy) = (self.s(2 * x + w) / 2.0, self.s(2 * y + h) / 2.0);
        let (arm, half) = (self.s(5), self.dpi as f32 / 96.0 * 0.65);
        self.shape([cx - arm - 1.0, cy - arm - 1.0, cx + arm + 1.0, cy + arm + 1.0], c, |px, py| {
            let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
            let along = ((dx + dy) / 2.0).min(arm);
            (dx - along).hypot(dy - along) - half
        });
    }

    pub fn ring(&mut self, x: i32, y: i32, n: i32) {
        let (x, y, n) = (self.s(x) as i32, self.s(y) as i32, self.s(n) as i32);
        for (i, p) in crate::icon::ring(n as u32).chunks_exact(4).enumerate() {
            self.blend(x + i as i32 % n, y + i as i32 / n, [p[0], p[1], p[2]], p[3] as f32 / 255.0);
        }
    }

    pub fn with_font<T>(&self, size: i32, bold: bool, f: impl FnOnce(HDC) -> T) -> T {
        unsafe {
            let font = CreateFontW(-(size * self.dpi / 96), 0, 0, 0, if bold { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as _,
                OUT_DEFAULT_PRECIS as _, CLIP_DEFAULT_PRECIS as _, CLEARTYPE_QUALITY as _, 0, wide(lang::now().face()).as_ptr());
            let old = SelectObject(self.dc, font as _);
            let out = f(self.dc);
            SelectObject(self.dc, old);
            DeleteObject(font as _);
            out
        }
    }

    pub fn draw(&self, s: &str, [x, y, w, h]: [i32; 4], size: i32, bold: bool, c: Rgb, flags: u32) -> i32 {
        let mut r = RECT { left: self.s(x) as i32, top: self.s(y) as i32, right: self.s(x + w) as i32, bottom: self.s(y + h) as i32 };
        let top = r.top;
        self.with_font(size, bold, |dc| unsafe {
            SetTextColor(dc, u32::from_le_bytes([c[0], c[1], c[2], 0]));
            DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, flags | DT_NOPREFIX);
        });
        r.bottom - top
    }

    pub fn text(&self, s: &str, r: [i32; 4], size: i32, bold: bool, c: Rgb, align: u32) {
        self.draw(s, r, size, bold, c, align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    }

    pub fn paragraph(&self, s: &str, r: [i32; 4], size: i32, c: Rgb) {
        self.draw(s, r, size, false, c, DT_WORDBREAK);
    }

    /// 折行後的高度（邏輯單位）
    pub fn measure(&self, s: &str, width: i32, size: i32) -> i32 {
        (self.draw(s, [0, 0, width, 0], size, false, [0; 3], DT_WORDBREAK | DT_CALCRECT) * 96 + self.dpi - 1) / self.dpi
    }

    pub fn width(&self, s: &str, size: i32) -> i32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        let mut z = SIZE { cx: 0, cy: 0 };
        self.with_font(size, true, |dc| unsafe { GetTextExtentPoint32W(dc, w.as_ptr(), w.len() as i32, &mut z) });
        (z.cx * 96 + self.dpi - 1) / self.dpi
    }

    /// 圖示字型裡的一個圖示，置中。
    pub fn icon(&self, ch: char, [x, y, w, h]: [i32; 4], size: i32, c: Rgb) {
        let Some(name) = icon_font() else { return };
        let mut r = RECT { left: self.s(x) as i32, top: self.s(y) as i32, right: self.s(x + w) as i32, bottom: self.s(y + h) as i32 };
        unsafe {
            let font = CreateFontW(-(size * self.dpi / 96), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as _, OUT_DEFAULT_PRECIS as _,
                CLIP_DEFAULT_PRECIS as _, ANTIALIASED_QUALITY as _, 0, wide(name).as_ptr());
            let old = SelectObject(self.dc, font as _);
            SetTextColor(self.dc, u32::from_le_bytes([c[0], c[1], c[2], 0]));
            DrawTextW(self.dc, wide(&ch.to_string()).as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(self.dc, old);
            DeleteObject(font as _);
        }
    }

    /// 圓點；`half` 為真時只塗右半邊，左半邊留線框。座標與半徑都是邏輯單位。
    pub fn dot(&mut self, (cx, cy): (f32, f32), r: f32, c: Rgb, edge: Option<Rgb>, half: bool) {
        let k = self.dpi as f32 / 96.0;
        let (cx, cy, r, line) = (cx * k, cy * k, r * k, 1.25 * k);
        let area = [cx - r, cy - r, cx + r, cy + r];
        if let Some(e) = edge {
            self.shape(area, e, |x, y| (x - cx).hypot(y - cy) - r);
        }
        let inner = if edge.is_some() { r - k } else { r };
        self.shape(area, c, |x, y| {
            let d = (x - cx).hypot(y - cy) - inner;
            if half { d.max((d + line).abs().min(cx - x) - if x < cx { line * 0.5 } else { 0.0 }) } else { d }
        });
    }

    /// 直接指定每個像素的顏色；`f` 收到區域內 0..1 的位置，回傳 None 的地方不畫。
    pub fn each(&mut self, [x, y, w, h]: [i32; 4], radius: i32, f: impl Fn(f32, f32) -> Option<Rgb>) {
        let (l, t, r, b) = (self.s(x).round(), self.s(y).round(), self.s(x + w).round(), self.s(y + h).round());
        let rad = self.s(radius);
        for py in t as i32..b as i32 {
            for px in l as i32..r as i32 {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                let (dx, dy) = ((l + rad - cx).max(cx - r + rad).max(0.0), (t + rad - cy).max(cy - b + rad).max(0.0));
                let a = 0.5 - (dx.hypot(dy) - rad);
                if a > 0.0 {
                    if let Some(c) = f((cx - l) / (r - l), (cy - t) / (b - t)) {
                        self.blend(px, py, c, a);
                    }
                }
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp as _);
            DeleteDC(self.dc);
        }
    }
}
