//! 對真正的繪畫軟體做一次連接測試（不需要滑鼠操作）：
//!   probe csp <session.json>   讀取顏色，寫回同一個顏色
//!   probe sai2 <x> <y> [綁定用的第二輪]   對螢幕座標上的前景色色塊做綁定、寫入、讀回
//!   probe host <exe>           只讀，看嵌入時會貼在哪個視窗、對齊哪些邊
//!   probe ps                   讀取、改寫、再恢復前景色

use halo::{color::hex, config::Ini, link::{csp::{Client, Session}, memory, photoshop::Photoshop}, win};
use std::{path::Path, thread::sleep, time::{Duration, Instant}};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("csp") => {
            let s = Session::load(Path::new(&a[1])).expect("讀不到 session");
            let mut c = match Client::reconnect(&s) {
                Ok(c) => c,
                Err(e) => return println!("連接失敗：{e:?}"),
            };
            let Some(now) = c.color().unwrap() else { return println!("已連接，但目前是透明色") };
            println!("已連接，目前顏色 {}", hex(now));
            let t = Instant::now();
            for _ in 0..20 {
                c.set_color(now).unwrap();
            }
            println!("寫回同色：平均 {:.1} ms，讀回 {:?}", t.elapsed().as_secs_f64() * 50.0, c.color().unwrap().map(hex));
        }
        Some("sai2") => {
            let pos = (a[1].parse().unwrap(), a[2].parse().unwrap());
            let mut ini = Ini::load(std::env::temp_dir().join("halo-probe.ini")).unwrap();
            println!("色塊像素 {:?}", win::pixel(pos).map(hex));
            println!("綁定：{:?}", memory::bind(&memory::SAI2, &mut Default::default(), pos, &mut ini));
            println!("位移 {:?} 版本 {:?}", ini.get("sai2", "offset"), ini.get("sai2", "stamp"));
            let w = match memory::Writer::open(&memory::SAI2, &ini) {
                Ok(w) => w,
                Err(e) => return println!("開啟失敗：{e}"),
            };
            for c in [[30, 90, 200], [240, 180, 40], [0, 0, 0]] {
                let ok = w.set(c);
                sleep(Duration::from_millis(250));
                println!("寫入 {} {ok}，記憶體 {:?}，色塊 {:?}", hex(c), w.get().map(hex), win::pixel(pos).map(hex));
            }
        }
        Some("ps") => {
            let p = match Photoshop::attach() {
                Ok(p) => p,
                Err(e) => return println!("連接失敗：{e}"),
            };
            let old = p.get();
            println!("目前顏色 {:?}", old.map(|c| c.map(hex)));
            let Ok(Some(old)) = old else { return };
            for c in [[30, 90, 200], [1, 2, 3], [255, 254, 128]] {
                let t = Instant::now();
                println!("寫入 {} {:?}（{} ms）讀回 {:?}", hex(c), p.set(c), t.elapsed().as_millis(), p.get().map(|c| c.map(hex)));
            }
            let t = Instant::now();
            let ok = (0..20u8).filter(|i| p.set([i * 10, 80, 160]).is_ok()).count();
            println!("連續 {ok}/20 次：平均 {:.1} ms，讀回 {:?}", t.elapsed().as_secs_f64() * 50.0, p.get().map(|c| c.map(hex)));
            println!("恢復 {:?} {:?}", p.set(old), p.get().map(|c| c.map(hex)));
        }
        Some("host") => {
            let Some(w) = win::Window::largest(|w| w.is_main_frame() && w.exe() == a[1]) else { return println!("找不到 {}", a[1]) };
            let show = |r: Option<windows_sys::Win32::Foundation::RECT>| r.map(|r| (r.left, r.top, r.right, r.bottom));
            println!("主視窗 {:?}，內容區 {:?}，畫布 {:?}", w.title(), show(w.client()), show(w.largest_child()));
        }
        _ => println!("用法：probe csp <session.json> | sai2 <x> <y> | ps | host <exe>"),
    }
}
