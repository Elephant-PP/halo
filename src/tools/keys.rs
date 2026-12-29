//! 快捷鍵的寫法：與設定檔文字互轉、給人看的名稱。沿用原版（AutoHotkey）的記號。

use crate::lang::t;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

/// 一組快捷鍵。`also` 不為 0 時是兩個普通鍵一起按，例如 X + C。
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Combo {
    pub mods: u32,
    pub key: u32,
    pub also: u32,
}

/// （設定檔裡的名稱, 顯示名稱, 按鍵碼）；字母和數字另外處理。
const KEYS: &[(&str, &str, VIRTUAL_KEY)] = &[
    ("Space", "空格", VK_SPACE), ("Tab", "Tab", VK_TAB), ("Enter", "Enter", VK_RETURN), ("Backspace", "退格", VK_BACK),
    ("Insert", "Insert", VK_INSERT), ("Delete", "Delete", VK_DELETE), ("Home", "Home", VK_HOME), ("End", "End", VK_END),
    ("PgUp", "PageUp", VK_PRIOR), ("PgDn", "PageDown", VK_NEXT),
    ("Up", "↑", VK_UP), ("Down", "↓", VK_DOWN), ("Left", "←", VK_LEFT), ("Right", "→", VK_RIGHT),
    ("F1", "F1", VK_F1), ("F2", "F2", VK_F2), ("F3", "F3", VK_F3), ("F4", "F4", VK_F4), ("F5", "F5", VK_F5), ("F6", "F6", VK_F6),
    ("F7", "F7", VK_F7), ("F8", "F8", VK_F8), ("F9", "F9", VK_F9), ("F10", "F10", VK_F10), ("F11", "F11", VK_F11), ("F12", "F12", VK_F12),
    ("F13", "F13", VK_F13), ("F14", "F14", VK_F14), ("F15", "F15", VK_F15), ("F16", "F16", VK_F16), ("F17", "F17", VK_F17), ("F18", "F18", VK_F18),
    ("F19", "F19", VK_F19), ("F20", "F20", VK_F20), ("F21", "F21", VK_F21), ("F22", "F22", VK_F22), ("F23", "F23", VK_F23), ("F24", "F24", VK_F24),
    ("Numpad0", "Num 0", VK_NUMPAD0), ("Numpad1", "Num 1", VK_NUMPAD1), ("Numpad2", "Num 2", VK_NUMPAD2), ("Numpad3", "Num 3", VK_NUMPAD3),
    ("Numpad4", "Num 4", VK_NUMPAD4), ("Numpad5", "Num 5", VK_NUMPAD5), ("Numpad6", "Num 6", VK_NUMPAD6), ("Numpad7", "Num 7", VK_NUMPAD7),
    ("Numpad8", "Num 8", VK_NUMPAD8), ("Numpad9", "Num 9", VK_NUMPAD9),
    (",", ",", VK_OEM_COMMA), (".", ".", VK_OEM_PERIOD), ("/", "/", VK_OEM_2), (";", ";", VK_OEM_1), ("'", "'", VK_OEM_7),
    ("[", "[", VK_OEM_4), ("]", "]", VK_OEM_6), ("\\", "\\", VK_OEM_5), ("-", "-", VK_OEM_MINUS), ("=", "=", VK_OEM_PLUS), ("`", "`", VK_OEM_3),
];

const MODS: [(u32, char, &str); 4] = [(MOD_CONTROL, '^', "Ctrl"), (MOD_ALT, '!', "Alt"), (MOD_SHIFT, '+', "Shift"), (MOD_WIN, '#', "Win")];

fn code(name: &str) -> Option<u32> {
    let name = name.trim();
    match name.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => return Some(c.to_ascii_uppercase() as u32),
        _ => {}
    }
    let name = match name.to_ascii_uppercase().as_str() {
        "INS" => "Insert",
        "DEL" => "Delete",
        "BS" => "Backspace",
        _ => name,
    };
    KEYS.iter().find(|k| k.0.eq_ignore_ascii_case(name)).map(|k| k.2 as u32)
}

pub fn key_label(vk: u32) -> Option<&'static str> {
    const CHARS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    KEYS.iter().find(|k| k.2 as u32 == vk).map(|k| t(k.1))
        .or_else(|| CHARS.bytes().position(|c| c as u32 == vk).map(|i| &CHARS[i..=i]))
}

pub fn mod_labels(mods: u32) -> Vec<&'static str> {
    MODS.iter().filter(|m| mods & m.0 != 0).map(|m| m.2).collect()
}

/// 這個按鍵能不能轉交給繪畫軟體。單獨的修飾鍵、媒體鍵，以及 Alt+F4 這類管理視窗的不行。
pub fn passable(key: u32, mods: u32) -> bool {
    let window = mods & MOD_ALT != 0 && matches!(key as u16, VK_F4 | VK_SPACE | VK_TAB);
    key_label(key).is_some() && mods & MOD_WIN == 0 && !window
}

/// 取色器視窗自己會用到的按鍵。
pub fn ours(key: u32, mods: u32) -> bool {
    mods & (MOD_CONTROL | MOD_ALT) == 0
        && (matches!(key as u8, b'A' | b'D' | b'S' | b'W' | b'Q' | b'E' | b'H' | b'M' | b'1'..=b'5') || matches!(key as u16, VK_TAB | VK_LEFT..=VK_DOWN))
}

impl Combo {
    pub fn new(mods: u32, key: u32) -> Self {
        Self { mods, key, also: 0 }
    }

