//! 介面語言。程式裡一律寫簡體中文，顯示時查 `lang/texts.txt` 換成目前的語言。

use std::{
    collections::HashMap,
    fmt::{Display, Write},
    sync::{atomic::{AtomicU8, Ordering::Relaxed}, OnceLock},
};

const TEXTS: &str = include_str!("lang/texts.txt");

/// `tr!("文字")` 查出目前語言的寫法；有參數時依序填進 `{0}`、`{1}`……
macro_rules! tr {
    ($s:literal) => { $crate::lang::t($s) };
    ($s:literal, $($a:expr),+ $(,)?) => { $crate::lang::fill($crate::lang::t($s), &[$(&$a as &dyn std::fmt::Display),+]) };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang { Hans, Hant, En, Ja, Ko, Es, Fr, De, Pt }

impl Lang {
    /// 也是 `texts.txt` 裡每一段的行序。
    pub const ALL: [Lang; 9] = [Lang::Hans, Lang::Hant, Lang::En, Lang::Ja, Lang::Ko, Lang::Es, Lang::Fr, Lang::De, Lang::Pt];

    /// 寫進設定檔的代號。
    pub fn code(self) -> &'static str {
        ["zh-Hans", "zh-Hant", "en", "ja", "ko", "es", "fr", "de", "pt"][self as usize]
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.code().eq_ignore_ascii_case(s))
    }

    /// 用自己的語言寫的名稱，看不懂目前的介面也找得到。
    pub fn name(self) -> &'static str {
        ["简体中文", "繁體中文", "English", "日本語", "한국어", "Español", "Français", "Deutsch", "Português"][self as usize]
    }

    /// 系統的語言標記，例如 zh-TW、en-US。不支援的語言回傳 `None`。
    fn of_tag(tag: &str) -> Option<Self> {
        let tag = tag.to_ascii_lowercase();
        let mut parts = tag.split('-');
        match parts.next()? {
            "zh" => Some(if parts.any(|p| matches!(p, "hant" | "tw" | "hk" | "mo")) { Lang::Hant } else { Lang::Hans }),
            main => Self::ALL[2..].iter().copied().find(|l| l.code() == main),
        }
    }

    /// 依 Windows 的顯示語言決定；都不支援時用英文。
    pub fn system() -> Self {
        crate::win::ui_languages().iter().find_map(|t| Self::of_tag(t)).unwrap_or(Lang::En)
    }

    /// 方塊字：標籤短，一格放得下幾個字。
    pub fn dense(self) -> bool {
        matches!(self, Lang::Hans | Lang::Hant | Lang::Ja | Lang::Ko)
    }

    /// 自己繪製的小視窗用的字型。
    pub fn face(self) -> &'static str {
        match self {
            Lang::Hans => "Microsoft YaHei UI",
            Lang::Hant => "Microsoft JhengHei UI",
            Lang::Ja => "Yu Gothic UI",
            Lang::Ko => "Malgun Gothic",
            _ => "Segoe UI",
        }
    }

    /// 主介面優先使用的字型檔與檔內編號。
    pub fn font(self) -> (&'static str, u32) {
        match self {
            Lang::Hans => ("msyh.ttc", 0),
            Lang::Hant => ("msjh.ttc", 0),
            Lang::Ja => ("YuGothM.ttc", 1),
            Lang::Ko => ("malgun.ttf", 0),
            _ => ("segoeui.ttf", 0),
        }
    }
}

static NOW: AtomicU8 = AtomicU8::new(0);

// 測試是平行跑的，各自用各自的語言
#[cfg(test)]
thread_local!(static FORCED: std::cell::Cell<Lang> = const { std::cell::Cell::new(Lang::Hans) });

pub fn now() -> Lang {
    #[cfg(test)]
    return FORCED.get();
    #[cfg(not(test))]
    Lang::ALL[NOW.load(Relaxed) as usize]
}

pub fn set(l: Lang) {
    #[cfg(test)]
    FORCED.set(l);
    NOW.store(l as u8, Relaxed);
}

/// 每一段是同一句話：第一行是程式裡的原文，其餘依 `Lang::ALL` 的順序。
fn entries() -> impl Iterator<Item = Vec<&'static str>> {
    let mut lines = TEXTS.lines().filter(|l| !l.starts_with("# "));
    std::iter::from_fn(move || {
        let first = lines.find(|l| !l.is_empty())?;
        Some(std::iter::once(first).chain(lines.by_ref().take_while(|l| !l.is_empty())).collect())
    })
}

fn table(l: Lang) -> &'static HashMap<&'static str, &'static str> {
    static TABLES: [OnceLock<HashMap<&str, &str>>; 9] = [const { OnceLock::new() }; 9];
    // 檔案裡一行一句，要換行的地方寫成 \n
    let plain = |s: &'static str| if s.contains("\\n") { &*s.replace("\\n", "\n").leak() } else { s };
    TABLES[l as usize].get_or_init(|| entries().map(|e| (plain(e[0]), plain(e[l as usize]))).collect())
}

