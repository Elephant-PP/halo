//! 與繪畫軟體的連接。所有可能卡住的動作都在背景執行緒，介面不會停頓。

pub mod csp;
pub mod memory;
pub mod photoshop;
pub mod pick;
pub mod protocol;
pub mod qr;

use crate::{color::{nearly_same, Rgb}, config::Ini, win::Window};
use std::{
    path::PathBuf,
    sync::{mpsc::{self, Receiver, RecvTimeoutError, Sender}, Arc, Mutex},
    time::{Duration, Instant},
};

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
            Mode::CspDirect => "CSP 直连",
            Mode::Pick => "CSP/优动漫 通用",
            Mode::Udm => "优动漫 直接写入",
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

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Color(Rgb),
    Status { ready: bool, text: String },
    Notice { ok: bool, text: String },
}

enum Backend {
    Csp(csp::Client),
    Pick(pick::Pick),
    Memory(memory::Writer),
    Photoshop(photoshop::Photoshop),
}

struct Worker {
    opt: Options,
    ini: SharedIni,
    session: PathBuf,
    out: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
    backend: Option<Backend>,
    status: Option<(bool, String)>,
    search: memory::Search,
    retry: Instant,
    /// 自動重連已經試過，等使用者按連接
    gave_up: bool,
    sent: Option<(Rgb, Instant)>,
    seen: Option<Rgb>,
    failures: u32,
}

pub fn spawn(opt: Options, ini: SharedIni, session: PathBuf, wake: impl Fn() + Send + 'static) -> (Sender<Cmd>, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let (out, events) = mpsc::channel();
    std::thread::spawn(move || {
        Worker {
            opt, ini, session, out, wake: Box::new(wake), backend: None, status: None,
            search: Default::default(), retry: Instant::now(), gave_up: false, sent: None, seen: None, failures: 0,
        }.run(rx)
    });
    (tx, events)
}

const SETTLE: Duration = Duration::from_millis(250);

impl Worker {
    fn emit(&self, e: Event) {
        let _ = self.out.send(e);
        (self.wake)();
    }

    fn notice(&self, r: Result<String, String>) {
        let ok = r.is_ok();
        self.emit(Event::Notice { ok, text: r.unwrap_or_else(|e| e) });
    }

    fn status(&mut self, ready: bool, text: impl Into<String>) {
        let s = (ready, text.into());
        if self.status.as_ref() != Some(&s) {
            self.emit(Event::Status { ready, text: s.1.clone() });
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
            w.pid() == std::process::id() || ["clipstudiopaint.exe", "sai2.exe", "sai.exe", "photoshop.exe"].contains(&exe.as_str())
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
                        (Mode::CspDirect, _) if self.opt.fallback => pick::bind_swatch(p, Some("clipstudiopaint.exe"), &mut ini),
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
                return self.notice(Err(format!("无法写入 Config.ini：{e}")));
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
        self.gave_up = false;
        self.retry = Instant::now();
        self.sent = None;
        self.seen = None;
        self.failures = 0;
    }

    fn lost(&mut self) {
        self.backend = None;
        self.retry = Instant::now();
    }

    /// CSP：先試上次的配對，失效才掃 QR code。其他模式：立刻重試一次。
    fn connect(&mut self) {
        self.reset();
        if self.opt.mode != Mode::CspDirect {
            return;
        }
        let saved = csp::Session::load(&self.session).and_then(|s| csp::Client::reconnect(&s).ok());
        if let Some(c) = saved {
            self.backend = Some(Backend::Csp(c));
            self.status(true, "已连接");
            return;
        }
        self.gave_up = true;
        let paired = qr::scan().and_then(|p| csp::Client::pair(p).map_err(|e| e.to_string()));
        match paired {
            Ok((c, session)) => {
                self.backend = Some(Backend::Csp(c));
                self.status(true, "已连接");
                match session.save(&self.session) {
                    Ok(()) => self.notice(Ok("连接成功，可以关闭 CSP 的二维码窗口了".into())),
                    Err(e) => self.notice(Err(format!("已连接，但无法保存 session.json：{e}"))),
                }
            }
            Err(e) => {
                self.status(false, "未连接 CSP，点击连接");
                self.notice(Err(e));
            }
        }
    }

    fn ensure_open(&mut self) {
        if self.backend.is_some() || self.gave_up || Instant::now() < self.retry {
            return;
        }
        self.retry = Instant::now() + Duration::from_secs(2);
        let opened = match self.opt.mode {
            Mode::CspDirect => {
                // 與原版相同：自動重連只試一次，之後由使用者按連接
                self.gave_up = true;
                match csp::Session::load(&self.session) {
                    None => Err("未连接 CSP，点击连接".to_owned()),
                    Some(s) => csp::Client::reconnect(&s).map(Backend::Csp).map_err(|_| "自动重连失败，点击连接".to_owned()),
                }
            }
            Mode::Pick => pick::Pick::open(&self.ini.lock().unwrap(), self.opt.key, self.opt.csp5).map(Backend::Pick),
            Mode::Photoshop => photoshop::Photoshop::attach().map(Backend::Photoshop),
            m => memory::Writer::open(m.memory().expect("其餘模式都是直接寫入"), &self.ini.lock().unwrap()).map(Backend::Memory),
        };
        match opened {
            Ok(b) => {
                self.backend = Some(b);
                self.status(true, "已连接");
            }
            Err(e) => self.status(false, e),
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
                    self.notice(Err(format!(
                        "颜色似乎没有设置成功。请检查绘画软件的“屏幕拾色”快捷键是否为 Ctrl+Shift+Alt+{}", self.opt.key as char
                    )));
                }
                true
            }
            Some(Backend::Csp(c)) => c.set_color(rgb).is_ok(),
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
        self.gave_up = false;
        self.status(false, if was_csp { "连接已断开" } else { "正在等待绘画软件" });
    }

