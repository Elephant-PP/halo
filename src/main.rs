#![windows_subsystem = "windows"]

use eframe::egui;
use halo::app::{Shell, MIN_SIZE, TITLE};

fn main() -> eframe::Result {
    if halo::tools::already_running() {
        return Ok(());
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size([300.0, 520.0])
        .with_min_inner_size(MIN_SIZE)
        .with_decorations(false)
        .with_resizable(true)
        .with_always_on_top()
        .with_icon(icon());
    let options = eframe::NativeOptions { viewport, persist_window: false, ..Default::default() };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(Shell::new(cc)))))
}

/// 工作列圖示：一圈 OKLCH 色相環。
fn icon() -> egui::IconData {
    let n = 64u32;
    let rgba = halo::icon::ring(n);
    egui::IconData { rgba, width: n, height: n }
}
