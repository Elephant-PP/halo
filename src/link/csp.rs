//! CSP 直連模式的用戶端。

use super::{pace, protocol::*};
use crate::color::{hsv_to_rgb, rgb_to_hsv, Rgb};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

/// 與原版 session.json 相同的欄位，兩個版本可以共用。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub host: String,
    pub port: u16,
    pub password: String,
    pub generation: String,
}

impl Session {
    pub fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::config::write_atomic(path, &serde_json::to_vec(self)?)
    }
}

#[derive(Debug, PartialEq)]
pub enum Error {
    /// 連不上或連線中斷，稍後可以重試。
    Offline(String),
    /// 連線還在，只是 CSP 正忙（套用濾鏡、存大檔），暫時沒有回應。
    Busy,
    /// CSP 拒絕了配對資訊，需要重新掃描。
    Rejected(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Offline(s) => write!(f, "{s}"),
            Error::Busy => f.write_str(tr!("CSP 没有回应")),
            Error::Rejected(s) => f.write_str(&tr!("CSP 拒绝了连接（{0}）", s)),
        }
    }
}

fn offline(e: impl std::fmt::Display) -> Error {
    Error::Offline(e.to_string())
}

const REPLY_TIMEOUT: Duration = pace(3000);
/// CSP 剛開啟時可能要好一會兒才回應。太早放棄，它忙完只會看到一個斷掉的連接。
const GREETING: Duration = Duration::from_secs(12);
const HEARTBEAT: Duration = Duration::from_secs(3);
const FULL: f64 = u32::MAX as f64;

pub struct Client {
    stream: TcpStream,
    decoder: Decoder,
    serial: u32,
    /// 0 = 主色、1 = 副色；寫入時要對應 CSP 目前選中的那一格。
    slot: u64,
    last_beat: Instant,
}

impl Client {
    /// 用 QR code 內容首次配對，成功後回傳可供下次重連的 Session。
    pub fn pair(p: Pairing) -> Result<(Self, Session), Error> {
        let mut raw = [0u8; 6];
        getrandom::getrandom(&mut raw).map_err(offline)?;
        let session = Session {
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: p.port,
            password: base64(&raw),
            generation: p.generation,
        };
        Ok((Self::open(&session, &p.password)?, session))
    }

    pub fn reconnect(s: &Session) -> Result<Self, Error> {
        Self::open(s, RECONNECT_MARKER)
    }

