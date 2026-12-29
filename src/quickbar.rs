//! 快捷欄的內容：有哪些功能可以放、使用者選了哪些、順序如何。

use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

/// 可以放進快捷欄的一項功能。
pub struct Item {
    /// 存進設定檔的名稱，不能改
    pub id: &'static str,
    /// 按鈕上的字，最多四個漢字；其他語言見 `label`
    pub short: &'static str,
    /// 滑鼠停留時顯示的完整名稱
    pub name: &'static str,
    /// 系統圖示字型裡的字元；`None` 畫成顏色圓點
    pub icon: Option<char>,
    pub group: usize,
}

impl Item {
    /// 按鈕上顯示的字，用目前的語言
    pub fn label(&self) -> &'static str {
        crate::lang::short(self.short)
    }
}

pub const GROUPS: [&str; 6] = ["颜色区", "调整颜色", "打开面板", "工具", "界面开关", "连接"];

const fn item(group: usize, id: &'static str, short: &'static str, name: &'static str, icon: char) -> Item {
    Item { id, short, name, icon: Some(icon), group }
}
const fn dot(id: &'static str, short: &'static str, name: &'static str) -> Item {
    Item { id, short, name, icon: None, group: 1 }
}

/// 第一組是佔滿一整排的顏色區，其餘都是按鈕。界面開關的名稱就是 Config.ini 的鍵名。
pub const ITEMS: &[Item] = &[
    item(0, "picker", "取色面板", "取色面板，直接拖动选择颜色", '\u{E790}'),
    item(0, "recent", "最近颜色", "最近用过的颜色", '\u{E81C}'),
    item(0, "palette", "当前色板", "当前色板里的颜色", '\u{E8A9}'),
    item(0, "harmony", "配色方案", "互补、类似、三角、四角等配色", '\u{E771}'),
    item(0, "ramp", "明暗阶梯", "同一色相由暗到亮", '\u{E9E9}'),
    item(0, "mix", "油彩过渡", "上一个颜色到当前颜色，按油彩混合", '\u{E76D}'),
    dot("swap", "换回", "换回上一个颜色"),
    dot("complement", "互补色", "换成互补色"),
    dot("lighter", "变亮", "提高亮度"),
    dot("darker", "变暗", "降低亮度"),
    dot("vivid", "更鲜艳", "提高彩度"),
    dot("muted", "更灰", "降低彩度"),
    dot("hue_back", "色相 −", "色相往回转"),
    dot("hue_next", "色相 +", "色相往前转"),
    item(1, "save", "存入色板", "把当前颜色存入色板", '\u{E734}'),
    item(1, "copy", "复制色值", "复制当前颜色的 HEX 色值", '\u{E8C8}'),
    item(2, "tab_palette", "色板", "打开色板", '\u{E790}'),
    item(2, "tab_harmony", "配色", "打开配色", '\u{E771}'),
    item(2, "tab_ramp", "明暗", "打开明暗阶梯", '\u{E9E9}'),
    item(2, "tab_oil", "油彩混合", "打开油彩混合", '\u{E76D}'),
    item(2, "tab_water", "水彩混合", "打开水彩混合", '\u{EB42}'),
    item(2, "import", "导入色板", "导入色板文件", '\u{E8B5}'),
    item(2, "export", "导出色板", "导出当前色板", '\u{EDE1}'),
    item(3, "gray", "黑白滤镜", "开关黑白滤镜，检查明暗关系", '\u{E793}'),
    item(3, "window", "显示隐藏", "显示或隐藏 Halo 窗口", '\u{E890}'),
    item(3, "auto_hide", "自动隐藏", "离开绘画软件时自动隐藏 Halo", '\u{ED1A}'),
    item(3, "settings", "设置", "打开设置与说明", '\u{E713}'),
    item(3, "menu", "菜单", "打开 Halo 菜单", '\u{E700}'),
    item(4, "embed_csp", "嵌入", "嵌入绘画软件窗口", '\u{E8A0}'),
    item(4, "show_palette", "下方面板", "展开或收起色板与配色", '\u{E90E}'),
    item(4, "simple_ui", "简化界面", "简化界面", '\u{E73F}'),
    item(4, "slider_only", "仅滑动条", "仅显示滑动条", '\u{E8FD}'),
    item(4, "vertical_pickers", "纵向排列", "纵向排列取色面板", '\u{E8CB}'),
    item(4, "enable_color_wheel", "色轮", "使用色轮", '\u{E7AD}'),
    item(4, "dynamic_colorwheel_color", "色轮跟随", "色轮跟随当前颜色", '\u{E8B1}'),
    item(4, "dark_theme", "深色模式", "深色模式", '\u{E708}'),
    item(4, "square_window", "方形窗口", "方形窗口", '\u{E739}'),
    item(4, "edge_hide", "贴边隐藏", "自动贴边隐藏", '\u{E746}'),
    item(4, "global_hotkeys", "全局按键", "全局调色快捷键", '\u{E765}'),
    item(5, "connect", "重新连接", "重新连接绘画软件", '\u{E72C}'),
    item(5, "fallback", "兼容模式", "CSP 直连的兼容模式", '\u{E9D9}'),
    item(5, "csp5", "CSP 5.0", "通用模式兼容 CSP 5.0", '\u{E916}'),
    item(5, "mode_csp", "CSP", "切换到 CSP 直连", '\u{E71B}'),
    item(5, "mode_pick", "通用模式", "切换到 CSP/优动漫 通用", '\u{E71B}'),
    item(5, "mode_udm", "优动漫", "切换到优动漫 直接写入", '\u{E71B}'),
    item(5, "mode_sai2", "SAI2", "切换到 SAI2", '\u{E71B}'),
    item(5, "mode_sai1", "SAI1", "切换到 SAI1", '\u{E71B}'),
    item(5, "mode_ps", "PS", "切换到 Photoshop", '\u{E71B}'),
];

