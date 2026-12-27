# Halo

![Halo 取色器](docs/halo.png)

OKLCH 取色器，與 CSP、優動漫、SAI、Photoshop 的前景色雙向同步。仿照 @秫稻_ 的 Kroma 1.0.2.2 用 Rust 重新編寫，介面為簡體中文。2.0.0 版名為 Kroma 2，2.1.0 起改名 Halo。

## 使用

從 Releases 下載 `halo.exe`，放進一個自己的資料夾就能用，不需要安裝。設定會存在程式旁邊。原版的「实验功能」（顯示／隱藏快捷鍵、黑白濾鏡、自動隱藏）也在裡面。

左上角的 Halo 徽標會打開選單，旁邊的燈是連接狀態（綠色已連接、橘色未連接）。工作列右下角的圖示：左鍵顯示／隱藏，右鍵是同一份選單。

沿用原版的設定和 CSP 配對：把原版資料夾的 `Config.ini`、`session.json`、`hotkey.ini` 複製過來。新版與原版不要同時連接 CSP，CSP 一次只接受一個連接。

各軟體的連接步驟寫在程式的設定頁，切換模式後會顯示對應說明。

## 嵌入 CSP

在「CSP 直连」或「CSP/优动漫 通用」模式，點標題列的嵌入按鈕（設定頁也有同一個選項）。

- 拖動標題列可以放到 CSP 視窗內任何位置，拉邊緣可以調整大小；靠近視窗邊緣或畫布邊緣會自動對齊。適合蓋在 CSP 自己的色環面板上
- 跟著 CSP 移動、縮放、最小化；CSP 的選單和對話框會蓋在它上面
- 點擊 Halo 不會搶走焦點，CSP 的快捷鍵照常可用；因此嵌入時 A/D/S/W/Q/E 等按鍵屬於 CSP，要用鍵盤調色請開「全局快捷键」
- CSP 關閉後 Halo 恢復成獨立視窗，下次 CSP 開啟時自動嵌入
- CSP 沒有開放外部面板，所以 Halo 是貼在它的視窗上，不是真正的 CSP 面板：不能放進面板分頁，底下的面板會被遮住，按 Tab 隱藏 CSP 面板時 Halo 仍會留著

## 新增功能

標題列的四格按鈕展開或收起下方面板。展開時視窗會加高，收起後恢復原來的大小和位置；拖動面板上方的短橫線可以調整高度。

- **色板**：可建立多個、命名、右鍵管理顏色；匯入與匯出 GPL（Krita、GIMP）、ACO（Photoshop）、HEX 列表；拖曳色塊排序，刪除、替換和整組存入都可以撤銷
- **配色**：互補、分裂互補、類似、三角、四角，亮度保持一致；點選即用，也能整組存入色板
- **明暗**：同一色相由暗到亮的九階，可整組存入色板

## 檔案

| 檔案 | 內容 |
| --- | --- |
| `Config.ini` | 設定，鍵名與原版相同 |
| `session.json` | CSP 配對資料，等同密碼，不要分享 |
| `hotkey.ini` | 顯示／隱藏與黑白濾鏡的快捷鍵、自動隱藏 |
| `palettes.json` | 色板 |

## 編譯

需要 Windows 和 Rust 的 `stable-x86_64-pc-windows-gnu` 工具鏈：

```sh
cargo test
cargo build --release    # 輸出在 target/release/halo.exe
```

- 專案路徑含有中文時，GNU 連結器會失敗，請把環境變數 `CARGO_TARGET_DIR` 設到純英文路徑。
- 不要執行 `cargo update`：`Cargo.lock` 固定了幾個套件的版本，較新的版本需要 GNU 工具鏈沒有附帶的 `as`。

`examples/probe.rs` 用來對真正的 CSP、SAI2、Photoshop 測試讀寫，以及查看嵌入時的對齊位置。

## 授權

MIT，見 [LICENSE.txt](LICENSE.txt)。與 CELSYS、SYSTEMAX、Adobe 及 Kroma 的作者沒有關聯。
