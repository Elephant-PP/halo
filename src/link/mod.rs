//! 與繪畫軟體的連接。所有可能卡住的動作都在背景執行緒，介面不會停頓。

pub mod csp;
pub mod door;
pub mod memory;
pub mod photoshop;
pub mod pick;
pub mod protocol;
pub mod qr;
pub mod store;

use crate::{color::{nearly_same, Rgb}, config::Ini, lang::t, win::Window};
use door::{Door, Finder};
use std::{
    sync::{mpsc::{self, Receiver, RecvTimeoutError, Sender}, Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use store::Store;

pub type SharedIni = Arc<Mutex<Ini>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    CspDirect,
    Pick,
    Udm,
    Sai2,
    Sai1,
    Photoshop,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::CspDirect, Mode::Pick, Mode::Udm, Mode::Sai2, Mode::Sai1, Mode::Photoshop];

    pub fn name(self) -> &'static str {
        match self {
            Mode::CspDirect => tr!("CSP 直连"),
            Mode::Pick => tr!("CSP/优动漫 通用"),
            Mode::Udm => tr!("优动漫 直接写入"),
            Mode::Sai2 => "SAI2",
            Mode::Sai1 => "SAI1",
            Mode::Photoshop => "Photoshop",
        }
    }

    /// 由原版的開關判斷模式，讓舊的 Config.ini 可以直接沿用。
    pub fn from_ini(ini: &Ini) -> Self {
        if ini.flag("ps_mode", false) {
            Mode::Photoshop
        } else if ini.flag("sai2_compatible", false) {
            if ini.flag("sai1_direct_mode", false) { Mode::Sai1 } else { Mode::Sai2 }
        } else if ini.flag("udm_direct_mode", false) {
            Mode::Udm
        } else if ini.flag("companion_mode", true) {
            Mode::CspDirect
        } else {
            Mode::Pick
        }
    }

    pub fn to_ini(self, ini: &mut Ini) {
        let s = crate::config::SETTINGS;
        ini.set(s, "ps_mode", self == Mode::Photoshop);
        ini.set(s, "sai2_compatible", matches!(self, Mode::Sai2 | Mode::Sai1));
        ini.set(s, "sai1_direct_mode", self == Mode::Sai1);
        ini.set(s, "udm_direct_mode", self == Mode::Udm);
        if !matches!(self, Mode::Photoshop | Mode::Sai1 | Mode::Sai2) {
            ini.set(s, "companion_mode", self == Mode::CspDirect);
        }
    }

    fn memory(self) -> Option<&'static memory::Target> {
        match self {
            Mode::Sai2 => Some(&memory::SAI2),
            Mode::Sai1 => Some(&memory::SAI1),
            Mode::Udm => Some(&memory::UDM),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub mode: Mode,
    /// 通用模式的輔助鍵字母
    pub key: u8,
    /// 相容 CSP 5.0：給軟體更長的反應時間
    pub csp5: bool,
    /// 直連時改由色塊像素讀取顏色
    pub fallback: bool,
    /// 黑白濾鏡開著時螢幕顏色不可信，暫停讀像素
    pub screen_untrusted: bool,
}

impl Options {
    /// 要按 H、M 綁定視窗或顏色位置的模式。
    pub fn binds(&self) -> bool {
        self.mode == Mode::Pick || self.mode.memory().is_some() || self.mode == Mode::CspDirect && self.fallback
    }
}

#[derive(Debug)]
pub enum Cmd {
    Apply(Options),
    /// `done` 為 false 表示還在拖曳
    Color { rgb: Rgb, done: bool },
    /// 使用者按下「連接」
    Connect,
    BindWindow((i32, i32)),
    BindSwatch((i32, i32)),
}

/// 連接狀態，顯示在狀態燈與設定裡。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub ready: bool,
    pub text: String,
    /// 要使用者做點什麼，而不是等著就好
    pub ask: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Color(Rgb),
    Status(Status),
    Notice { ok: bool, text: String },
}

