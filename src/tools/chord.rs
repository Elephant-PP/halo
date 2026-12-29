//! 兩個普通鍵一起按的快捷鍵（例如 X + C）。
//! 系統的 RegisterHotKey 做不到，只能用鍵盤鉤子，所以盡量少用它：
//! 只有繪畫軟體或 Halo 在最前面時才掛上，不記錄任何按鍵，和快捷鍵無關的鍵一律直接放行。

use super::keys::Combo;
use crate::win::{tagged_key, Window, KEY_TAG};
use std::{cell::RefCell, mem, ptr, sync::{atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed}, Arc, Mutex}, time::Instant};
use windows_sys::Win32::{
    Foundation::*, System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK}, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// 第一個鍵按下後，等第二個鍵的時間（毫秒）。等不到就把第一個鍵補送出去。
const WAIT: u64 = 150;
/// 剛打過其他字就不算快捷鍵，打字時不會誤觸。
const RHYTHM: u64 = 400;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Key { pub vk: u32, pub scan: u32, pub ext: bool }

#[derive(Default, PartialEq, Debug)]
pub struct Out {
    /// 不讓這個按鍵傳給程式
    pub swallow: bool,
    /// 依序補送的按鍵（按下為 true）
    pub replay: Vec<(Key, bool)>,
    /// 湊成了第幾組快捷鍵
    pub fire: Option<usize>,
}

/// 判定邏輯，不碰系統，方便測試。
#[derive(Default)]
pub struct Chords {
    pub list: Vec<Combo>,
    /// 按下了、正在等第二個鍵
    held: Option<(Key, u64)>,
    /// 屬於快捷鍵、還按著，而且程式已經收到按下
    live: Vec<u32>,
    /// 已經吞掉按下，放開時也要吞掉
    eaten: Vec<u32>,
    /// 上一次按下無關按鍵的時間
    other: Option<u64>,
}

impl Chords {
    fn find(&self, mods: u32, a: u32, b: u32) -> Option<usize> {
        self.list.iter().position(|c| c.same(Combo { mods, key: a, also: b }))
    }

    pub fn waiting(&self) -> bool {
        self.held.is_some()
    }

    pub fn down(&mut self, k: Key, mods: u32, now: u64) -> Out {
        let eat = Out { swallow: true, ..Default::default() };
        if self.eaten.contains(&k.vk) || self.held.is_some_and(|h| h.0.vk == k.vk) {
            return eat; // 按住不放的重複訊號
        }
        if let Some((h, _)) = self.held {
            self.held = None;
            if let Some(i) = self.find(mods, h.vk, k.vk) {
                self.eaten.extend([h.vk, k.vk]);
                return Out { fire: Some(i), ..eat };
            }
            // 不是這組：照原本的順序補送兩個鍵
            self.live.push(h.vk);
            self.other = Some(now);
            return Out { replay: vec![(h, true), (k, true)], ..eat };
        }
        if self.live.contains(&k.vk) {
            return Out::default();
        }
        if let Some(i) = self.live.iter().find_map(|l| self.find(mods, *l, k.vk)) {
            self.eaten.push(k.vk);
            return Out { fire: Some(i), ..eat };
        }
        let member = self.list.iter().any(|c| c.mods == mods && (c.key == k.vk || c.also == k.vk));
        if member && self.other.is_none_or(|t| now.saturating_sub(t) >= RHYTHM) {
            self.held = Some((k, now));
            return eat;
        }
        let modifier = matches!(k.vk as u16, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU);
        if !modifier {
            self.other = Some(now);
        }
        Out::default()
    }

    pub fn up(&mut self, k: Key) -> Out {
        if let Some(i) = self.eaten.iter().position(|e| *e == k.vk) {
            self.eaten.remove(i);
            return Out { swallow: true, ..Default::default() };
        }
        if self.held.is_some_and(|h| h.0.vk == k.vk) {
            let (h, _) = self.held.take().expect("上面已確認存在");
            return Out { swallow: true, replay: vec![(h, true), (k, false)], fire: None };
        }
        self.live.retain(|l| *l != k.vk);
        Out::default()
    }