    fn poll(&mut self) {
        if self.sent.is_some_and(|(_, t)| t.elapsed() < SETTLE) {
            return;
        }
        let untrusted = self.opt.screen_untrusted;
        let read = match &mut self.backend {
            None => return,
            Some(Backend::Csp(c)) => match c.color() {
                Err(_) => Err(()),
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
        pick::read_swatch(Window::main_of("clipstudiopaint.exe")?, at)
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

    /// 完整走一遍：自動重連 → 送色 → 軟體端換色會回報、自己的回音不會。
    #[test]
    fn worker_syncs_both_ways_with_csp() {
        let st = Arc::new(Mutex::new(csp::tests::Fake { password: "pw".into(), ..Default::default() }));
        let port = csp::tests::fake_csp(st.clone());
        let dir = temp_dir("worker");
        csp::Session { host: "127.0.0.1".into(), port, password: "pw".into(), generation: "G#1:2022.12".into() }
            .save(&dir.join("session.json")).unwrap();
        let ini = Arc::new(Mutex::new(Ini::load(dir.join("Config.ini")).unwrap()));
        let opt = Options { mode: Mode::CspDirect, key: b'P', csp5: false, fallback: false, screen_untrusted: false };
        let (tx, rx) = spawn(opt, ini, dir.join("session.json"), || {});
        let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next(), Event::Status { ready: true, text: "已连接".into() });
        assert_eq!(next(), Event::Color([0, 0, 0]));

        for i in 0..200u8 {
            tx.send(Cmd::Color { rgb: [i, 40, 90], done: i == 199 }).unwrap();
        }
        let until = Instant::now() + Duration::from_secs(5);
        let want = rgb_to_hsv([199, 40, 90]).map(|v| (v * u32::MAX as f64).round() as u64);
        while st.lock().unwrap().hsv != want {
            assert!(Instant::now() < until, "顏色沒有送達");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(st.lock().unwrap().sets < 200, "拖曳中的顏色應該合併");
        assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err(), "不該回報自己送出的顏色");

        st.lock().unwrap().hsv = rgb_to_hsv([10, 220, 30]).map(|v| (v * u32::MAX as f64).round() as u64);
        assert_eq!(next(), Event::Color([10, 220, 30]));
    }
}