enum Backend {
    Csp(csp::Client),
    Pick(pick::Pick),
    Memory(memory::Writer),
    Photoshop(photoshop::Photoshop),
}

/// 被拒絕時的情況：哪一次開啟的 CSP、埠、配對檔的時間。都沒變的話，再試也是一樣。
type Attempt = (u32, u16, [Option<SystemTime>; 2]);

struct Worker {
    opt: Options,
    ini: SharedIni,
    store: Store,
    finder: Box<dyn Finder>,
    out: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
    backend: Option<Backend>,
    status: Option<Status>,
    search: memory::Search,
    retry: Instant,
    /// CSP 拒絕了所有已知的配對
    refused: Option<(Attempt, Instant)>,
    /// 用過但失敗的二維碼
    spent: Option<String>,
    /// 請使用者去打開二維碼視窗了
    asked: bool,
    sent: Option<(Rgb, Instant)>,
    seen: Option<Rgb>,
    failures: u32,
}

pub fn spawn(
    opt: Options, ini: SharedIni, store: Store, finder: Box<dyn Finder>, wake: impl Fn() + Send + 'static,
) -> (Sender<Cmd>, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let (out, events) = mpsc::channel();
    std::thread::spawn(move || {
        Worker {
            opt, ini, store, finder, out, wake: Box::new(wake), backend: None, status: None,
            search: Default::default(), retry: Instant::now(), refused: None, spent: None, asked: false,
            sent: None, seen: None, failures: 0,
        }.run(rx)
    });
    (tx, events)
}

const SETTLE: Duration = Duration::from_millis(250);
/// 配對被拒絕後，隔這麼久才再敲一次門。
const AGAIN: Duration = pace(20_000);
const ASK: &str = "在 CSP 点击“文件 → 连接智能手机”，会自动连接";

/// 連接時的各種等待。測試時快十倍。
const fn pace(ms: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { ms / 10 } else { ms })
}

fn explain(d: &Door) -> String {
    match d {
        Door::Absent => tr!("等待 CSP 打开，会自动连接").into(),
        Door::Waking => tr!("CSP 正在启动或忙碌，稍后自动连接").into(),
        Door::Taken(exe) if exe.is_empty() => tr!("另一个程序正连着 CSP，关掉它就会自动连接").into(),
        Door::Taken(exe) => tr!("{0} 正连着 CSP，关掉它就会自动连接", exe),
        Door::Shut | Door::Open { .. } => ASK.into(),
    }
}

impl Worker {
    fn emit(&self, e: Event) {
        let _ = self.out.send(e);
        (self.wake)();
    }

    fn notice(&self, r: Result<String, String>) {
        let ok = r.is_ok();
        self.emit(Event::Notice { ok, text: r.unwrap_or_else(|e| e) });
    }

