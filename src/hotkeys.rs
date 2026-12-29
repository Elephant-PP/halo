//! 全域快捷鍵 Ctrl+Alt+Shift+A/D/S/W/Q/E。
//! 用系統的 RegisterHotKey；只有兩個普通鍵的組合（X + C）才需要鍵盤鉤子，見 `tools/chord.rs`。

use std::{ptr, sync::mpsc, thread::JoinHandle};
use windows_sys::Win32::{
    System::Threading::GetCurrentThreadId,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub const KEYS: &[u8; 6] = b"ADSWQE";

pub struct Hotkeys {
    thread: u32,
    join: Option<JoinHandle<()>>,
}

impl Hotkeys {
    /// 回傳註冊失敗（被其他程式佔用）的按鍵。
    pub fn start(on_key: impl Fn(u8) + Send + 'static) -> (Self, String) {
        let (tx, rx) = mpsc::channel();
        let join = std::thread::spawn(move || unsafe {
            let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
            let failed: String = KEYS.iter().filter(|k| RegisterHotKey(ptr::null_mut(), **k as i32, mods, **k as u32) == 0)
                .map(|k| *k as char).collect();
            let mut m: MSG = std::mem::zeroed();
            // 先建立訊息佇列，之後 WM_QUIT 才送得進來
            PeekMessageW(&mut m, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            let _ = tx.send((GetCurrentThreadId(), failed));
            while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
                if m.message == WM_HOTKEY {
                    on_key(m.wParam as u8);
                }
            }
            for k in KEYS {
                UnregisterHotKey(ptr::null_mut(), *k as i32);
            }
        });
        let (thread, failed) = rx.recv().unwrap_or_default();
        (Self { thread, join: Some(join) }, failed)
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
