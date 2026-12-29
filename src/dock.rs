//! 自動貼邊隱藏：視窗靠在螢幕邊緣、滑鼠離開後收起，只留一條細邊。

use crate::win::{self, Window};
use std::{sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex, OnceLock}, thread::{self, Thread}, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::{POINT, RECT}, Graphics::Gdi::*, UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*}};

const STRIP: i32 = 6;
const NEAR: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
    Top,
}

/// 視窗貼著哪一邊。
pub fn side(w: &RECT, screen: &RECT) -> Option<Side> {
    if w.left <= screen.left + NEAR {
        Some(Side::Left)
    } else if w.right >= screen.right - NEAR {
        Some(Side::Right)
    } else if w.top <= screen.top + NEAR {
        Some(Side::Top)
    } else {
        None
    }
}

pub fn hidden_origin(w: &RECT, screen: &RECT, s: Side) -> (i32, i32) {
    match s {
        Side::Left => (screen.left + STRIP - (w.right - w.left), w.top),
        Side::Right => (screen.right - STRIP, w.top),
        Side::Top => (w.left, screen.top + STRIP - (w.bottom - w.top)),
    }
}

fn contains(r: &RECT, (x, y): (i32, i32), pad: i32) -> bool {
    x >= r.left - pad && x < r.right + pad && y >= r.top - pad && y < r.bottom + pad
}

fn on_a_monitor(x: i32, y: i32) -> bool {
    unsafe { !MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL).is_null() }
}

fn place(w: Window, x: i32, y: i32) {
    unsafe { SetWindowPos(w.0, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
}

#[derive(Clone, Default)]
pub struct Dock {
    enabled: Arc<AtomicBool>,
    /// 收起前的左上角；`None` 表示目前沒有收起
    home: Arc<Mutex<Option<(i32, i32)>>>,
    thread: Arc<OnceLock<Thread>>,
}

impl Dock {
    /// 儲存視窗位置時用：收起中就回傳展開時的位置。
    pub fn home(&self) -> Option<(i32, i32)> {
        *self.home.lock().unwrap()
    }

    pub fn set(&self, on: bool) {
        if self.enabled.swap(on, Ordering::Relaxed) != on {
            if let Some(t) = self.thread.get() {
                t.unpark();
            }
        }
    }

    pub fn run(&self, w: Window) {
        let me = self.clone();
        let t = thread::spawn(move || {
            let mut away: Option<Instant> = None;
            while let Some(r) = w.rect() {
                // 沒開這個功能就睡著，等 `set` 叫醒
                if !me.enabled.load(Ordering::Relaxed) && me.home().is_none() {
                    thread::park();
                    away = None;
                    continue;
                }
                thread::sleep(Duration::from_millis(80));
                let enabled = me.enabled.load(Ordering::Relaxed);
                let hovering = contains(&r, win::cursor(), 1);
                let held = unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } < 0;
                if let Some((x, y)) = me.home() {
                    if (hovering && !held) || !enabled {
                        place(w, x, y);
                        *me.home.lock().unwrap() = None;
                        away = None;
                    }
                    continue;
                }
                if !enabled || hovering || held || w.minimized() {
                    away = None;
                    continue;
                }
                let screen = win::work_area(w);
                let Some(s) = side(&r, &screen) else { continue };
                // 邊緣另一側還有螢幕就不收，否則會跑到隔壁螢幕上
                let (mx, my) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                let next = match s {
                    Side::Left => on_a_monitor(screen.left - 40, my),
                    Side::Right => on_a_monitor(screen.right + 40, my),
                    Side::Top => on_a_monitor(mx, screen.top - 40),
                };
                if next || away.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(700) {
                    continue;
                }
                *me.home.lock().unwrap() = Some((r.left, r.top));
                let (x, y) = hidden_origin(&r, &screen, s);
                place(w, x, y);
            }
        });
        let _ = self.thread.set(t.thread().clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_towards_the_touched_edge() {
        let s = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let at = |x, y| RECT { left: x, top: y, right: x + 300, bottom: y + 500 };
        assert_eq!(side(&at(500, 200), &s), None);
        for (r, want, origin) in [
            (at(1, 200), Side::Left, (6 - 300, 200)),
            (at(1620, 200), Side::Right, (1914, 200)),
            (at(700, 0), Side::Top, (700, 6 - 500)),
        ] {
            assert_eq!(side(&r, &s), Some(want));
            assert_eq!(hidden_origin(&r, &s, want), origin);
        }
    }
}