    /// 等太久了：把第一個鍵還給程式。之後第二個鍵按下時仍然算數。
    pub fn timeout(&mut self, now: u64) -> Vec<(Key, bool)> {
        match self.held {
            Some((h, t)) if now.saturating_sub(t) >= WAIT => {
                self.held = None;
                self.live.push(h.vk);
                vec![(h, true)]
            }
            _ => vec![],
        }
    }

    /// 停用前交還還沒送出的鍵，並忘掉所有狀態。
    fn reset(&mut self) -> Vec<(Key, bool)> {
        let back = self.held.take().map(|h| (h.0, true));
        *self = Self { list: mem::take(&mut self.list), ..Default::default() };
        back.into_iter().collect()
    }
}

/// 兩條執行緒共用的設定。
#[derive(Default)]
pub struct Control {
    pub chords: Mutex<Vec<Combo>>,
    /// 任何程式裡都能用
    pub everywhere: AtomicBool,
    /// 錄製快捷鍵、選單開著時暫停
    pub paused: AtomicBool,
    /// Halo 的輸入框正在打字
    pub typing: AtomicBool,
    /// 快捷欄開著而且沒有釘住：Esc 用來關掉它
    pub esc: AtomicBool,
    /// 使用者另外綁定的繪畫軟體
    pub app: Mutex<String>,
    thread: AtomicU32,
    /// 湊成快捷鍵時要通知的視窗
    notify: AtomicIsize,
}

const WM_REFRESH: u32 = WM_APP + 1;
/// 通知：wParam 是第幾組，或 `ESC`；lParam 是當時的滑鼠位置，見 `unpack`
pub const ESC: usize = usize::MAX;

struct State { ctl: Arc<Control>, message: u32, chords: Chords, hook: HHOOK, start: Instant, timer: usize, esc_down: bool }
thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

impl State {
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    fn wanted(&self) -> bool {
        let c = &self.ctl;
        if c.paused.load(Relaxed) {
            return false;
        }
        if c.esc.load(Relaxed) {
            return true;
        }
        if self.chords.list.is_empty() {
            return false;
        }
        c.everywhere.load(Relaxed) || Window::foreground().is_some_and(|w| {
            let exe = w.exe();
            w.pid() == std::process::id() || super::is_painting_app(&exe, &w.title()) || !exe.is_empty() && *c.app.lock().unwrap() == exe
        })
    }

    fn refresh(&mut self) {
        self.chords.list = self.ctl.chords.lock().unwrap().clone();
        let want = self.wanted();
        unsafe {
            if want && self.hook.is_null() {
                self.hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(ptr::null()), 0);
            } else if !want && !self.hook.is_null() {
                UnhookWindowsHookEx(self.hook);
                self.hook = ptr::null_mut();
                send(&self.chords.reset());
            }
        }
    }

    fn notify(&self, what: usize) {
        let (x, y) = crate::win::cursor();
        let at = (y as u16 as isize) << 16 | x as u16 as isize;
        unsafe { PostMessageW(self.ctl.notify.load(Relaxed) as HWND, self.message, what, at) };
    }

    /// 回傳 true 表示吞掉這個按鍵。
    fn key(&mut self, k: Key, down: bool) -> bool {
        if k.vk == VK_ESCAPE as u32 {
            if down && self.ctl.esc.load(Relaxed) {
                self.esc_down = true;
                self.notify(ESC);
                return true;
            }
            return !down && mem::take(&mut self.esc_down);
        }
        let out = if down {
            if self.ctl.typing.load(Relaxed) || self.chords.held.is_none() && self.chords.list.iter().any(|c| c.key == k.vk || c.also == k.vk) && typing_there() {
                return false;
            }
            self.chords.down(k, held_mods(), self.now())
        } else {
            self.chords.up(k)
        };
        send(&out.replay);
        if let Some(i) = out.fire {
            self.notify(i);
        }
        unsafe {
            if self.chords.waiting() && self.timer == 0 {
                self.timer = SetTimer(ptr::null_mut(), 0, WAIT as u32, None);
            }
        }
        out.swallow
    }

    fn tick(&mut self) {
        let left = self.chords.timeout(self.now());
        send(&left);
        if !self.chords.waiting() && self.timer != 0 {
            unsafe { KillTimer(ptr::null_mut(), self.timer) };
            self.timer = 0;
        }
    }
}

