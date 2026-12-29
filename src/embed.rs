//! 嵌入 CSP：讓取色器貼合在 CSP 的主視窗裡，像它自己的面板一樣。
//!
//! CSP 的面板是自己畫的，沒有可以放外部視窗的地方，所以取色器仍是獨立視窗，只是緊貼在 CSP 上一層：
//! 跟著移動、縮放、最小化，CSP 的選單和對話框照常蓋在上面，點它也不會搶走 CSP 的焦點。
//! 刻意不用 SetParent：那會綁住兩個程式的輸入，取色器一停頓 CSP 就跟著停，CSP 關閉時也會把它一起銷毀。

use crate::{config::Ini, win::{self, Window}};
use std::{cell::RefCell, ptr, sync::{Arc, Mutex}, time::{Duration, Instant}};
use windows_sys::Win32::{
    Foundation::*,
    System::Threading::GetCurrentThreadId,
    UI::{Accessibility::*, WindowsAndMessaging::*},
};

const SECTION: &str = "embed";
const WM_SYNC: u32 = WM_APP;

/// 在對方視窗內的位置，記的是離最近角落的距離，對方縮放時才會留在同一個角落。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    right: bool,
    bottom: bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Place {
    pub fn of(r: &RECT, area: &RECT) -> Self {
        let (l, t) = (r.left - area.left, r.top - area.top);
        let (rr, b) = (area.right - r.right, area.bottom - r.bottom);
        let (right, bottom) = (rr < l, b < t);
        Self { right, bottom, x: if right { rr } else { l }, y: if bottom { b } else { t }, w: r.right - r.left, h: r.bottom - r.top }
    }

    /// 換算成螢幕座標；放不下時縮小並移回範圍內。
    pub fn rect(&self, area: &RECT) -> RECT {
        let axis = |lo: i32, hi: i32, far: bool, d: i32, size: i32| {
            let size = size.min(hi - lo);
            let at = if far { hi - d - size } else { lo + d };
            let at = at.min(hi - size).max(lo);
            (at, at + size)
        };
        let (left, right) = axis(area.left, area.right, self.right, self.x, self.w);
        let (top, bottom) = axis(area.top, area.bottom, self.bottom, self.y, self.h);
        RECT { left, top, right, bottom }
    }

    pub fn load(ini: &Ini) -> Option<Self> {
        let n = |k| ini.parse::<i32>(SECTION, k);
        let p = Self { right: n("right")? != 0, bottom: n("bottom")? != 0, x: n("x")?, y: n("y")?, w: n("w")?, h: n("h")? };
        (p.w > 0 && p.h > 0).then_some(p)
    }

    pub fn store(&self, ini: &mut Ini) {
        for (k, v) in [("right", self.right as i32), ("bottom", self.bottom as i32), ("x", self.x), ("y", self.y), ("w", self.w), ("h", self.h)] {
            ini.set(SECTION, k, v);
        }
    }
}

/// 一次拖曳。`edges` 是正在拉的邊（左上右下），全為 `false` 代表整個搬動。
#[derive(Clone, Copy)]
pub struct Grab {
    pub from: (i32, i32),
    pub rect: RECT,
    pub edges: [bool; 4],
}

impl Grab {
    /// 拖到 `at` 時的矩形：靠近 `guides`（直線的 x、橫線的 y）會吸附，且不超出 `area`。
    pub fn to(&self, at: (i32, i32), area: &RECT, guides: &(Vec<i32>, Vec<i32>), min: (i32, i32), near: i32) -> RECT {
        let mut r = self.rect;
        let snap = |edges: &[i32], lines: &[i32]| {
            lines.iter().flat_map(|l| edges.iter().map(move |e| l - e)).filter(|d| d.abs() <= near).min_by_key(|d| d.abs()).unwrap_or(0)
        };
        let axis = |lo: &mut i32, hi: &mut i32, d: i32, (first, last): (bool, bool), (from, to): (i32, i32), lines: &[i32], min: i32| {
            let min = min.min(to - from);
            if first {
                *lo += d;
                *lo = (*lo + snap(&[*lo], lines)).min(*hi - min).max(from);
            } else if last {
                *hi += d;
                *hi = (*hi + snap(&[*hi], lines)).max(*lo + min).min(to);
            } else if self.edges == [false; 4] {
                let size = (*hi - *lo).min(to - from);
                let at = *lo + d;
                *lo = (at + snap(&[at, at + size], lines)).min(to - size).max(from);
                *hi = *lo + size;
            }
        };
        let [l, t, rr, b] = self.edges;
        axis(&mut r.left, &mut r.right, at.0 - self.from.0, (l, rr), (area.left, area.right), &guides.0, min.0);
        axis(&mut r.top, &mut r.bottom, at.1 - self.from.1, (t, b), (area.top, area.bottom), &guides.1, min.1);
        r
    }
}