    /// 解析 `^` Ctrl、`!` Alt、`+` Shift、`#` Win 加按鍵名稱；兩鍵一起按寫成 `x&c`。
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let keys = s.trim_start_matches(['^', '!', '+', '#']);
        // `^+` 這種只有符號的寫法，最後一個符號其實不是按鍵
        let mods = s[..s.len() - keys.len()].chars().fold(0, |m, c| m | MODS.iter().find(|x| x.1 == c).map_or(0, |x| x.0));
        let (key, also) = match keys.split_once('&') {
            Some((a, b)) => (code(a)?, code(b)?),
            None => (code(keys)?, 0),
        };
        Some(Self { mods, key, also })
    }

    /// 能不能當全域快捷鍵：單獨一個字母會讓人無法打字，兩鍵一起按就沒有這個問題。
    pub fn usable(self) -> bool {
        if self.also != 0 {
            return self.key != self.also && key_label(self.key).is_some() && key_label(self.also).is_some();
        }
        key_label(self.key).is_some() && (self.mods != 0 || matches!(self.key as u16, VK_F1..=VK_F24 | VK_NUMPAD0..=VK_NUMPAD9))
    }

    pub fn is_pair(self) -> bool {
        self.also != 0
    }

    /// 兩鍵組合不分先後。
    pub fn same(self, o: Self) -> bool {
        self.mods == o.mods && ((self.key, self.also) == (o.key, o.also) || (self.key, self.also) == (o.also, o.key))
    }

    /// 轉回設定檔的寫法。
    pub fn to_text(self) -> String {
        let mut s: String = MODS.iter().filter(|m| self.mods & m.0 != 0).map(|m| m.1).collect();
        let name = |vk: u32| KEYS.iter().find(|k| k.2 as u32 == vk)
            .map_or_else(|| key_label(vk).unwrap_or_default().to_ascii_lowercase(), |k| k.0.to_owned());
        s += &name(self.key);
        if self.also != 0 {
            s += "&";
            s += &name(self.also);
        }
        s
    }

    /// 畫成鍵帽時的各段文字。
    pub fn labels(self) -> Vec<&'static str> {
        let mut v = mod_labels(self.mods);
        v.extend(key_label(self.key));
        v.extend(key_label(self.also).filter(|_| self.also != 0));
        v
    }

    /// 給人看的寫法，例如 Ctrl+Alt+K。
    pub fn pretty(self) -> String {
        self.labels().join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_from_original() {
        let c = |m, k: u16| Some(Combo::new(m, k as u32));
        assert_eq!(Combo::parse("^!k"), c(MOD_CONTROL | MOD_ALT, b'K' as u16));
        assert_eq!(Combo::parse(" ^+K "), c(MOD_CONTROL | MOD_SHIFT, b'K' as u16));
        assert_eq!(Combo::parse("#Space"), c(MOD_WIN, VK_SPACE));
        assert_eq!(Combo::parse("F2"), c(0, VK_F2));
        assert_eq!(Combo::parse("!Numpad3"), c(MOD_ALT, VK_NUMPAD3));
        assert_eq!(Combo::parse("^del"), c(MOD_CONTROL, VK_DELETE));
        for bad in ["", "^", "^!", "^F25", "^键", "Ctrl+K", "x&", "&c", "x&c&v"] {
            assert_eq!(Combo::parse(bad), None, "{bad}");
        }
        assert!(!Combo::parse("k").unwrap().usable(), "單獨一個字母不能當快捷鍵");
    }

    #[test]
    fn painting_shortcuts_are_passed_on() {
        let to_app = |s: &str| Combo::parse(s).is_some_and(|c| passable(c.key, c.mods) && !ours(c.key, c.mods));
        for s in ["^s", "^+s", "^z", "^y", "^a", "!d", "b", "p", "Space", "[", "]", "F5", "Delete", "^Left", "Numpad0"] {
            assert!(to_app(s), "{s} 應該交給繪畫軟體");
        }
        for s in ["a", "d", "s", "w", "q", "e", "h", "m", "+s", "1", "5", "Tab", "+Tab", "Up", "!F4", "!Space", "#d"] {
            assert!(!to_app(s), "{s} 應該留在 Halo");
        }
        // 單獨的修飾鍵與媒體鍵
        for vk in [VK_CONTROL, VK_LMENU, VK_SHIFT, VK_CAPITAL, VK_VOLUME_UP, VK_ESCAPE, VK_PROCESSKEY] {
            assert!(!passable(vk as u32, 0), "{vk}");
        }
    }

    #[test]
    fn two_keys_together() {
        let c = Combo::parse("x&c").unwrap();
        assert_eq!((c.key, c.also, c.mods), (b'X' as u32, b'C' as u32, 0));
        assert!(c.usable() && c.is_pair() && c.same(Combo::parse("C&X").unwrap()));
        assert!(!c.same(Combo::parse("x&v").unwrap()) && !c.same(Combo::parse("^x&c").unwrap()));
        assert_eq!((c.to_text().as_str(), c.pretty().as_str()), ("x&c", "X+C"));
        assert!(!Combo::parse("x&x").unwrap().usable());
    }

    #[test]
    fn every_key_survives_saving() {
        for vk in 0..256 {
            if key_label(vk).is_some() {
                let c = Combo::new(MOD_CONTROL | MOD_WIN, vk);
                assert_eq!(Combo::parse(&c.to_text()), Some(c), "{}", c.to_text());
                let pair = Combo { mods: 0, key: vk, also: VK_F20 as u32 };
                assert_eq!(Combo::parse(&pair.to_text()), Some(pair), "{}", pair.to_text());
            }
        }
        assert_eq!(Combo::new(MOD_CONTROL | MOD_ALT, b'K' as u32).to_text(), "^!k");
        assert_eq!(Combo::parse("#Space").unwrap().pretty(), "Win+空格");
    }
}
