//! CSP「連接智慧型手機」的訊息格式。依公開的協議資料獨立實作。

pub const TERM: u8 = 0x00;
const RS: u8 = 0x1E;
const REQUEST: u8 = 0x01;
const OK: u8 = 0x06;
const ERR: u8 = 0x15;
/// 正常回覆只有幾百位元組；超過就當作對方不是 CSP。
const MAX_FRAME: usize = 1 << 20;

const QR_KEY: [u8; 7] = [0x74, 0xB2, 0x92, 0x5B, 0x4A, 0x21, 0xDA];
const AUTH_KEY: [u8; 7] = [0xB6, 0xD5, 0x92, 0xC4, 0xA7, 0x83, 0xE1];
pub const QR_PREFIX: &str = "https://companion.clip-studio.com/";
pub const RECONNECT_MARKER: &str = "{{(([[reconnection request marker]]))}}\r\n";

fn xor(data: impl IntoIterator<Item = u8>, key: [u8; 7]) -> Vec<u8> {
    data.into_iter().zip(key.into_iter().cycle()).map(|(a, b)| a ^ b).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn obfuscate(s: &str) -> String {
    xor(s.bytes(), AUTH_KEY).iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, PartialEq)]
pub struct Pairing {
    pub port: u16,
    pub password: String,
    pub generation: String,
}

pub fn parse_qr(url: &str) -> Option<Pairing> {
    let query = url.strip_prefix(QR_PREFIX)?.split_once('?')?.1;
    let s = query.split('#').next()?.split('&').find_map(|kv| kv.strip_prefix("s="))?;
    let plain = String::from_utf8(xor(unhex(s)?, QR_KEY)).ok()?;
    // 第一欄是 IP 清單。CSP 就在本機，一律走 127.0.0.1，斷網也能用。
    let mut f = plain.split('\t').skip(1);
    Some(Pairing {
        port: f.next()?.trim().parse().ok()?,
        password: f.next()?.to_owned(),
        generation: f.next()?.trim_end_matches(['\0', '\r', '\n']).to_owned(),
    })
}

pub fn encode(command: &str, serial: u32, detail: &str) -> Vec<u8> {
    let mut m = vec![REQUEST];
    for field in [
        "$tcp_remote_command_protocol_version=1.0".to_owned(),
        format!("$command={command}"),
        format!("$serial={serial}"),
        format!("$detail={detail}"),
    ] {
        m.extend(field.bytes());
        m.push(RS);
    }
    m.push(TERM);
    m
}

#[derive(Debug, Default, PartialEq)]
pub struct Reply {
    pub ok: bool,
    pub command: String,
    pub serial: Option<u32>,
    pub detail: String,
}

#[derive(Default)]
pub struct Decoder(Vec<u8>);

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// 取出下一則完整訊息；資料還不夠時回傳 `Ok(None)`。
    pub fn next(&mut self) -> Result<Option<Reply>, &'static str> {
        loop {
            let Some(end) = self.0.iter().position(|b| *b == TERM) else {
                return if self.0.len() > MAX_FRAME { Err("回复过长") } else { Ok(None) };
            };
            let frame: Vec<u8> = self.0.drain(..=end).collect();
            let body = &frame[..end];
            let Some(start) = body.iter().rposition(|b| matches!(*b, REQUEST | OK | ERR)) else { continue };
            let mut r = Reply { ok: body[start] == OK, ..Default::default() };
            for field in body[start + 1..].split(|b| *b == RS) {
                let field = String::from_utf8_lossy(field);
                match field.trim_start_matches('$').split_once('=') {
                    Some(("command", v)) => r.command = v.to_owned(),
                    Some(("serial", v)) => r.serial = v.parse().ok(),
                    Some(("detail", v)) => r.detail = v.to_owned(),
                    _ => {}
                }
            }
            return Ok(Some(r));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn make_qr(plain: &str) -> String {
        let s: String = xor(plain.bytes(), QR_KEY).iter().map(|b| format!("{b:02x}")).collect();
        format!("{QR_PREFIX}rc/zh-cn?s={s}")
    }

    pub fn deobfuscate(s: &str) -> String {
        String::from_utf8(xor(unhex(s).unwrap(), AUTH_KEY)).unwrap()
    }

    pub fn reply(ok: bool, command: &str, serial: u32, detail: &str) -> Vec<u8> {
        let mut m = encode(command, serial, detail);
        m[0] = if ok { OK } else { ERR };
        m
    }

    #[test]
    fn qr_url() {
        let p = parse_qr(&make_qr("192.168.1.10,10.0.0.5\t5678\tp4ssw0rd\tG#1:2022.12")).unwrap();
        assert_eq!(p, Pairing { port: 5678, password: "p4ssw0rd".into(), generation: "G#1:2022.12".into() });
        assert_eq!(parse_qr("https://example.com/?s=00"), None);
        assert_eq!(parse_qr(&make_qr("only\t70000\tx\ty")), None);
        assert_eq!(parse_qr(&format!("{QR_PREFIX}a?s=zz")), None);
    }

    #[test]
    fn split_and_merged_frames() {
        let mut bytes = reply(true, "TellHeartbeat", 1, "");
        bytes.extend(reply(false, "Authenticate", 2, r#"{"AuthErrorReason":"PasswordMismatch"}"#));
        let mut d = Decoder::default();
        let mut got = vec![];
        for b in &bytes {
            d.push(&[*b]);
            while let Some(r) = d.next().unwrap() {
                got.push(r);
            }
        }
        assert_eq!(got.len(), 2);
        assert!(got[0].ok && got[0].serial == Some(1) && got[0].detail.is_empty());
        assert!(!got[1].ok && got[1].detail.contains("PasswordMismatch"));
        d.push(&bytes);
        assert_eq!(d.next().unwrap().unwrap(), got[0]);
        assert_eq!(d.next().unwrap().unwrap(), got[1]);
        assert_eq!(d.next().unwrap(), None);
    }
}