pub fn find(id: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|i| i.id == id)
}

/// 快捷欄裡的一格：內建功能，或使用者自己加的按鍵。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Entry {
    Item(String),
    Key { name: String, keys: String },
}

impl Entry {
    /// 新版本才有的功能在這裡認不出來，保留在設定檔裡但不顯示。
    pub fn known(&self) -> bool {
        match self {
            Entry::Item(id) => find(id).is_some(),
            Entry::Key { keys, .. } => crate::tools::Combo::parse(keys).is_some(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 兩個普通鍵的組合，平常只在繪畫軟體和 Halo 裡有效
    pub everywhere: bool,
    pub items: Vec<Entry>,
}

const DEFAULT: [&str; 15] = [
    "picker", "recent", "ramp",
    "swap", "complement", "lighter", "darker", "save", "copy",
    "tab_palette", "tab_oil", "tab_water", "gray", "window", "menu",
];

impl Default for Config {
    fn default() -> Self {
        Self { everywhere: false, items: DEFAULT.map(|i| Entry::Item(i.into())).into() }
    }
}

impl Config {
    /// 讀不懂的檔案改名保留，改用預設內容。
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let Ok(bytes) = fs::read(path) else { return (Self::default(), None) };
        match serde_json::from_slice(&bytes) {
            Ok(c) => (c, None),
            Err(e) => {
                let keep = path.with_extension("broken.json");
                let note = match fs::rename(path, &keep) {
                    Ok(()) => tr!("quickbar.json 无法读取（{0}），已改名为 {1} 保留。", e, keep.display()),
                    Err(e) => tr!("quickbar.json 无法读取，也无法改名保留：{0}", e),
                };
                (Self::default(), Some(note))
            }
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::config::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn has(&self, id: &str) -> bool {
        self.items.iter().any(|e| matches!(e, Entry::Item(i) if i == id))
    }

    /// 把第 `from` 格移到第 `to` 格的位置。
    pub fn shift(&mut self, from: usize, to: usize) {
        if from < self.items.len() && to < self.items.len() {
            let e = self.items.remove(from);
            self.items.insert(to, e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::temp_dir;

    #[test]
    fn catalogue_is_consistent() {
        for (i, a) in ITEMS.iter().enumerate() {
            assert!(ITEMS[..i].iter().all(|b| b.id != a.id), "重複：{}", a.id);
            assert!(a.group < GROUPS.len() && a.short.chars().filter(|c| !c.is_ascii()).count() <= 4, "{}", a.id);
        }
        assert!(ITEMS.windows(2).all(|w| w[0].group <= w[1].group), "同組的要排在一起");
        assert!(Config::default().items.iter().all(Entry::known));
    }

    #[test]
    fn config_round_trip_keeps_order_custom_keys_and_unknown_items() {
        let p = temp_dir("bar").join("quickbar.json");
        fs::write(&p, r#"{"items":["gray",{"name":"撤销","keys":"^z"},"from_the_future","swap"]}"#).unwrap();
        let (mut c, note) = Config::load(&p);
        assert!(note.is_none() && !c.everywhere);
        assert_eq!(c.items.iter().map(Entry::known).collect::<Vec<_>>(), [true, true, false, true]);
        c.shift(3, 0);
        c.everywhere = true;
        c.save(&p).unwrap();
        let again = Config::load(&p).0;
        assert_eq!(again, c);
        assert_eq!(again.items[0], Entry::Item("swap".into()));
        assert!(again.has("from_the_future"));
    }

    #[test]
    fn broken_file_is_kept() {
        let p = temp_dir("barbad").join("quickbar.json");
        fs::write(&p, "{oops").unwrap();
        let (c, note) = Config::load(&p);
        assert_eq!(c, Config::default());
        assert!(note.unwrap().contains("broken"));
        assert_eq!(fs::read_to_string(p.with_extension("broken.json")).unwrap(), "{oops");
    }
}
