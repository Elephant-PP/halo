//! Win32 小工具：視窗、螢幕像素、按鍵、行程記憶體。

use crate::color::Rgb;
use std::{ffi::c_void, mem, ptr};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{Diagnostics::Debug::*, LibraryLoader::GetModuleHandleW, Memory::*, ProcessStatus::*, Threading::*},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

// ---------------------------------------------------------------- 視窗

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Window(pub HWND);
unsafe impl Send for Window {}

impl Window {
    pub fn foreground() -> Option<Self> {
        Self::some(unsafe { GetForegroundWindow() })
    }
    fn some(h: HWND) -> Option<Self> {
        (!h.is_null()).then_some(Self(h))
    }
    /// 滑鼠座標下最外層的視窗。
    pub fn at((x, y): (i32, i32)) -> Option<Self> {
        unsafe { Self::some(GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT)) }
    }
    pub fn title(self) -> String {
        let mut b = [0u16; 512];
        let n = unsafe { GetWindowTextW(self.0, b.as_mut_ptr(), b.len() as i32) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    }
    pub fn class(self) -> String {
        let mut b = [0u16; 256];
        let n = unsafe { GetClassNameW(self.0, b.as_mut_ptr(), b.len() as i32) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    }
    pub fn pid(self) -> u32 {
        let mut p = 0;
        unsafe { GetWindowThreadProcessId(self.0, &mut p) };
        p
    }
    /// 小寫的執行檔名，例如 `sai2.exe`。
    pub fn exe(self) -> String {
        exe_name(self.pid())
    }
    pub fn rect(self) -> Option<RECT> {
        let mut r = unsafe { mem::zeroed() };
        (unsafe { GetWindowRect(self.0, &mut r) } != 0).then_some(r)
    }
    pub fn minimized(self) -> bool {
        unsafe { IsIconic(self.0) != 0 }
    }
    pub fn show(self, cmd: SHOW_WINDOW_CMD) {
        unsafe { ShowWindow(self.0, cmd) };
    }
    pub fn focus(self) -> bool {
        unsafe { SetForegroundWindow(self.0) != 0 }
    }
    pub fn exists(self) -> bool {
        unsafe { IsWindow(self.0) != 0 }
    }
    pub fn visible(self) -> bool {
        unsafe { IsWindowVisible(self.0) != 0 }
    }
    /// 內容區的螢幕座標。
    pub fn client(self) -> Option<RECT> {
        unsafe {
            let (mut r, mut o) = (mem::zeroed(), POINT { x: 0, y: 0 });
            (GetClientRect(self.0, &mut r) != 0 && ClientToScreen(self.0, &mut o) != 0)
                .then_some(RECT { left: o.x, top: o.y, right: o.x + r.right, bottom: o.y + r.bottom })
        }
    }
    /// 最大的可見子視窗，太小的不算。
    pub fn largest_child(self) -> Option<RECT> {
        let size = |r: &RECT| (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
        let (mut h, mut best) = (ptr::null_mut(), None::<RECT>);
        while let Some(w) = Self::some(unsafe { FindWindowExW(self.0, h, ptr::null(), ptr::null()) }) {
            h = w.0;
            if let Some(r) = w.rect().filter(|r| w.visible() && best.is_none_or(|b| size(r) > size(&b))) {
                best = Some(r);
            }
        }
        best.filter(|r| size(r) * 5 > self.rect().map_or(0, |w| size(&w)))
    }
    /// 程式的主框架：可以最大化、沒有擁有者，排除啟動畫面和對話框。
    pub fn is_main_frame(self) -> bool {
        unsafe { GetWindow(self.0, GW_OWNER).is_null() && GetWindowLongPtrW(self.0, GWL_STYLE) as u32 & WS_MAXIMIZEBOX != 0 }
    }
    pub fn has_ex_style(self, bits: WINDOW_EX_STYLE) -> bool {
        unsafe { GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32 & bits != 0 }
    }
    pub fn change_ex_style(self, add: WINDOW_EX_STYLE, remove: WINDOW_EX_STYLE) {
        unsafe { SetWindowLongPtrW(self.0, GWL_EXSTYLE, (GetWindowLongPtrW(self.0, GWL_EXSTYLE) as u32 & !remove | add) as isize) };
    }
    /// 上一層的視窗。
    pub fn above(self) -> Option<Self> {
        Self::some(unsafe { GetWindow(self.0, GW_HWNDPREV) })
    }
    fn order(self, after: HWND) {
        unsafe { SetWindowPos(self.0, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS) };
    }
    pub fn set_topmost(self, on: bool) {
        self.order(if on { HWND_TOPMOST } else { HWND_NOTOPMOST });
    }
    /// 排在 `w` 的下一層；`None` 是一般視窗的最上層。
    pub fn insert_after(self, w: Option<Self>) {
        self.order(w.map_or(HWND_TOP, |w| w.0));
    }
    /// `later` 為真時不等待視窗所屬的執行緒處理完。
    pub fn set_rect(self, r: &RECT, later: bool) {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | if later { SWP_ASYNCWINDOWPOS } else { 0 };
        unsafe { SetWindowPos(self.0, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, flags) };
    }
    /// 要求整個視窗（含子控制項）重畫。
    pub fn redraw(self) {
        unsafe { RedrawWindow(self.0, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN) };
    }
    pub fn square_corners(self, square: bool) {
        let v = if square { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
        unsafe { DwmSetWindowAttribute(self.0, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &v as *const _ as _, 4) };
    }

    /// 本程式自己的視窗，還沒顯示也找得到。
    pub fn own(title: &str) -> Option<Self> {
        Self::titled(title, |w| w.pid() == std::process::id())
    }

    /// 依標題找視窗，隱藏中的也算。
    pub fn titled(title: &str, pred: impl Fn(Self) -> bool) -> Option<Self> {
        let t = wide(title);
        let mut h = ptr::null_mut();
        loop {
            h = unsafe { FindWindowExW(ptr::null_mut(), h, ptr::null(), t.as_ptr()) };
            let w = Self::some(h)?;
            if pred(w) {
                return Some(w);
            }
        }
    }

    /// 移到上次的位置（螢幕像素）；那裡已經沒有螢幕就不動。
    pub fn restore(self, [x, y, w, h]: [i32; 4]) {
        // 標題列要有一段落在螢幕內，否則使用者抓不到視窗
        let bar = RECT { left: x + 20, top: y, right: x + w - 20, bottom: y + 24 };
        unsafe {
            if w >= 120 && h >= 120 && !MonitorFromRect(&bar, MONITOR_DEFAULTTONULL).is_null() {
                SetWindowPos(self.0, ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    /// 由前到後列出可見的頂層視窗。
    pub fn all() -> Vec<Self> {
        unsafe extern "system" fn add(h: HWND, out: LPARAM) -> BOOL {
            if IsWindowVisible(h) != 0 {
                (*(out as *mut Vec<Window>)).push(Window(h));
            }
            1
        }
        let mut v: Vec<Self> = vec![];
        unsafe { EnumWindows(Some(add), &mut v as *mut _ as LPARAM) };
        v
    }
    /// 符合條件的視窗中最大的一個，通常就是主視窗。
    pub fn largest(pred: impl Fn(Self) -> bool) -> Option<Self> {
        let area = |w: &Self| w.rect().map_or(0, |r| (r.right - r.left) as i64 * (r.bottom - r.top) as i64);
        Self::all().into_iter().filter(|w| pred(*w)).max_by_key(area)
    }
    pub fn main_of(exe: &str) -> Option<Self> {
        Self::largest(|w| w.exe() == exe)
    }
}

pub fn exe_name(pid: u32) -> String {
    let Some(p) = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return String::new() };
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    if unsafe { QueryFullProcessImageNameW(p.0, 0, b.as_mut_ptr(), &mut n) } == 0 {
        return String::new();
    }
    let path = String::from_utf16_lossy(&b[..n as usize]);
    path.rsplit('\\').next().unwrap_or_default().to_lowercase()
}

// ---------------------------------------------------------------- 螢幕

pub fn pixel((x, y): (i32, i32)) -> Option<Rgb> {
    unsafe {
        let dc = GetDC(ptr::null_mut());
        let c = GetPixel(dc, x, y);
        ReleaseDC(ptr::null_mut(), dc);
        (c != CLR_INVALID).then_some([c as u8, (c >> 8) as u8, (c >> 16) as u8])
    }
}

/// 擷取螢幕矩形為灰階，供 QR code 辨識。
pub fn capture_luma(r: RECT) -> Option<(usize, usize, Vec<u8>)> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 || w > 32767 || h > 32767 {
        return None;
    }
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    let ok = unsafe {
        let screen = GetDC(ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, bmp as _);
        let copied = BitBlt(dc, 0, 0, w, h, screen, r.left, r.top, SRCCOPY);
        SelectObject(dc, old);
        let mut info: BITMAPINFO = mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32,
            ..mem::zeroed()
        };
        let lines = GetDIBits(dc, bmp, 0, h as u32, buf.as_mut_ptr() as _, &mut info, DIB_RGB_COLORS);
        DeleteObject(bmp as _);
        DeleteDC(dc);
        ReleaseDC(ptr::null_mut(), screen);
        copied != 0 && lines == h
    };
    ok.then(|| {
        let luma = buf.chunks_exact(4)
            .map(|p| ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8)
            .collect();
        (w as usize, h as usize, luma)
    })
}

pub fn virtual_screen() -> RECT {
    unsafe {
        let [x, y, w, h] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|i| GetSystemMetrics(i));
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }
}

/// 視窗所在螢幕扣掉工作列後的範圍。
pub fn work_area(w: Window) -> RECT {
    unsafe {
        let mut i: MONITORINFO = mem::zeroed();
        i.cbSize = mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(w.0, MONITOR_DEFAULTTONEAREST), &mut i);
        i.rcWork
    }
}

/// 在滑鼠下方蓋一小塊純色，讓繪畫軟體的「屏幕拾色」吸到精確的顏色。
/// 不搶焦點、滑鼠可穿透，物件釋放時自動消失。
pub struct Chip(HWND, HBRUSH);

impl Chip {
    pub fn show((x, y): (i32, i32), [r, g, b]: Rgb) -> Self {
        const R: i32 = 9;
        unsafe {
            let class = wide("HaloChip");
            let brush = CreateSolidBrush(r as u32 | (g as u32) << 8 | (b as u32) << 16);
            let inst = GetModuleHandleW(ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(DefWindowProcW), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
            RegisterClassW(&wc); // 重複註冊會失敗，無妨
            let h = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                class.as_ptr(), ptr::null(), WS_POPUP, x - R, y - R, R * 2 + 1, R * 2 + 1,
                ptr::null_mut(), ptr::null_mut(), inst, ptr::null(),
            );
            SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
            ShowWindow(h, SW_SHOWNOACTIVATE);
            let dc = GetDC(h);
            FillRect(dc, &RECT { left: 0, top: 0, right: R * 2 + 1, bottom: R * 2 + 1 }, brush);
            ReleaseDC(h, dc);
            GdiFlush();
            DwmFlush();
            Self(h, brush)
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
            DeleteObject(self.1 as _);
        }
    }
}

// ---------------------------------------------------------------- 按鍵

/// 送出 Ctrl+Shift+Alt+`key`。使用者正按著的修飾鍵不重複按、也不替他放開。
pub fn send_chord(key: u8) -> bool {
    let mods = [VK_CONTROL, VK_SHIFT, VK_MENU];
    let need: Vec<VIRTUAL_KEY> =
        mods.into_iter().filter(|k| unsafe { GetAsyncKeyState(*k as i32) } >= 0).collect();
    let ev = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let seq: Vec<INPUT> = need.iter().map(|k| ev(*k, false))
        .chain([ev(key as VIRTUAL_KEY, false), ev(key as VIRTUAL_KEY, true)])
        .chain(need.iter().rev().map(|k| ev(*k, true)))
        .collect();
    unsafe { SendInput(seq.len() as u32, seq.as_ptr(), mem::size_of::<INPUT>() as i32) == seq.len() as u32 }
}

// ---------------------------------------------------------------- 行程記憶體

struct Handle(HANDLE);
impl Handle {
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Self> {
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Self(h))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// 已開啟的繪畫軟體行程與它的主模組。
pub struct Process {
    h: Handle,
    pub pid: u32,
    pub base: usize,
    size: usize,
}

impl Process {
    pub fn open(pid: u32) -> Option<Self> {
        let h = Handle::open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION)?;
        unsafe {
            let mut module = ptr::null_mut();
            let mut need = 0;
            let mut info: MODULEINFO = mem::zeroed();
            // 清單第一個就是 exe 本身；LIST_MODULES_ALL 讓 32 位元的 SAI1 也能用
            if EnumProcessModulesEx(h.0, &mut module, mem::size_of::<HMODULE>() as u32, &mut need, LIST_MODULES_ALL) == 0
                || GetModuleInformation(h.0, module, &mut info, mem::size_of::<MODULEINFO>() as u32) == 0
            {
                return None;
            }
            Some(Self { h, pid, base: info.lpBaseOfDll as usize, size: info.SizeOfImage as usize })
        }
    }

    pub fn alive(&self) -> bool {
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.h.0, &mut code) != 0 && code == STILL_ACTIVE as u32 }
    }

    pub fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
        let mut n = 0;
        unsafe { ReadProcessMemory(self.h.0, addr as *const c_void, buf.as_mut_ptr() as _, buf.len(), &mut n) != 0 && n == buf.len() }
    }

    pub fn write(&self, addr: usize, buf: &[u8]) -> bool {
        let mut n = 0;
        unsafe { WriteProcessMemory(self.h.0, addr as *const c_void, buf.as_ptr() as _, buf.len(), &mut n) != 0 && n == buf.len() }
    }

    /// 辨識程式版本：連結時間 + 映像大小。換了版本，位移就不能再用。
    pub fn stamp(&self) -> String {
        let mut b = [0u8; 4];
        let mut time = 0;
        if self.read(self.base + 0x3C, &mut b) && self.read(self.base + u32::from_le_bytes(b) as usize + 8, &mut b) {
            time = u32::from_le_bytes(b);
        }
        format!("{time:08X}-{:X}", self.size)
    }

    /// 主模組中可寫入的區段（全域變數所在），回傳（相對位移, 內容）。
    pub fn globals(&self) -> Vec<(usize, Vec<u8>)> {
        let mut out = vec![];
        let (mut addr, end) = (self.base, self.base + self.size);
        while addr < end {
            let mut m: MEMORY_BASIC_INFORMATION = unsafe { mem::zeroed() };
            if unsafe { VirtualQueryEx(self.h.0, addr as _, &mut m, mem::size_of_val(&m)) } == 0 || m.RegionSize == 0 {
                break;
            }
            let start = m.BaseAddress as usize;
            let len = m.RegionSize.min(end.saturating_sub(start));
            let writable = m.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY) != 0;
            if m.State == MEM_COMMIT && writable && m.Protect & PAGE_GUARD == 0 {
                let mut buf = vec![0; len];
                if self.read(start, &mut buf) {
                    out.push((start - self.base, buf));
                }
            }
            addr = start + m.RegionSize;
        }
        out
    }
}
