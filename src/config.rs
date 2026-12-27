//! Config.ini：沿用原版的鍵名，讀寫時保留不認識的內容。

use std::{fs, io, path::{Path, PathBuf}};

#[derive(Clone, Debug)]
enum Line {
    Section(String),
    Pair(String, String),
    Other(String),
}

#[derive(Clone, Debug)]
pub struct Ini {
    path: PathBuf,
    lines: Vec<Line>,
    utf16: bool,
    dirty: bool,
}

pub const SETTINGS: &str = "settings";

fn decode(bytes: &[u8]) -> (String, bool) {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return (String::from_utf16_lossy(&units), true);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    (String::from_utf8_lossy(bytes).into_owned(), false)
}

impl Ini {
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let (text, utf16) = match fs::read(&path) {
            Ok(b) => decode(&b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (String::new(), false),
            Err(e) => return Err(e),
        };
        let lines = text
            .lines()
            .map(|raw| {
                let t = raw.trim();
                if let Some(name) = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                    Line::Section(name.trim().to_owned())
                } else if t.starts_with(';') || t.starts_with('#') {
                    Line::Other(raw.to_owned())
                } else if let Some((k, v)) = t.split_once('=') {
                    Line::Pair(k.trim().to_owned(), v.trim().to_owned())
                } else {
                    Line::Other(raw.to_owned())
                }
            })
            .collect();
        Ok(Self { path, lines, utf16, dirty: false })
    }

    /// 該區段的行範圍（不含標題行）。
    fn section(&self, name: &str) -> Option<std::ops::Range<usize>> {
        let is_head = |l: &Line| matches!(l, Line::Section(_));
        let start = self.lines.iter()
            .position(|l| matches!(l, Line::Section(s) if s.eq_ignore_ascii_case(name)))? + 1;
        let end = self.lines[start..].iter().position(is_head).map_or(self.lines.len(), |n| start + n);
        Some(start..end)
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.lines[self.section(section)?].iter().find_map(|l| match l {
            Line::Pair(k, v) if k.eq_ignore_ascii_case(key) => Some(v.as_str()),
            _ => None,
        })
    }

    pub fn parse<T: std::str::FromStr>(&self, section: &str, key: &str) -> Option<T> {
        self.get(section, key)?.parse().ok()
    }

    pub fn flag(&self, key: &str, default: bool) -> bool {
        match self.get(SETTINGS, key).map(str::to_ascii_lowercase).as_deref() {
            Some("true" | "1") => true,
            Some("false" | "0") => false,
            _ => default,
        }
    }

    pub fn set(&mut self, section: &str, key: &str, value: impl ToString) {
        // 換行會破壞檔案結構
        let value = value.to_string().replace(['\r', '\n'], " ");
        if self.get(section, key) == Some(value.as_str()) {
            return;
        }
        self.dirty = true;
        let Some(range) = self.section(section) else {
            self.lines.push(Line::Section(section.to_owned()));
            self.lines.push(Line::Pair(key.to_owned(), value));
            return;
        };
        for l in &mut self.lines[range.clone()] {
            if let Line::Pair(k, v) = l {
                if k.eq_ignore_ascii_case(key) {
                    *v = value;
                    return;
                }
            }
        }
        // 插在區段最後一個非空白行之後
        let blank = |l: &Line| matches!(l, Line::Other(s) if s.trim().is_empty());
        let tail = self.lines[range.clone()].iter().rev().take_while(|l| blank(l)).count();
        self.lines.insert(range.end - tail, Line::Pair(key.to_owned(), value));
    }

    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let mut text = String::new();
        for l in &self.lines {
            match l {
                Line::Section(s) => text += &format!("[{s}]"),
                Line::Pair(k, v) => text += &format!("{k}={v}"),
                Line::Other(s) => text += s,
            }
            text += "\r\n";
        }
        let bytes = if self.utf16 {
            [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
        } else {
            text.into_bytes()
        };
        write_atomic(&self.path, &bytes)?;
        self.dirty = false;
        Ok(())
    }
}

/// 先寫暫存檔再改名，中途當機不會留下半個檔案。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// 設定檔放在程式旁邊，與原版相同。
pub fn data_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default()
}

#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("halo-test-{}-{name}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_unknown_content_and_original_keys() {
        let p = temp_dir("ini").join("Config.ini");
        fs::write(&p, "; note\r\n[settings]\r\nsimple_ui=true\r\nmystery=7\r\n\r\n[other]\r\na=b=c\r\n").unwrap();
        let mut ini = Ini::load(&p).unwrap();
        assert!(ini.flag("simple_ui", false));
        assert_eq!(ini.get("other", "a"), Some("b=c"));
        ini.set(SETTINGS, "simple_ui", false);
        ini.set(SETTINGS, "new_key", 3);
        ini.set("window", "x", -12);
        ini.save().unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "; note\r\n[settings]\r\nsimple_ui=false\r\nmystery=7\r\nnew_key=3\r\n\r\n[other]\r\na=b=c\r\n[window]\r\nx=-12\r\n"
        );
        assert_eq!(Ini::load(&p).unwrap().parse::<i32>("window", "x"), Some(-12));
    }

    #[test]
    fn utf16_file_stays_utf16() {
        let p = temp_dir("ini16").join("hotkey.ini");
        let mut b = vec![0xFF, 0xFE];
        b.extend("[settings]\r\nauto_hide=0\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        fs::write(&p, b).unwrap();
        let mut ini = Ini::load(&p).unwrap();
        ini.set(SETTINGS, "auto_hide", 1);
        ini.save().unwrap();
        assert!(fs::read(&p).unwrap().starts_with(&[0xFF, 0xFE]));
        assert!(Ini::load(&p).unwrap().flag("auto_hide", false));
    }

    #[test]
    fn missing_file_is_empty() {
        let ini = Ini::load(temp_dir("none").join("nope.ini")).unwrap();
        assert!(ini.flag("x", true));
        assert_eq!(ini.get("a", "b"), None);
    }
}