pub fn unpack(l: LPARAM) -> (i32, i32) {
    (l as i16 as i32, (l >> 16) as i16 as i32)
}

fn send(keys: &[(Key, bool)]) {
    if keys.is_empty() {
        return;
    }
    let seq: Vec<INPUT> = keys.iter().map(|(k, down)| tagged_key(k.vk as u16, k.scan as u16, k.ext, !*down)).collect();
    unsafe { SendInput(seq.len() as u32, seq.as_ptr(), mem::size_of::<INPUT>() as i32) };
}

pub fn held_mods() -> u32 {
    let on = |k: u16| unsafe { GetAsyncKeyState(k as i32) < 0 };
    [(VK_CONTROL, MOD_CONTROL), (VK_MENU, MOD_ALT), (VK_SHIFT, MOD_SHIFT), (VK_LWIN, MOD_WIN), (VK_RWIN, MOD_WIN)]
        .into_iter().filter(|k| on(k.0)).fold(0, |m, k| m | k.1)
}

/// 焦點是不是在輸入框裡。繪畫軟體的畫布可能也有游標，所以對它們只認得標準的輸入框。
fn typing_there() -> bool {
    let Some(w) = Window::foreground().filter(|w| w.pid() != std::process::id()) else { return false };
    unsafe {
        let mut g: GUITHREADINFO = mem::zeroed();
        g.cbSize = mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(GetWindowThreadProcessId(w.0, ptr::null_mut()), &mut g) == 0 {
            return false;
        }
        let class = if g.hwndFocus.is_null() { String::new() } else { Window(g.hwndFocus).class().to_lowercase() };
        let edit = class == "edit" || class.contains("richedit");
        edit || g.flags & GUI_CARETBLINKING != 0 && !super::is_painting_app(&w.exe(), &w.title())
    }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let e = &*(l as *const KBDLLHOOKSTRUCT);
        if e.dwExtraInfo != KEY_TAG {
            let k = Key { vk: e.vkCode, scan: e.scanCode, ext: e.flags & LLKHF_EXTENDED != 0 };
            let down = matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| Some(s.as_mut()?.key(k, down)))) == Some(true) {
                return 1;
            }
        }
    }
    CallNextHookEx(ptr::null_mut(), code, w, l)
}

unsafe extern "system" fn switched(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    STATE.with(|s| if let Ok(mut s) = s.try_borrow_mut() { if let Some(s) = s.as_mut() { s.refresh() } });
}

impl Control {
    /// 設定改變後重新判斷要不要監聽。
    pub fn refresh(&self) {
        let t = self.thread.load(Relaxed);
        if t != 0 {
            unsafe { PostThreadMessageW(t, WM_REFRESH, 0, 0) };
        }
    }

