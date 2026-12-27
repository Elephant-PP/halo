//! 黑白濾鏡：用 Windows 放大鏡 API 把整個螢幕轉成灰階。
//! 由 Halo 選單或快捷鍵切換。

use crate::win::wide;
use std::{mem, ptr, sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}, thread::JoinHandle};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Magnification::*, WindowsAndMessaging::*},
};

const CLASS: &str = "MagMonitorHiddenClass";
const WM_TOGGLE: u32 = 0x8001;

fn matrix(gray: bool) -> MAGCOLOREFFECT {
    let mut m = [0f32; 25];
    if gray {
        for (row, w) in [0.299, 0.587, 0.114].into_iter().enumerate() {
            m[row * 5..row * 5 + 3].fill(w);
        }
        m[18] = 1.0;
        m[24] = 1.0;
    } else {
        for i in 0..5 {
            m[i * 6] = 1.0;
        }
    }
    MAGCOLOREFFECT { transform: m }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_TOGGLE => {
            let on = &*(GetWindowLongPtrW(h, GWLP_USERDATA) as *const AtomicBool);
            let next = !on.load(Ordering::Relaxed);
            if MagSetFullscreenColorEffect(&matrix(next)) != 0 {
                on.store(next, Ordering::Relaxed);
            }
            0
        }
        WM_CLOSE => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

pub struct Filter {
    window: isize,
    join: Option<JoinHandle<()>>,
}

impl Filter {
    pub fn start(on: Arc<AtomicBool>) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        let join = std::thread::spawn(move || unsafe {
            let class = wide(CLASS);
            let inst = GetModuleHandleW(ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), ..mem::zeroed() };
            RegisterClassW(&wc);
            let h = CreateWindowExW(0, class.as_ptr(), ptr::null(), 0, 0, 0, 0, 0, ptr::null_mut(), ptr::null_mut(), inst, ptr::null());
            if h.is_null() || MagInitialize() == 0 {
                let _ = tx.send(0);
                return;
            }
            SetWindowLongPtrW(h, GWLP_USERDATA, Arc::as_ptr(&on) as isize);
            let _ = tx.send(h as isize);
            let mut m: MSG = mem::zeroed();
            while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&m);
            }
            MagSetFullscreenColorEffect(&matrix(false));
            MagUninitialize();
            on.store(false, Ordering::Relaxed);
            DestroyWindow(h);
        });
        let window = rx.recv().unwrap_or(0);
        (window != 0).then_some(Self { window, join: Some(join) })
    }

    pub fn toggle(&self) {
        unsafe { PostMessageW(self.window as HWND, WM_TOGGLE, 0, 0) };
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        unsafe { PostMessageW(self.window as HWND, WM_CLOSE, 0, 0) };
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
