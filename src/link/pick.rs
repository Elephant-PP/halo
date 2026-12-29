//! 通用模式（CSP / 優動漫）：在滑鼠下顯示純色塊，再用快捷鍵觸發軟體的「屏幕拾色」。
//! 讀取則是看工具列前景色色塊的像素。

use crate::{color::{nearly_same, Rgb}, config::Ini, win::{self, Chip, Window}};
use std::{thread::sleep, time::Duration};

const SECTION: &str = "pick";

pub struct Pick {
    window: Window,
    swatch: Option<(i32, i32)>,
    key: u8,
    wait: Duration,
}

impl Pick {
    pub fn open(ini: &Ini, key: u8, slow: bool) -> Result<Self, String> {
        let exe = ini.get(SECTION, "exe").ok_or(tr!("还没有绑定窗口：把鼠标停在绘画软件的标题栏上，按 H 键"))?;
        let window = Window::main_of(exe).ok_or_else(|| tr!("{0} 未运行", exe))?;
        Ok(Self { window, swatch: swatch(ini), key, wait: Duration::from_millis(if slow { 160 } else { 60 }) })
    }

    pub fn alive(&self) -> bool {
        self.window.rect().is_some()
    }

    pub fn get(&self) -> Option<Rgb> {
        read_swatch(self.window, self.swatch?)
    }

    /// 回傳 `Some(false)` 代表色塊沒有變成指定顏色；沒綁定色塊時無從得知。
    pub fn set(&self, rgb: Rgb) -> Option<bool> {
        if Window::foreground() != Some(self.window) {
            self.window.focus();
            sleep(Duration::from_millis(40));
            // 系統可能不讓我們切換焦點；這時不送快捷鍵，免得按到別的程式
            if Window::foreground().map(Window::pid) != Some(self.window.pid()) {
                return Some(false);
            }
        }
        let chip = Chip::show(win::cursor(), rgb);
        let sent = win::send_chord(self.key);
        sleep(self.wait);
        drop(chip);
        if !sent {
            return Some(false);
        }
        sleep(Duration::from_millis(60));
        self.get().map(|now| nearly_same(now, rgb))
    }
}

pub fn swatch(ini: &Ini) -> Option<(i32, i32)> {
    Some((ini.parse(SECTION, "x")?, ini.parse(SECTION, "y")?))
}

/// 色塊被其他視窗蓋住時不讀，免得把別人的顏色當成前景色。
pub fn read_swatch(w: Window, (x, y): (i32, i32)) -> Option<Rgb> {
    let r = w.rect()?;
    let p = (r.left + x, r.top + y);
    (Window::at(p)?.pid() == w.pid()).then(|| win::pixel(p)).flatten()
}

pub fn bind_window(pos: (i32, i32), ini: &mut Ini) -> Result<String, String> {
    let w = Window::at(pos).filter(|w| w.pid() != std::process::id())
        .ok_or(tr!("请先把鼠标移到绘画软件的标题栏上，再按 H 键"))?;
    let exe = w.exe();
    if exe.is_empty() {
        return Err(tr!("无法识别这个窗口。如果它以管理员身份运行，取色器也需要以管理员身份运行").into());
    }
    ini.set(SECTION, "exe", &exe);
    Ok(tr!("已绑定窗口 {0}", exe))
}

pub fn bind_swatch(pos: (i32, i32), exe: Option<&str>, ini: &mut Ini) -> Result<String, String> {
    let exe = exe.or(ini.get(SECTION, "exe")).ok_or(tr!("请先把鼠标停在绘画软件的标题栏上，按 H 键绑定窗口"))?;
    let main = Window::main_of(exe).ok_or_else(|| tr!("{0} 未运行", exe))?;
    if Window::at(pos).map(Window::pid) != Some(main.pid()) {
        return Err(tr!("鼠标下面不是 {0} 的窗口，请停在它的前景色色块上再按 M 键", exe));
    }
    let r = main.rect().ok_or(tr!("读不到窗口位置"))?;
    ini.set(SECTION, "x", pos.0 - r.left);
    ini.set(SECTION, "y", pos.1 - r.top);
    Ok(tr!("已绑定前景色位置").into())
}