    fn open(s: &Session, current: &str) -> Result<Self, Error> {
        // 只連本機，不理會檔案裡被改成其他主機的位址。
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, s.port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(offline)?;
        stream.set_nodelay(true).map_err(offline)?;
        stream.set_write_timeout(Some(REPLY_TIMEOUT)).map_err(offline)?;
        let mut c = Self { stream, decoder: Decoder::default(), serial: 0, slot: 0, last_beat: Instant::now() };
        let auth = json!([s.generation, obfuscate(current), obfuscate(&s.password)]);
        let r = c.ask("Authenticate", &auth.to_string(), GREETING)?;
        if !r.ok {
            let why = serde_json::from_str::<Value>(&r.detail).ok()
                .and_then(|v| v["AuthErrorReason"].as_str().map(str::to_owned));
            return Err(match why.as_deref() {
                Some("ServerUnready") => offline(tr!("CSP 还没有准备好")),
                why => Error::Rejected(why.unwrap_or(tr!("未知原因")).to_owned()),
            });
        }
        c.beat()?;
        c.call("GetModifyKeyString", r#"{"CtrlPushed":false,"AltPushed":false,"ShiftPushed":false}"#)?;
        c.call("GetServerSelectedTabKind", "")?;
        c.call("SetServerSelectedTabKind", "")?;
        c.beat()?;
        Ok(c)
    }

    fn call(&mut self, command: &str, detail: &str) -> Result<Reply, Error> {
        self.ask(command, detail, REPLY_TIMEOUT)
    }

    fn ask(&mut self, command: &str, detail: &str, wait: Duration) -> Result<Reply, Error> {
        let serial = self.serial;
        self.serial = self.serial.wrapping_add(1);
        self.stream.write_all(&encode(command, serial, detail)).map_err(offline)?;
        let deadline = Instant::now() + wait;
        let mut buf = [0u8; 4096];
        loop {
            while let Some(r) = self.decoder.next().map_err(offline)? {
                if r.serial == Some(serial) {
                    return Ok(r);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Busy); // 遲來的回覆會因為序號不同而略過
            }
            self.stream.set_read_timeout(Some(left)).map_err(offline)?;
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(offline(tr!("CSP 已断开连接"))),
                Ok(n) => self.decoder.push(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(offline(e)),
            }
        }
    }

    fn beat(&mut self) -> Result<(), Error> {
        self.call("TellHeartbeat", r#"{"IdleTimerResetRequested":true}"#)?;
        self.last_beat = Instant::now();
        Ok(())
    }

    /// 讀取目前顏色；選中透明色或 CSP 暫時沒有回報時為 `None`。
    pub fn color(&mut self) -> Result<Option<Rgb>, Error> {
        if self.last_beat.elapsed() > HEARTBEAT {
            self.beat()?;
        }
        let r = self.call("SyncColorCircleUIState", r#"{"IsManipulating":false,"HSVColorMainH":0,"HSVColorMainS":0,"HSVColorMainV":0,"CurrentColorIndex":0,"ColorSelectionModel":"HSV"}"#)?;
        let Ok(v) = serde_json::from_str::<Value>(&r.detail) else { return Ok(None) };
        if let Some(i) = v["CurrentColorIndex"].as_u64() {
            self.slot = i.min(1);
        }
        if v["IsCurrentColorTransparent"] == true {
            return Ok(None);
        }
        let slot = if self.slot == 1 { "Sub" } else { "Main" };
        let part = |c: &str| {
            v[format!("HSVColor{slot}{c}")].as_f64().or_else(|| v[format!("HSVColor{c}")].as_f64())
        };
        Ok(match (part("H"), part("S"), part("V")) {
            (Some(h), Some(s), Some(v)) => Some(hsv_to_rgb([h / FULL, s / FULL, v / FULL])),
            _ => None,
        })
    }

    /// `Ok(false)` 是 CSP 這時不接受改色（例如開著對話框），連線沒有問題。
    pub fn set_color(&mut self, rgb: Rgb) -> Result<bool, Error> {
        let [h, s, v] = rgb_to_hsv(rgb).map(|x| (x * FULL).round() as u64);
        let detail = json!({
            "ColorSpaceKind": "HSV", "IsColorTransparent": false,
            "HSVColorH": h, "HSVColorS": s, "HSVColorV": v, "ColorIndex": self.slot,
        });
        Ok(self.call("SetCurrentColor", &detail.to_string())?.ok)
    }
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks_exact(3).flat_map(|c| {
        let n = u32::from_be_bytes([0, c[0], c[1], c[2]]);
        [18, 12, 6, 0].map(|s| T[(n >> s) as usize & 63] as char)
    }).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::protocol::tests::{deobfuscate, reply};
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Fake {
        pub hsv: [u64; 3],
        pub password: String,
        pub slot: u64,
        pub sets: usize,
        /// 收到幾次配對要求
        pub knocks: usize,
        /// 加一就等於重開：舊的連線全部斷掉
        pub run: u32,
        /// 忙到沒空回應
        pub busy: bool,
        /// 開著對話框，不接受改色
        pub locked: bool,
    }

    /// 行為與 CSP 相同的本機假伺服器。
    pub fn fake_csp(state: Arc<Mutex<Fake>>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap();
            let state = state.clone();
            std::thread::spawn(move || {
                let mut d = Decoder::default();
                let mut buf = [0u8; 512];
                let mut authed = false;
                let run = state.lock().unwrap().run;
                s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                loop {
                    let n = match s.read(&mut buf) {
                        Ok(0) => return,
                        Ok(n) => n,
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => 0,
                        Err(_) => return,
                    };
                    if state.lock().unwrap().run != run {
                        return;
                    }
                    d.push(&buf[..n]);
                    while state.lock().unwrap().busy {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    while let Some(r) = d.next().unwrap() {
                        let mut st = state.lock().unwrap();
                        let v: Value = serde_json::from_str(&r.detail).unwrap_or_default();
                        let (mut ok, mut out) = (authed, String::new());
                        match r.command.as_str() {
                            "Authenticate" => {
                                st.knocks += 1;
                                let cur = deobfuscate(v[1].as_str().unwrap());
                                let new = deobfuscate(v[2].as_str().unwrap());
                                ok = if cur == RECONNECT_MARKER { new == st.password } else { cur == st.password };
                                if ok { st.password = new } else { out = r#"{"AuthErrorReason":"PasswordMismatch"}"#.into() }
                                authed = ok;
                            }
                            "SyncColorCircleUIState" => {
                                let [h, s, vv] = st.hsv;
                                let k = if st.slot == 1 { "Sub" } else { "Main" };
                                out = format!(r#"{{"HSVColor{k}H":{h},"HSVColor{k}S":{s},"HSVColor{k}V":{vv},"CurrentColorIndex":{},"IsCurrentColorTransparent":false}}"#, st.slot);
                            }
                            "SetCurrentColor" if st.locked => ok = false,
                            "SetCurrentColor" => {
                                assert_eq!(v["ColorIndex"], st.slot);
                                st.hsv = ["HSVColorH", "HSVColorS", "HSVColorV"].map(|k| v[k].as_u64().unwrap());
                                st.sets += 1;
                            }
                            _ => {}
                        }
                        // 夾帶一則無關訊息，用戶端必須靠序號跳過
                        s.write_all(&reply(true, "Noise", 9999, "{}")).unwrap();
                        s.write_all(&reply(ok, &r.command, r.serial.unwrap(), &out)).unwrap();
                    }
                }
            });
        });
        port
    }

    #[test]
    fn pair_set_read_and_reconnect() {
        let st = Arc::new(Mutex::new(Fake { password: "first".into(), ..Default::default() }));
        let port = fake_csp(st.clone());
        let pairing = |pw: &str| Pairing { port, password: pw.into(), generation: "G#1:2022.12".into() };
        assert!(matches!(Client::pair(pairing("wrong")), Err(Error::Rejected(r)) if r == "PasswordMismatch"));

        let (mut c, session) = Client::pair(pairing("first")).unwrap();
        for rgb in [[255, 0, 0], [12, 200, 77], [0, 0, 0], [255; 3], [128, 127, 129]] {
            c.set_color(rgb).unwrap();
            assert_eq!(c.color().unwrap(), Some(rgb));
        }
        st.lock().unwrap().slot = 1;
        c.color().unwrap();
        c.set_color([9, 8, 7]).unwrap(); // 假伺服器會檢查寫進的是副色

        drop(c);
        let mut c = Client::reconnect(&session).unwrap();
        assert_eq!(c.color().unwrap(), Some([9, 8, 7]));
        let stale = Session { password: "old".into(), ..session };
        assert!(matches!(Client::reconnect(&stale), Err(Error::Rejected(_))));
    }

    /// 對話框開著時改不了顏色，但連線要留著。
    #[test]
    fn a_refused_color_keeps_the_connection() {
        let st = Arc::new(Mutex::new(Fake { password: "pw".into(), locked: true, ..Default::default() }));
        let port = fake_csp(st.clone());
        let s = Session { host: "127.0.0.1".into(), port, password: "pw".into(), generation: "g".into() };
        let mut c = Client::reconnect(&s).unwrap();
        assert_eq!(c.set_color([1, 2, 3]), Ok(false));
        st.lock().unwrap().locked = false;
        assert_eq!(c.set_color([1, 2, 3]), Ok(true));
        assert_eq!(c.color(), Ok(Some([1, 2, 3])));
    }

    #[test]
    fn nothing_listening_is_offline() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let s = Session { host: "127.0.0.1".into(), port, password: "x".into(), generation: "g".into() };
        assert!(matches!(Client::reconnect(&s), Err(Error::Offline(_))));
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFB, 0xFF, 0xBF]), "+/+/");
    }
}