/// 換成目前的語言。
pub fn t(s: &'static str) -> &'static str {
    match now() {
        Lang::Hans => s,
        l => {
            let found = table(l).get(s).copied();
            debug_assert!(found.is_some() || !s.chars().any(is_han), "沒有翻譯：{s}");
            found.unwrap_or(s)
        }
    }
}

/// 快捷欄按鈕上的短標籤；沒有另外寫的就用一般的譯文。
pub fn short(s: &'static str) -> &'static str {
    match now() {
        Lang::Hans => s,
        l => table(l).get(&*format!("~{s}")).copied().unwrap_or_else(|| t(s)),
    }
}

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9FFF}')
}

/// 把 `{0}`、`{1}`……換成對應的內容。
pub fn fill(s: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while let Some((head, tail)) = rest.split_once('{') {
        out += head;
        let (n, tail) = tail.split_once('}').expect("譯文都檢查過");
        let _ = write!(out, "{}", args[n.parse::<usize>().expect("譯文都檢查過")]);
        rest = tail;
    }
    out + rest
}

/// 剛換了語言：之前用 `old` 顯示的一句話，現在該怎麼寫。含有參數的句子認不出來。
pub fn again(text: &str, old: Lang) -> Option<&'static str> {
    table(old).iter().find(|e| *e.1 == text).map(|e| t(e.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs, path::Path};

    fn slots(s: &str) -> BTreeSet<&str> {
        s.split('{').skip(1).filter_map(|x| x.split_once('}')).map(|x| x.0).collect()
    }

    #[test]
    fn every_text_has_all_languages() {
        let mut seen = BTreeSet::new();
        for e in entries() {
            assert_eq!(e.len(), 9, "行數不對：{e:?}");
            assert!(seen.insert(e[0]), "重複：{}", e[0]);
            for (l, x) in Lang::ALL.iter().zip(&e) {
                assert_eq!(slots(x), slots(e[0]), "{l:?} 的參數不同：{x}");
                assert_eq!(x.matches("\\n").count(), e[0].matches("\\n").count(), "{l:?} 的換行不同：{x}");
                assert_eq!(x.trim(), *x, "{l:?} 前後有空白");
                // 原作者的名字照寫
                assert!(l.dense() && *l != Lang::Ko || !x.replace("秫稻", "").chars().any(is_han), "{l:?} 混進漢字：{x}");
            }
        }
        assert!(seen.len() > 300);
    }

    /// 程式裡每一句 `tr!` 都查得到。
    #[test]
    fn every_text_in_the_source_is_listed() {
        fn visit(dir: &Path, known: &HashMap<&str, &str>, n: &mut usize) {
            for f in fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                if f.is_dir() {
                    visit(&f, known, n);
                } else if f.extension().is_some_and(|x| x == "rs") && !f.ends_with("lang.rs") {
                    let text = fs::read_to_string(&f).unwrap();
                    for part in text.split("tr!(\"").skip(1) {
                        let end = part.char_indices().find(|&(i, c)| c == '"' && !part[..i].ends_with('\\')).unwrap().0;
                        let s = part[..end].replace("\\n", "\n").replace("\\\"", "\"");
                        assert!(known.contains_key(&*s) || !s.chars().any(is_han), "{}：沒有翻譯「{s}」", f.display());
                        *n += 1;
                    }
                }
            }
        }
        let mut n = 0;
        visit(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), table(Lang::En), &mut n);
        assert!(n > 200, "只找到 {n} 句");
    }

    #[test]
    fn windows_language_tags() {
        for (tag, l) in [("zh-CN", Lang::Hans), ("zh-Hans-SG", Lang::Hans), ("zh-TW", Lang::Hant), ("zh-Hant-HK", Lang::Hant), ("zh-MO", Lang::Hant),
            ("en-US", Lang::En), ("ja", Lang::Ja), ("ko-KR", Lang::Ko), ("es-MX", Lang::Es), ("fr-CA", Lang::Fr), ("de-AT", Lang::De), ("pt-BR", Lang::Pt)] {
            assert_eq!(Lang::of_tag(tag), Some(l), "{tag}");
        }
        assert_eq!((Lang::of_tag("ru-RU"), Lang::of_tag("")), (None, None));
        for l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        assert_eq!(Lang::from_code("auto"), None);
    }

    #[test]
    fn switching_language_translates_what_is_on_screen() {
        assert_eq!(tr!("已连接"), "已连接");
        set(Lang::En);
        assert_eq!((tr!("已连接"), &*tr!("已删除 {0}", "#FF8800")), ("Connected", "Deleted #FF8800"));
        assert_eq!(short("黑白滤镜"), "Grayscale");
        assert_eq!(short("嵌入"), t("嵌入"));
        set(Lang::De);
        assert_eq!(again("Connected", Lang::En), Some("Verbunden"));
        assert_eq!(again("something else", Lang::En), None);
        assert!(tr!("选几支颜料，在这里涂抹混合\n右键吸取颜色").contains('\n'));
    }
}
