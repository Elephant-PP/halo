//! 色板庫：儲存、匯入、匯出。

use crate::color::{hex, hsv_to_rgb, parse_hex, Rgb};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fs, io, path::{Path, PathBuf}};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    #[serde(serialize_with = "ser_hex", deserialize_with = "de_hex")]
    pub color: Rgb,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

fn ser_hex<S: Serializer>(c: &Rgb, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&hex(*c))
}

fn de_hex<'de, D: Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
    let s = String::deserialize(d)?;
    parse_hex(&s).ok_or_else(|| serde::de::Error::custom(format!("bad color {s:?}")))
}

impl Swatch {
    pub fn new(color: Rgb) -> Self {
        Self { color, name: String::new() }
    }
    pub fn label(&self) -> String {
        if self.name.is_empty() { hex(self.color) } else { format!("{}  {}", self.name, hex(self.color)) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    pub name: String,
    #[serde(default)]
    pub colors: Vec<Swatch>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    pub current: usize,
    pub palettes: Vec<Palette>,
    #[serde(skip)]
    path: PathBuf,
}

impl Library {
    /// 讀不懂的檔案會改名保留，不會被空色板覆蓋。第二個回傳值是要告訴使用者的話。
    pub fn load(path: impl Into<PathBuf>) -> (Self, Option<String>) {
        let path = path.into();
        let mut notice = None;
        let mut lib = match fs::read(&path) {
            Ok(b) => serde_json::from_slice::<Library>(&b).unwrap_or_else(|e| {
                let keep = path.with_extension("broken.json");
                notice = Some(match fs::rename(&path, &keep) {
                    Ok(()) => tr!("palettes.json 无法读取（{0}），已改名为 {1} 保留。", e, keep.display()),
                    Err(e) => tr!("palettes.json 无法读取，也无法改名保留：{0}", e),
                });
                Library::empty()
            }),
            Err(_) => Library::empty(),
        };
        lib.path = path;
        if lib.palettes.is_empty() {
            lib.palettes.push(Palette { name: tr!("我的色板").into(), colors: vec![] });
        }
        lib.current = lib.current.min(lib.palettes.len() - 1);
        (lib, notice)
    }

    fn empty() -> Self {
        Self { current: 0, palettes: vec![], path: PathBuf::new() }
    }

    pub fn save(&self) -> io::Result<()> {
        crate::config::write_atomic(&self.path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn current(&self) -> &Palette {
        &self.palettes[self.current]
    }
    pub fn current_mut(&mut self) -> &mut Palette {
        &mut self.palettes[self.current]
    }

    /// 重名時自動加編號。
    pub fn add(&mut self, mut p: Palette) {
        let base = if p.name.trim().is_empty() { tr!("未命名").to_owned() } else { p.name.trim().to_owned() };
        p.name = base.clone();
        let mut n = 2;
        while self.palettes.iter().any(|q| q.name == p.name) {
            p.name = format!("{base} {n}");
            n += 1;
        }
        self.palettes.push(p);
        self.current = self.palettes.len() - 1;
    }

    /// 把一個顏色移到另一個位置，中間的依序遞補。
    pub fn move_color(&mut self, from: usize, to: usize) {
        let c = &mut self.current_mut().colors;
        if from < c.len() && to < c.len() {
            let s = c.remove(from);
            c.insert(to, s);
        }
    }

    pub fn remove_current(&mut self) -> Palette {
        let p = self.palettes.remove(self.current);
        if self.palettes.is_empty() {
            self.palettes.push(Palette { name: tr!("我的色板").into(), colors: vec![] });
        }
        self.current = self.current.min(self.palettes.len() - 1);
        p
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn to_gpl(p: &Palette) -> Vec<u8> {
    let mut s = format!("GIMP Palette\nName: {}\nColumns: 8\n#\n", one_line(&p.name));
    for c in &p.colors {
        let [r, g, b] = c.color;
        let name = if c.name.is_empty() { hex(c.color) } else { one_line(&c.name) };
        s += &format!("{r:3} {g:3} {b:3}\t{name}\n");
    }
    s.into_bytes()
}

/// Photoshop 色板：第 1 版資料後面接第 2 版（帶名稱）。
fn to_aco(p: &Palette) -> Vec<u8> {
    let mut out = vec![];
    let n = p.colors.len().min(u16::MAX as usize);
    for version in [1u16, 2] {
        out.extend(version.to_be_bytes());
        out.extend((n as u16).to_be_bytes());
        for c in &p.colors[..n] {
            out.extend([0, 0]);
            for v in c.color {
                out.extend((v as u16 * 257).to_be_bytes());
            }
            out.extend([0, 0]);
            if version == 2 {
                let name: Vec<u16> = if c.name.is_empty() { hex(c.color) } else { c.name.clone() }
                    .encode_utf16().chain([0]).collect();
                out.extend((name.len() as u32).to_be_bytes());
                out.extend(name.iter().flat_map(|u| u.to_be_bytes()));
            }
        }
    }
    out
}

fn to_hex_list(p: &Palette) -> Vec<u8> {
    p.colors.iter().map(|c| {
        if c.name.is_empty() { hex(c.color) + "\r\n" } else { format!("{} {}\r\n", hex(c.color), one_line(&c.name)) }
    }).collect::<String>().into_bytes()
}

pub fn export(p: &Palette, path: &Path) -> io::Result<()> {
    let bytes = match ext(path).as_str() {
        "gpl" => to_gpl(p),
        "aco" => to_aco(p),
        "txt" | "hex" => to_hex_list(p),
        e => return Err(bad(tr!("不支持的格式 .{0}", e))),
    };
    crate::config::write_atomic(path, &bytes)
}

pub fn import(path: &Path) -> io::Result<Palette> {
    let bytes = fs::read(path)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut p = match ext(path).as_str() {
        "gpl" => from_gpl(&String::from_utf8_lossy(&bytes))?,
        "aco" => from_aco(&bytes)?,
        "txt" | "hex" => from_hex_list(&String::from_utf8_lossy(&bytes)),
        e => return Err(bad(tr!("不支持的格式 .{0}", e))),
    };
    if p.colors.is_empty() {
        return Err(bad(tr!("文件里没有可用的颜色").into()));
    }
    if p.name.is_empty() {
        p.name = stem;
    }
    // 匯出時沒有名稱的顏色會以 HEX 代替，讀回來時還原成沒有名稱
    for c in &mut p.colors {
        if parse_hex(&c.name) == Some(c.color) {
            c.name.clear();
        }
    }
    Ok(p)
}

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}
fn bad(s: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

fn from_gpl(s: &str) -> io::Result<Palette> {
    let mut lines = s.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim) != Some("GIMP Palette") {
        return Err(bad(tr!("不是有效的 GPL 色板").into()));
    }
    let mut p = Palette::default();
    for l in lines.map(str::trim) {
        if let Some(n) = l.strip_prefix("Name:") {
            p.name = n.trim().into();
            continue;
        }
        let mut it = l.split_whitespace();
        let mut num = || it.next()?.parse::<u8>().ok();
        if let (Some(r), Some(g), Some(b)) = (num(), num(), num()) {
            p.colors.push(Swatch { color: [r, g, b], name: it.collect::<Vec<_>>().join(" ") });
        }
    }
    Ok(p)
}

fn from_hex_list(s: &str) -> Palette {
    let colors = s.trim_start_matches('\u{feff}').lines().filter_map(|l| {
        let l = l.trim();
        let (h, name) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
        Some(Swatch { color: parse_hex(h)?, name: name.trim().into() })
    }).collect();
    Palette { name: String::new(), colors }
}

fn from_aco(b: &[u8]) -> io::Result<Palette> {
    struct R<'a>(&'a [u8]);
    impl R<'_> {
        fn u16(&mut self) -> Option<u16> {
            let (h, t) = self.0.split_at_checked(2)?;
            self.0 = t;
            Some(u16::from_be_bytes([h[0], h[1]]))
        }
    }
    fn block(r: &mut R) -> Option<(u16, Vec<Swatch>)> {
        let version = r.u16()?;
        let mut out = vec![];
        for _ in 0..r.u16()? {
            let space = r.u16()?;
            let v = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            let name = if version == 2 {
                let len = ((r.u16()? as usize) << 16) | r.u16()? as usize;
                let units = (0..len).map(|_| r.u16()).collect::<Option<Vec<_>>>()?;
                String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned()
            } else {
                String::new()
            };
            let to8 = |x: u16| (x as f64 / 257.0).round() as u8;
            let color = match space {
                0 => [to8(v[0]), to8(v[1]), to8(v[2])],
                1 => hsv_to_rgb([0, 1, 2].map(|i| v[i] as f64 / 65535.0)),
                8 => [((10000.0 - v[0].min(10000) as f64) / 10000.0 * 255.0).round() as u8; 3],
                _ => continue, // CMYK / Lab 需要色彩描述檔才能準確換算
            };
            out.push(Swatch { color, name });
        }
        Some((version, out))
    }
    let mut r = R(b);
    let (v, first) = block(&mut r).ok_or_else(|| bad(tr!("ACO 文件已损坏").into()))?;
    if !(1..=2).contains(&v) {
        return Err(bad(tr!("不是有效的 ACO 色板").into()));
    }
    let colors = match block(&mut r) {
        Some((2, named)) if named.len() == first.len() => named,
        _ => first,
    };
    Ok(Palette { name: String::new(), colors })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::temp_dir;

    fn sample() -> Palette {
        Palette {
            name: "皮肤 A".into(),
            colors: vec![
                Swatch { color: [255, 200, 180], name: "亮部".into() },
                Swatch::new([1, 2, 3]),
                Swatch { color: [90, 40, 60], name: "阴影 二".into() },
            ],
        }
    }

    #[test]
    fn every_format_round_trips() {
        let d = temp_dir("pal");
        for e in ["gpl", "aco", "txt"] {
            let f = d.join(format!("皮肤 A.{e}"));
            export(&sample(), &f).unwrap();
            assert_eq!(import(&f).unwrap(), sample(), "{e}");
        }
        assert!(export(&sample(), &d.join("a.exe")).is_err());
    }

    #[test]
    fn damaged_files_are_errors_not_panics() {
        let full = to_aco(&sample());
        for n in 0..full.len() {
            let _ = from_aco(&full[..n]);
        }
        // 宣稱有超長名稱
        assert!(from_aco(&[0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]).is_err());
        assert!(from_gpl("hello").is_err());
    }

    #[test]
    fn broken_library_is_kept_aside() {
        let f = temp_dir("lib").join("palettes.json");
        fs::write(&f, "{oops").unwrap();
        let (lib, notice) = Library::load(&f);
        assert!(notice.is_some() && lib.palettes.len() == 1);
        assert_eq!(fs::read_to_string(f.with_extension("broken.json")).unwrap(), "{oops");
    }

    #[test]
    fn library_persists_and_dedupes_names() {
        let f = temp_dir("lib2").join("palettes.json");
        let (mut lib, _) = Library::load(&f);
        lib.add(sample());
        lib.add(sample());
        assert_eq!(lib.current().name, "皮肤 A 2");
        lib.save().unwrap();
        let (again, notice) = Library::load(&f);
        assert!(notice.is_none());
        assert_eq!((again.current, &again.palettes), (2, &lib.palettes));
        for _ in 0..5 {
            lib.remove_current();
        }
        assert_eq!(lib.palettes.len(), 1);
    }
}