    fn status(&mut self, ready: bool, text: impl Into<String>, ask: bool) {
        let s = Status { ready, text: text.into(), ask };
        if self.status.as_ref() != Some(&s) {
            self.emit(Event::Status(s.clone()));
            self.status = Some(s);
        }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            self.ensure_open();
            let first = match rx.recv_timeout(self.tick()) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // 拖曳時訊息很密，只送最新的顏色
            let mut color = None;
            for c in first.into_iter().chain(rx.try_iter()) {
                match c {
                    Cmd::Color { rgb, done } => color = Some((rgb, done || color.is_some_and(|(r, d)| d && r == rgb))),
                    other => self.handle(other),
                }
            }
            match color {
                Some((rgb, done)) => self.send(rgb, done),
                None => self.poll(),
            }
        }
    }

    fn tick(&self) -> Duration {
        let active = Window::foreground().is_some_and(|w| {
            let exe = w.exe();
            w.pid() == std::process::id() || [door::CSP, "sai2.exe", "sai.exe", "photoshop.exe"].contains(&exe.as_str())
                || w.title().contains("优动漫")
        });
        Duration::from_millis(if active { 120 } else { 600 })
    }

    fn handle(&mut self, c: Cmd) {
        match c {
            Cmd::Apply(opt) if opt == self.opt => {}
            Cmd::Apply(opt) => {
                let reopen = Options { screen_untrusted: self.opt.screen_untrusted, ..opt } != self.opt;
                self.opt = opt;
                if reopen {
                    self.reset();
                }
            }
            Cmd::Connect => self.connect(),
            Cmd::BindWindow(p) if self.opt.mode == Mode::Pick => {
                let r = pick::bind_window(p, &mut self.ini.lock().unwrap());
                self.bound(r);
            }
            Cmd::BindSwatch(p) => {
                let r = {
                    let mut ini = self.ini.lock().unwrap();
                    match (self.opt.mode, self.opt.mode.memory()) {
                        (_, Some(t)) => memory::bind(t, &mut self.search, p, &mut ini),
                        (Mode::Pick, _) => pick::bind_swatch(p, None, &mut ini),
                        (Mode::CspDirect, _) if self.opt.fallback => pick::bind_swatch(p, Some(door::CSP), &mut ini),
                        _ => return,
                    }
                };
                self.bound(r);
            }
            Cmd::BindWindow(_) | Cmd::Color { .. } => {}
        }
    }

    fn bound(&mut self, r: Result<String, String>) {
        if r.is_ok() {
            if let Err(e) = self.ini.lock().unwrap().save() {
                return self.notice(Err(tr!("无法写入 Config.ini：{0}", e)));
            }
            if self.opt.mode != Mode::CspDirect {
                self.reset();
            }
        }
        self.notice(r);
    }

    fn reset(&mut self) {
        self.backend = None;
        self.status = None;
        self.refused = None;
        self.spent = None;
        self.asked = false;
        self.retry = Instant::now();
        self.sent = None;
        self.seen = None;
        self.failures = 0;
    }

    fn lost(&mut self) {
        self.backend = None;
        self.retry = Instant::now();
    }

    /// 使用者按下「連接」。平常不用按，這是自動找不到二維碼時的備用辦法。
    fn connect(&mut self) {
        if let Some(Backend::Csp(c)) = &mut self.backend {
            // 連得好好的就別斷開，CSP 不一定馬上又肯等人連接
            if !matches!(c.color(), Err(csp::Error::Offline(_))) {
                self.status = None;
                self.status(true, tr!("已连接"), false);
                return self.notice(Ok(tr!("连接正常").into()));
            }
        }
        self.reset();
        if self.opt.mode != Mode::CspDirect {
            return;
        }
        let opened = self.open_csp().or_else(|(e, ask)| match self.finder.scan().filter(|_| ask) {
            Some(p) => self.pair(p).map_err(|e| (e, true)),
            None => Err((e, ask)),
        });
        if let Err((e, _)) = &opened {
            self.notice(Err(e.clone()));
        }
        self.opened(opened);
    }

    fn ensure_open(&mut self) {
        if self.backend.is_some() || Instant::now() < self.retry {
            return;
        }
        let r = match self.opt.mode {
            Mode::CspDirect => self.open_csp(),
            Mode::Pick => pick::Pick::open(&self.ini.lock().unwrap(), self.opt.key, self.opt.csp5).map(Backend::Pick).map_err(|e| (e, false)),
            Mode::Photoshop => photoshop::Photoshop::attach().map(Backend::Photoshop).map_err(|e| (e, false)),
            m => memory::Writer::open(m.memory().expect("其餘模式都是直接寫入"), &self.ini.lock().unwrap())
                .map(Backend::Memory).map_err(|e| (e, false)),
        };
        self.opened(r);
    }

    fn opened(&mut self, r: Result<Backend, (String, bool)>) {
        match r {
            Ok(b) => {
                self.backend = Some(b);
                // 重新連上時，以繪畫軟體目前的顏色為準
                (self.sent, self.seen) = (None, None);
                self.status(true, tr!("已连接"), false);
            }
            Err((e, ask)) => {
                // 正等著使用者打開二維碼時，反應快一點
                self.retry = Instant::now() + pace(if ask { 1000 } else { 2000 });
                self.status(false, e, ask);
            }
        }
    }

    /// 只要 CSP 在等連接就連上去：先用記得的配對，都不行才找二維碼。會一直重試，誰先開、誰重開都沒關係。
    fn open_csp(&mut self) -> Result<Backend, (String, bool)> {
        let known = self.store.all();
        let (pid, port) = match self.finder.door(known.first().map(|s| s.port)) {
            Door::Open { pid, port } => (pid, port),
            door => {
                self.refused = None;
                self.asked = door == Door::Shut;
                return Err((explain(&door), self.asked));
            }
        };
        let now = (pid, port, self.store.stamp());
        let hopeless = self.refused.as_ref().is_some_and(|(then, at)| *then == now && at.elapsed() < AGAIN);
        let first_time = known.is_empty();
        if !first_time && !hopeless {
            match self.knock(known, port) {
                Ok(c) => {
                    if std::mem::take(&mut self.asked) {
                        self.notice(Ok(tr!("已自动连接 CSP，二维码窗口可以关掉了").into()));
                    }
                    self.refused = None;
                    return Ok(Backend::Csp(c));
                }
                Err(csp::Error::Rejected(_)) => self.refused = Some((now, Instant::now())),
                Err(_) => return Err((explain(&Door::Waking), false)),
            }
        }
        match self.finder.peek().filter(|p| self.spent.as_deref() != Some(&p.password)) {
            Some(p) => self.pair(p).map_err(|e| (e, true)),
            None => {
                self.asked = true;
                Err((if first_time { t(ASK).into() } else { tr!("配对已失效。{0}", t(ASK)) }, true))
            }
        }
    }

    /// 記得的配對一個一個試。
    fn knock(&self, known: Vec<csp::Session>, port: u16) -> Result<csp::Client, csp::Error> {
        let mut result = Err(csp::Error::Rejected(String::new()));
        for s in known {
            let s = csp::Session { port, ..s };
            result = csp::Client::reconnect(&s);
            match &result {
                Err(csp::Error::Rejected(_)) => {}
                Err(_) => break,
                Ok(_) => {
                    let _ = self.store.keep(&s); // 存不了也不影響這次使用
                    break;
                }
            }
        }
        result
    }

    fn pair(&mut self, p: protocol::Pairing) -> Result<Backend, String> {
        let password = p.password.clone();
        match csp::Client::pair(p) {
            Ok((c, session)) => {
                (self.refused, self.asked) = (None, false);
                self.notice(match self.store.keep(&session) {
                    Ok(()) => Ok(tr!("连接成功，以后会自动连接。二维码窗口可以关掉了").into()),
                    Err(e) => Err(tr!("已连接，但无法保存配对，下次还要再扫描：{0}", e)),
                });
                Ok(Backend::Csp(c))
            }
            Err(e) => {
                if matches!(e, csp::Error::Rejected(_)) {
                    self.spent = Some(password);
                }
                Err(e.to_string())
            }
        }
    }

    fn send(&mut self, rgb: Rgb, done: bool) {
        let ok = match &mut self.backend {
            None => return,
            // 快捷鍵模式每次都要動到焦點，放開滑鼠才送
            Some(Backend::Pick(_)) if !done => return,
            Some(Backend::Pick(p)) => {
                match p.set(rgb) {
                    Some(false) => self.failures += 1,
                    Some(true) => self.failures = 0,
                    None => {}
                }
                if self.failures == 3 {
                    self.notice(Err(tr!("颜色似乎没有设置成功。请检查绘画软件的“屏幕拾色”快捷键是否为 Ctrl+Shift+Alt+{0}", self.opt.key as char)));
                }
                true
            }
            Some(Backend::Csp(c)) => !matches!(c.set_color(rgb), Err(csp::Error::Offline(_))),
            Some(Backend::Memory(m)) => m.alive() && m.set(rgb),
            Some(Backend::Photoshop(p)) => match p.set(rgb) {
                Ok(()) => true,
                Err(e) => photoshop::busy(e),
            },
        };
        self.sent = Some((rgb, Instant::now()));
        if !ok {
            self.dropped();
        }
    }

    fn dropped(&mut self) {
        let was_csp = matches!(self.backend, Some(Backend::Csp(_)));
        self.lost();
        self.status(false, if was_csp { tr!("连接已断开") } else { tr!("正在等待绘画软件") }, false);
    }

    fn poll(&mut self) {
        if self.sent.is_some_and(|(_, t)| t.elapsed() < SETTLE) {
            return;
        }
        let untrusted = self.opt.screen_untrusted;
        let read = match &mut self.backend {
            None => return,
            Some(Backend::Csp(c)) => match c.color() {
                Err(csp::Error::Offline(_)) => Err(()),
                Err(_) => Ok(None),
                Ok(_) if self.opt.fallback => Ok((!untrusted).then(|| self.csp_pixel()).flatten()),
                Ok(v) => Ok(v),
            },
            Some(Backend::Pick(p)) if p.alive() => Ok(if untrusted { None } else { p.get() }),
            Some(Backend::Memory(m)) if m.alive() => m.get().map(Some).ok_or(()),
            Some(Backend::Photoshop(p)) => match p.get() {
                Ok(v) => Ok(v),
                Err(e) if photoshop::busy(e) => Ok(None),
                Err(_) => Err(()),
            },
            _ => Err(()),
        };
        match read {
            Err(()) => self.dropped(),
            Ok(Some(c)) if self.seen != Some(c) => {
                self.seen = Some(c);
                // 只差量化誤差就是我們自己剛送出去的顏色
                if !self.sent.is_some_and(|(s, _)| nearly_same(s, c)) {
                    self.sent = None;
                    self.emit(Event::Color(c));
                }
            }
            Ok(_) => {}
        }
    }

    fn csp_pixel(&self) -> Option<Rgb> {
        let at = pick::swatch(&self.ini.lock().unwrap())?;
        pick::read_swatch(Window::main_of(door::CSP)?, at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_to_hsv;
    use crate::config::temp_dir;

    #[test]
    fn mode_survives_original_config_keys() {
        let mut ini = Ini::load(temp_dir("mode").join("c.ini")).unwrap();
        for m in Mode::ALL {
            m.to_ini(&mut ini);
            assert_eq!(Mode::from_ini(&ini), m);
        }
    }

    use csp::tests::{fake_csp, Fake};
    use protocol::Pairing;

    /// 假的 CSP 與它的外觀：有沒有開、有沒有在等連接、有沒有顯示二維碼。
    #[derive(Clone)]
    struct Desk {
        csp: Arc<Mutex<Fake>>,
        door: Arc<Mutex<Door>>,
        qr: Arc<Mutex<Option<String>>>,
        port: u16,
    }

    impl Finder for Desk {
        fn door(&mut self, _: Option<u16>) -> Door {
            self.door.lock().unwrap().clone()
        }
        fn peek(&mut self) -> Option<Pairing> {
            let password = self.qr.lock().unwrap().clone()?;
            Some(Pairing { port: self.port, password, generation: "G#1:2022.12".into() })
        }
        fn scan(&mut self) -> Option<Pairing> {
            self.peek()
        }
    }

    struct Rig {
        desk: Desk,
        store: Store,
        dir: std::path::PathBuf,
        tx: Sender<Cmd>,
        rx: Receiver<Event>,
    }

    impl Rig {
        fn new(name: &str, password: &str, saved: Option<&str>, door: Door) -> Self {
            let csp = Arc::new(Mutex::new(Fake { password: password.into(), ..Default::default() }));
            let port = fake_csp(csp.clone());
            let desk = Desk { csp, door: Arc::new(Mutex::new(door)), qr: Default::default(), port };
            let dir = temp_dir(name);
            let _ = std::fs::remove_file(dir.join("session.json"));
            let _ = std::fs::remove_file(dir.join("shared.json"));
            let store = || Store::at(dir.join("session.json"), Some(dir.join("shared.json")));
            if let Some(p) = saved {
                store().keep(&session(port, p)).unwrap();
            }
            let ini = Arc::new(Mutex::new(Ini::load(dir.join("Config.ini")).unwrap()));
            let opt = Options { mode: Mode::CspDirect, key: b'P', csp5: false, fallback: false, screen_untrusted: false };
            let (tx, rx) = spawn(opt, ini, store(), Box::new(desk.clone()), || {});
            Self { desk, store: store(), dir, tx, rx }
        }
        fn open(&self, run: u32) -> Door {
            Door::Open { pid: run, port: self.desk.port }
        }
        /// CSP 關掉（`None`）或重新開啟。
        fn restart(&self, run: Option<u32>) {
            self.desk.csp.lock().unwrap().run += 1;
            *self.desk.door.lock().unwrap() = run.map_or(Door::Absent, |r| self.open(r));
        }
        fn next(&self) -> Event {
            self.rx.recv_timeout(Duration::from_secs(6)).expect("沒有等到事件")
        }
        /// 等到狀態變成這樣，中間的其他事件收集起來。
        fn until(&self, ready: bool, text: &str) -> Vec<Event> {
            let mut before = vec![];
            loop {
                match self.next() {
                    Event::Status(s) if s.ready == ready && s.text.contains(text) => return before,
                    e => before.push(e),
                }
            }
        }
        fn quiet(&self, ms: u64) {
            let e = self.rx.recv_timeout(Duration::from_millis(ms));
            assert!(e.is_err(), "不該有事件：{e:?}");
        }
    }

    fn session(port: u16, password: &str) -> csp::Session {
        csp::Session { host: "127.0.0.1".into(), port, password: password.into(), generation: "G#1:2022.12".into() }
    }

    fn hsv(rgb: Rgb) -> [u64; 3] {
        rgb_to_hsv(rgb).map(|v| (v * u32::MAX as f64).round() as u64)
    }

    /// 完整走一遍：自動重連 → 送色 → 軟體端換色會回報、自己的回音不會。
    #[test]
    fn worker_syncs_both_ways_with_csp() {
        let r = Rig::new("worker", "pw", Some("pw"), Door::Absent);
        r.until(false, "等待 CSP 打开");
        r.restart(Some(1));
        r.until(true, "已连接");
        assert_eq!(r.next(), Event::Color([0, 0, 0]));

        for i in 0..200u8 {
            r.tx.send(Cmd::Color { rgb: [i, 40, 90], done: i == 199 }).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(5);
        while r.desk.csp.lock().unwrap().hsv != hsv([199, 40, 90]) {
            assert!(Instant::now() < until, "顏色沒有送達");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(r.desk.csp.lock().unwrap().sets < 200, "拖曳中的顏色應該合併");
        r.quiet(1500); // 不回報自己送出的顏色

        r.desk.csp.lock().unwrap().hsv = hsv([10, 220, 30]);
        assert_eq!(r.next(), Event::Color([10, 220, 30]));
    }

    /// 先開 Halo 還是先開 CSP、CSP 中途重開幾次，都不用按任何東西。
    #[test]
    fn reconnects_every_time_csp_comes_back() {
        let r = Rig::new("reopen", "pw", Some("pw"), Door::Absent);
        r.until(false, "等待 CSP 打开");
        for run in 1..=3 {
            // 剛開啟時還沒有在等連接，或忙著載入
            *r.desk.door.lock().unwrap() = Door::Waking;
            r.until(false, "正在启动");
            r.restart(Some(run));
            let before = r.until(true, "已连接");
            assert!(before.iter().all(|e| !matches!(e, Event::Notice { .. })), "平常重連不必打擾：{before:?}");
            assert_eq!(r.next(), Event::Color([0, 0, 0]));
            r.restart(None);
            r.until(false, "连接已断开");
            r.until(false, "等待 CSP 打开");
        }
        assert_eq!(r.desk.csp.lock().unwrap().knocks, 3, "每次開啟只要敲一次門");
    }

    /// 第一次使用、或換了配對：打開二維碼視窗就會自己連上，之後記得住。
    #[test]
    fn pairs_by_itself_when_the_code_appears() {
        for (i, saved) in [None, Some("outdated")].into_iter().enumerate() {
            let r = Rig::new(&format!("pair{i}"), "on the qr", saved, Door::Shut);
            let e = r.next();
            assert_eq!(e, Event::Status(Status { ready: false, text: ASK.into(), ask: true }));
            *r.desk.door.lock().unwrap() = r.open(1);
            if saved.is_some() {
                r.until(false, "配对已失效");
            }
            *r.desk.qr.lock().unwrap() = Some("on the qr".into());
            let before = r.until(true, "已连接");
            assert!(matches!(&before[..], [Event::Notice { ok: true, text }] if text.contains("以后会自动连接")), "{before:?}");
            let kept = r.store.all();
            assert_eq!(kept[0].password, r.desk.csp.lock().unwrap().password);
            assert_eq!(kept.len(), 1 + saved.iter().count());

            // 二維碼關掉、CSP 重開：用新的配對自動連上
            *r.desk.qr.lock().unwrap() = None;
            r.restart(None);
            r.until(false, "等待 CSP 打开");
            r.restart(Some(2));
            r.until(true, "已连接");
        }
    }

    /// 配對失效時不會一直敲門；別的資料夾裡的 Halo 配對好了，這一份馬上也能用。
    #[test]
    fn a_refused_pairing_waits_for_something_new() {
        let r = Rig::new("refused", "right", Some("wrong"), Door::Absent);
        *r.desk.door.lock().unwrap() = r.open(1);
        r.until(false, "配对已失效");
        // 失敗過的二維碼也只試一次
        *r.desk.qr.lock().unwrap() = Some("old code".into());
        r.until(false, "拒绝了连接");
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(r.desk.csp.lock().unwrap().knocks, 2);
        let other = Store::at(r.dir.join("elsewhere.json"), Some(r.dir.join("shared.json")));
        other.keep(&session(r.desk.port, "right")).unwrap();
        r.until(true, "已连接");
        assert_eq!(r.store.all()[0].password, "right");
    }

    /// CSP 套濾鏡、存大檔時好幾秒沒有回應，也不能把連線斷掉。
    #[test]
    fn a_busy_csp_is_not_dropped() {
        let r = Rig::new("busy", "pw", Some("pw"), Door::Absent);
        r.restart(Some(1));
        r.until(true, "已连接");
        assert_eq!(r.next(), Event::Color([0, 0, 0]));
        r.desk.csp.lock().unwrap().busy = true;
        r.quiet(1200);
        {
            let mut c = r.desk.csp.lock().unwrap();
            (c.busy, c.hsv) = (false, hsv([90, 30, 200]));
        }
        assert_eq!(r.next(), Event::Color([90, 30, 200]));
        assert_eq!(r.desk.csp.lock().unwrap().knocks, 1);
        // 連得好好的，按「檢查連接」不會斷開重連
        r.tx.send(Cmd::Connect).unwrap();
        let before = r.until(true, "已连接");
        assert!(before.is_empty(), "{before:?}");
        assert_eq!(r.next(), Event::Notice { ok: true, text: "连接正常".into() });
        assert_eq!(r.desk.csp.lock().unwrap().knocks, 1);
    }

    #[test]
    fn says_who_holds_the_connection() {
        let r = Rig::new("taken", "pw", Some("pw"), Door::Taken("kroma.exe".into()));
        r.until(false, "kroma.exe 正连着 CSP");
        r.restart(Some(1));
        r.until(true, "已连接");
    }
}