/// 展開或收起下方面板：高度加上 `dh`，放不下就往上移；收起時用 `dy` 把上移的部分還回去。
pub fn stretch(r: &RECT, area: &RECT, dh: i32, dy: i32, min: i32) -> RECT {
    let old = r.bottom - r.top;
    let h = (old + dh).min((area.bottom - area.top).max(old)).max(min);
    let top = if dh >= 0 {
        r.top.min(area.bottom - h).max(area.top.min(r.top))
    } else if r.bottom >= area.bottom - 2 {
        r.top + dy
    } else {
        r.top // 展開後被搬走了，留在原地
    };
    RECT { top, bottom: top + h, ..*r }
}

#[derive(Default)]
struct Shared {
    /// 想嵌入的程式；`None` 代表不嵌入
    exe: Option<String>,
    square: bool,
    place: Option<Place>,
    /// 目前真的嵌入在哪個視窗
    host: Option<Window>,
    thread: u32,
    /// 正在 Halo 裡打字，鍵盤先不還
    typing: bool,
}

#[derive(Clone, Default)]
pub struct Embed(Arc<Mutex<Shared>>);

impl Embed {
    pub fn run(&self, me: Window, place: Option<Place>) {
        self.0.lock().unwrap().place = place;
        let shared = self.0.clone();
        std::thread::spawn(move || follow(me, shared));
    }

    pub fn set(&self, exe: Option<String>, square: bool) {
        let mut s = self.0.lock().unwrap();
        if s.exe != exe || s.square != square {
            (s.exe, s.square) = (exe, square);
            unsafe { PostThreadMessageW(s.thread, WM_SYNC, 0, 0) };
        }
    }

    #[cfg(test)]
    pub fn pretend(&self, host: Option<Window>) {
        self.0.lock().unwrap().host = host;
    }

    /// 要不要留著鍵盤打字。
    pub fn set_typing(&self, on: bool) {
        self.0.lock().unwrap().typing = on;
    }

    pub fn host(&self) -> Option<Window> {
        self.0.lock().unwrap().host
    }

    pub fn place(&self) -> Option<Place> {
        self.0.lock().unwrap().place
    }

    /// 對方視窗的內容區；沒有嵌入時為 `None`。
    pub fn area(&self) -> Option<RECT> {
        self.host()?.client()
    }

    pub fn put(&self, me: Window, r: &RECT, area: &RECT) {
        self.0.lock().unwrap().place = Some(Place::of(r, area));
        me.set_rect(r, false);
    }

    pub fn drag(&self, me: Window, g: &Grab, at: (i32, i32), min: (i32, i32), near: i32) {
        let Some(host) = self.host() else { return };
        let Some(area) = host.client() else { return };
        let mut guides = (vec![area.left, area.right], vec![area.top, area.bottom]);
        // CSP 的畫布是子視窗，它的邊就是左右面板欄的邊界
        if let Some(c) = host.largest_child() {
            guides.0.extend([c.left, c.right]);
            guides.1.extend([c.top, c.bottom]);
        }
        self.put(me, &g.to(at, &area, &guides, min, near), &area);
    }
}

struct Follower {
    me: Window,
    shared: Arc<Mutex<Shared>>,
    host: Option<(Window, String)>,
    hooks: Vec<HWINEVENTHOOK>,
    /// 因為對方最小化而隱藏的；使用者自己用快捷鍵隱藏的不算
    hidden: bool,
    looked: Option<Instant>,
}

thread_local!(static FOLLOWER: RefCell<Option<Follower>> = const { RefCell::new(None) });

fn sync() {
    // 系統呼叫途中可能再次進來，那一次直接略過，計時器會補上
    FOLLOWER.with(|f| if let Ok(mut f) = f.try_borrow_mut() {
        if let Some(f) = f.as_mut() {
            f.sync();
        }
    });
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    let ours = FOLLOWER.with(|f| f.try_borrow().is_ok_and(|f| f.as_ref().and_then(|f| f.host.as_ref()).is_some_and(|(w, _)| w.0 == h)));
    if object == OBJID_WINDOW && (ours || event == EVENT_SYSTEM_FOREGROUND) {
        sync();
    }
}

/// 要嵌入時才定時查看；`timer` 是目前的計時器，0 代表沒有。
fn pace(timer: &mut usize) {
    let on = FOLLOWER.with_borrow(|f| f.as_ref().is_some_and(|f| f.host.is_some() || f.shared.lock().unwrap().exe.is_some()));
    unsafe {
        if on && *timer == 0 {
            *timer = SetTimer(ptr::null_mut(), 0, 200, None);
        } else if !on && *timer != 0 {
            KillTimer(ptr::null_mut(), std::mem::take(timer));
        }
    }
}