    /// 在自己的執行緒裡監聽；湊成快捷鍵時對 `window` 送出 `message`。
    pub fn start(self: &Arc<Self>, window: HWND, message: u32) {
        self.notify.store(window as isize, Relaxed);
        let ctl = self.clone();
        std::thread::spawn(move || unsafe {
            let mut m: MSG = mem::zeroed();
            PeekMessageW(&mut m, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            ctl.thread.store(GetCurrentThreadId(), Relaxed);
            STATE.set(Some(State { ctl, message, chords: Default::default(), hook: ptr::null_mut(), start: Instant::now(), timer: 0, esc_down: false }));
            let win = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, ptr::null_mut(), Some(switched), 0, 0, WINEVENT_OUTOFCONTEXT);
            switched(ptr::null_mut(), 0, ptr::null_mut(), 0, 0, 0, 0);
            while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
                match m.message {
                    WM_REFRESH => switched(ptr::null_mut(), 0, ptr::null_mut(), 0, 0, 0, 0),
                    WM_TIMER => STATE.with_borrow_mut(|s| if let Some(s) = s { s.tick() }),
                    _ => { DispatchMessageW(&m); }
                }
            }
            UnhookWinEvent(win);
            STATE.with_borrow_mut(|s| if let Some(s) = s {
                if !s.hook.is_null() {
                    UnhookWindowsHookEx(s.hook);
                }
                send(&s.chords.reset());
            });
        });
    }

    pub fn stop(&self) {
        let t = self.thread.swap(0, Relaxed);
        if t != 0 {
            unsafe { PostThreadMessageW(t, WM_QUIT, 0, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const X: Key = Key { vk: b'X' as u32, scan: 0x2D, ext: false };
    const C: Key = Key { vk: b'C' as u32, scan: 0x2E, ext: false };
    const B: Key = Key { vk: b'B' as u32, scan: 0x30, ext: false };

    fn chords() -> Chords {
        Chords { list: vec![Combo::parse("x&c").unwrap()], ..Default::default() }
    }
    fn eat() -> Out {
        Out { swallow: true, ..Default::default() }
    }

    #[test]
    fn either_order_fires_and_nothing_leaks() {
        for (a, b) in [(X, C), (C, X)] {
            let mut s = chords();
            assert_eq!(s.down(a, 0, 1000), eat());
            assert_eq!(s.down(b, 0, 1060), Out { fire: Some(0), ..eat() });
            // 按住不放的重複訊號與放開都不傳給程式
            assert_eq!(s.down(a, 0, 1200), eat());
            assert_eq!(s.down(b, 0, 1200), eat());
            assert_eq!((s.up(a), s.up(b)), (eat(), eat()));
            // 放開以後可以再來一次
            assert_eq!(s.down(a, 0, 1500), eat());
            assert_eq!(s.down(b, 0, 1510).fire, Some(0));
        }
    }

    #[test]
    fn a_single_tap_still_reaches_the_app() {
        let mut s = chords();
        s.down(X, 0, 0);
        assert_eq!(s.up(X), Out { swallow: true, replay: vec![(X, true), (X, false)], fire: None });
        assert_eq!((s.up(X), s.waiting()), (Out::default(), false));
    }

    #[test]
    fn holding_one_key_passes_it_on_after_a_moment() {
        let mut s = chords();
        s.down(X, 0, 0);
        assert_eq!(s.timeout(WAIT - 1), vec![]);
        assert_eq!(s.timeout(WAIT), vec![(X, true)]);
        assert_eq!(s.down(X, 0, 300), Out::default(), "重複訊號照常放行");
        // 晚一點才按 C 也算數，X 的放開要還給程式
        assert_eq!(s.down(C, 0, 900), Out { fire: Some(0), ..eat() });
        assert_eq!(s.up(X), Out::default());
        assert_eq!(s.up(C), eat());
    }

    #[test]
    fn other_keys_keep_their_order() {
        let mut s = chords();
        s.down(X, 0, 0);
        assert_eq!(s.down(B, 0, 50), Out { swallow: true, replay: vec![(X, true), (B, true)], fire: None });
        assert_eq!((s.up(B), s.up(X)), (Out::default(), Out::default()));
    }

    #[test]
    fn copy_cut_and_typing_are_untouched() {
        let mut s = chords();
        assert_eq!(s.down(X, MOD_CONTROL, 0), Out::default());
        assert_eq!(s.down(C, MOD_CONTROL, 10), Out::default());
        // 打 “excel”：前面剛打過 e，x 和 c 都不攔
        let mut s = chords();
        let e = Key { vk: b'E' as u32, scan: 0x12, ext: false };
        assert_eq!(s.down(e, 0, 1000), Out::default());
        assert_eq!(s.down(X, 0, 1100), Out::default());
        assert_eq!(s.down(C, 0, 1180), Out::default());
    }

    #[test]
    fn stopping_returns_the_key_being_held() {
        let mut s = chords();
        s.down(X, 0, 0);
        assert_eq!(s.reset(), vec![(X, true)]);
        assert_eq!((s.waiting(), s.list.len()), (false, 1));
    }
}