fn follow(me: Window, shared: Arc<Mutex<Shared>>) {
    // 等視窗第一次顯示完，否則樣式會被 winit 蓋回去
    while !me.visible() {
        if !me.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // 剛打開時稍等系統把它放到最前面，這樣嵌入時才有資格把鍵盤交給繪畫軟體
    for _ in 0..10 {
        if Window::foreground() == Some(me) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        PeekMessageW(&mut m, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
        shared.lock().unwrap().thread = GetCurrentThreadId();
        FOLLOWER.set(Some(Follower { me, shared, host: None, hooks: vec![], hidden: false, looked: None }));
        let mut timer = 0;
        sync();
        pace(&mut timer);
        while me.exists() && GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            if matches!(m.message, WM_SYNC | WM_TIMER) {
                sync();
                pace(&mut timer);
            }
            DispatchMessageW(&m);
        }
    }
}

impl Follower {
    fn find(&mut self) -> Option<(Window, String)> {
        let exe = self.shared.lock().unwrap().exe.clone()?;
        if let Some((w, e)) = &self.host {
            if *e == exe && w.exists() {
                return self.host.clone();
            }
        }
        // 對方還沒開時不必找得太勤
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) && self.host.is_none() {
            return None;
        }
        self.looked = Some(Instant::now());
        // 對方最小化時先維持獨立視窗，否則一啟動就跟著隱藏，看起來像沒打開
        Window::largest(|w| w.is_main_frame() && !w.minimized() && w.exe() == exe).map(|w| (w, exe))
    }

    fn sync(&mut self) {
        let next = self.find();
        if next != self.host {
            self.switch(next);
        }
        let Some((host, _)) = self.host else { return };
        if host.minimized() || !host.visible() {
            if self.me.visible() {
                self.hidden = true;
                self.me.show(SW_HIDE);
            }
            return;
        }
        let Some(area) = host.client().filter(|a| a.right > a.left && a.bottom > a.top) else { return };
        let Some(now) = self.me.rect() else { return };
        let place = {
            let mut s = self.shared.lock().unwrap();
            *s.place.get_or_insert_with(|| Place::of(&Place::of(&now, &area).rect(&area), &area))
        };
        if !self.me.has_ex_style(WS_EX_NOACTIVATE) {
            self.dress(true);
        }
        let want = place.rect(&area);
        if (want.left, want.top, want.right, want.bottom) != (now.left, now.top, now.right, now.bottom) {
            self.me.set_rect(&want, true);
        }
        self.lift(host);
        if self.hidden {
            self.hidden = false;
            self.me.show(SW_SHOWNOACTIVATE);
        }
        // 面板不該占著鍵盤，否則繪畫軟體的快捷鍵都會失效。檔案對話框關掉之後就可能輪到它
        if Window::foreground() == Some(self.me) && !self.shared.lock().unwrap().typing && !win::mouse_down() {
            host.focus();
        }
    }

    fn switch(&mut self, next: Option<(Window, String)>) {
        for h in self.hooks.drain(..) {
            unsafe { UnhookWinEvent(h) };
        }
        let was = self.host.is_some();
        self.host = next;
        self.shared.lock().unwrap().host = self.host.as_ref().map(|h| h.0);
        match &self.host {
            Some((w, _)) => {
                let hook = |a, b, pid| unsafe { SetWinEventHook(a, b, ptr::null_mut(), Some(on_event), pid, 0, WINEVENT_OUTOFCONTEXT) };
                self.hooks = vec![
                    hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0),
                    hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND, w.pid()),
                    hook(EVENT_OBJECT_DESTROY, EVENT_OBJECT_LOCATIONCHANGE, w.pid()),
                ];
                // 換樣式時會藏起來一下，系統可能把鍵盤交給別的程式，所以先交給繪畫軟體
                if Window::foreground() == Some(self.me) {
                    w.focus();
                }
                self.dress(true);
            }
            None if was => {
                self.dress(false);
                if std::mem::take(&mut self.hidden) {
                    self.me.show(SW_SHOWNOACTIVATE);
                }
            }
            None => {}
        }
    }

    /// 切換成面板或一般視窗的樣子。工作列按鈕要重新顯示一次才會增減。
    fn dress(&self, panel: bool) {
        let shown = self.me.visible();
        self.me.show(SW_HIDE);
        let (add, remove) = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_EX_APPWINDOW);
        let (add, remove) = if panel { (add, remove) } else { (remove, add) };
        self.me.change_ex_style(add, remove);
        self.me.set_topmost(!panel);
        self.me.square_corners(panel || self.shared.lock().unwrap().square);
        if shown {
            self.me.show(SW_SHOWNOACTIVATE);
        }
    }

    /// 放到對方主視窗的正上方一層，它的對話框和選單仍然在更上面。
    fn lift(&self, host: Window) {
        let mut w = host;
        while let Some(above) = w.above() {
            if above == self.me {
                return;
            }
            if above.visible() {
                break;
            }
            w = above;
        }
        self.me.insert_after(host.above().filter(|w| !w.has_ex_style(WS_EX_TOPMOST)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::temp_dir;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }
    fn t(r: RECT) -> (i32, i32, i32, i32) {
        (r.left, r.top, r.right, r.bottom)
    }

    #[test]
    fn stays_in_its_corner_when_the_host_resizes() {
        let area = r(0, 0, 1000, 800);
        let p = Place::of(&r(690, 500, 990, 790), &area);
        assert_eq!(t(p.rect(&area)), (690, 500, 990, 790));
        assert_eq!(t(p.rect(&r(100, 50, 1600, 1050))), (1290, 750, 1590, 1040));
        let p = Place::of(&r(10, 20, 310, 420), &area);
        assert_eq!(t(p.rect(&r(100, 50, 1600, 1050))), (110, 70, 410, 470));
        // 放不下就縮小，但記住的大小不變
        assert_eq!(t(p.rect(&r(0, 0, 200, 300))), (0, 0, 200, 300));
        assert_eq!(t(p.rect(&area)), (10, 20, 310, 420));
    }

    #[test]
    fn unfolding_makes_room_and_folding_restores_it() {
        let area = r(0, 0, 1000, 1000);
        let round = |a: RECT| {
            let b = stretch(&a, &area, 240, 0, 250);
            let c = stretch(&b, &area, (a.bottom - a.top) - (b.bottom - b.top), a.top - b.top, 250);
            (t(b), t(c))
        };
        assert_eq!(round(r(10, 100, 310, 600)), ((10, 100, 310, 840), (10, 100, 310, 600)));
        assert_eq!(round(r(10, 400, 310, 900)), ((10, 260, 310, 1000), (10, 400, 310, 900)), "下方不夠就往上");
        assert_eq!(round(r(10, 500, 310, 1000)), ((10, 260, 310, 1000), (10, 500, 310, 1000)));
        assert_eq!(round(r(10, 100, 310, 950)), ((10, 0, 310, 1000), (10, 100, 310, 950)), "最多佔滿整個高度");
        assert_eq!(round(r(10, -20, 310, 300)), ((10, -20, 310, 540), (10, -20, 310, 300)), "本來就超出上緣的不硬拉回來");
        // 展開後搬到別處再收起：只縮短，不跳動
        assert_eq!(t(stretch(&r(10, 50, 310, 790), &area, -240, 140, 250)), (10, 50, 310, 550));
        assert_eq!(t(stretch(&r(10, 50, 310, 350), &area, -240, 0, 250)), (10, 50, 310, 300), "不小於下限");
    }

    #[test]
    fn place_survives_the_ini_file() {
        let mut ini = Ini::load(temp_dir("embed").join("none.ini")).unwrap();
        assert_eq!(Place::load(&ini), None);
        let p = Place::of(&r(690, 20, 990, 420), &r(0, 0, 1000, 800));
        p.store(&mut ini);
        assert_eq!(Place::load(&ini), Some(p));
    }

    #[test]
    fn dragging_snaps_and_stays_inside() {
        let area = r(0, 0, 1000, 800);
        let guides = (vec![0, 1000, 240, 760], vec![0, 800, 60, 790]);
        let g = Grab { from: (500, 100), rect: r(400, 100, 640, 500), edges: [false; 4] };
        let go = |g: &Grab, x, y| t(g.to((x, y), &area, &guides, (200, 170), 10));
        assert_eq!(go(&g, 520, 130), (420, 130, 660, 530), "附近沒有參考線就照走");
        assert_eq!(go(&g, 855, 66), (760, 60, 1000, 460), "左緣貼齊右側面板欄");
        assert_eq!(go(&g, 5000, -900), (760, 0, 1000, 400), "不會跑出去");
        let right = Grab { edges: [false, false, true, false], ..g };
        assert_eq!(go(&right, 615, 700), (400, 100, 760, 500), "右緣貼齊，其他邊不動");
        assert_eq!(go(&right, 0, 100), (400, 100, 600, 500), "不小於下限");
        let corner = Grab { edges: [true, true, false, false], ..g };
        assert_eq!(go(&corner, 345, 65), (240, 60, 640, 500));
    }
}
