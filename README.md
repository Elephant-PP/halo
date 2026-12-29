# Halo

![Halo 取色器](docs/halo.png)

OKLCH 取色器，與 CSP、優動漫、SAI、Photoshop 的前景色雙向同步，附油彩與水彩調色盤，以及按 X + C 呼出的快捷欄。仿照 @秫稻_ 的 Kroma 1.0.2.2 用 Rust 重新編寫。2.0.0 版名為 Kroma 2，2.1.0 起改名 Halo。

介面有九種語言：简体中文、繁體中文、English、日本語、한국어、Español、Français、Deutsch、Português。語言和深淺色都會自動跟隨 Windows。

> **English**: Halo is an OKLCH color picker for Windows. It keeps its color in sync with the foreground color of CLIP STUDIO PAINT, SAI and Photoshop, can sit inside the CSP window like a panel, and comes with an oil and watercolor mixing palette plus a quick bar that opens at the mouse when you press X and C together. Download `halo.exe` from Releases, put it in a folder of its own and run it. The first time, choose *File → Connect to smartphone* in CSP; Halo finds the QR code and connects by itself. The interface follows your Windows language and light/dark theme.

## 使用

從 Releases 下載 `halo.exe`，放進一個自己的資料夾就能用，不需要安裝。設定會存在程式旁邊。原版的「实验功能」（顯示／隱藏快捷鍵、黑白濾鏡、自動隱藏）也在裡面。

左上角的 Halo 徽標會打開選單，旁邊的燈是連接狀態（綠色已連接、橘色未連接）。工作列右下角的圖示：左鍵顯示／隱藏，右鍵是同一份選單。

沿用原版的設定和 CSP 配對：把原版資料夾的 `Config.ini`、`session.json`、`hotkey.ini` 複製過來。新版與原版不要同時連接 CSP，CSP 一次只接受一個連接。

各軟體的連接步驟寫在程式的設定頁，切換模式後會顯示對應說明。

### 語言與外觀

第一次打開就會用 Windows 的顯示語言（不在上面九種之內時用英文），深色或淺色也跟著系統；系統改了，Halo 會馬上跟著換。想固定成某一種，可以在設定頁或 Halo 選單的「界面」裡選。

### 自動連接 CSP

第一次使用時，在 CSP 點「檔案 → 連接智慧手機」，Halo 看到二維碼就會自己配對，不需要手機，也不用按任何按鈕。之後不論先開 CSP 還是先開 Halo、中途關掉哪一個，都會自動接回。

- 配對資料除了存在程式旁邊，也存一份在 `%LOCALAPPDATA%\Halo\sessions.json`，換資料夾或更新版本後不用重新掃碼
- 自動認二維碼時只看 CSP 自己的視窗，在本機辨識，不存檔也不上傳
- 配對密碼只會送給本機的 CSP
- 連接被其他程式占用時（例如原版 Kroma 或另一份 Halo），狀態列會說明是誰，對方關閉後自動接手

## 嵌入 CSP

在「CSP 直连」或「CSP/优动漫 通用」模式，點標題列的嵌入按鈕（設定頁也有同一個選項）。

- 拖動標題列可以放到 CSP 視窗內任何位置，拉邊緣可以調整大小；靠近視窗邊緣或畫布邊緣會自動對齊。適合蓋在 CSP 自己的色環面板上
- 跟著 CSP 移動、縮放、最小化；CSP 的選單和對話框會蓋在它上面
- 點擊 Halo 不會搶走焦點，Ctrl+S 等 CSP 的快捷鍵照常可用；因此嵌入時 A/D/S/W/Q/E 等按鍵屬於 CSP，要用鍵盤調色請開「全局快捷键」
- CSP 關閉後 Halo 恢復成獨立視窗，下次 CSP 開啟時自動嵌入
- CSP 沒有開放外部面板，所以 Halo 是貼在它的視窗上，不是真正的 CSP 面板：不能放進面板分頁，底下的面板會被遮住，按 Tab 隱藏 CSP 面板時 Halo 仍會留著

## 鍵盤

Halo 平常把鍵盤留給繪畫軟體，不論有沒有嵌入，選完顏色都能直接按 Ctrl+S 儲存、按 B 換畫筆。

- 獨立視窗：在繪畫軟體裡作畫時點 Halo 的取色區，焦點仍留在繪畫軟體。想用 A/D/S/W/Q/E 調色，先點一下 Halo 的標題列；這時 Halo 用不到的按鍵會轉交給繪畫軟體
- 只有打字（例如替色板命名、輸入 HEX）和在設定頁按 H、M 綁定時，Halo 才會拿走鍵盤，用完就還回去

## 新增功能

標題列的四格按鈕展開或收起下方面板。展開時視窗會加高，收起後恢復原來的大小和位置；拖動面板上方的短橫線可以調整高度。

- **色板**：可建立多個、命名、右鍵管理顏色；匯入與匯出 GPL（Krita、GIMP）、ACO（Photoshop）、HEX 列表；拖曳色塊排序，刪除、替換和整組存入都可以撤銷
- **配色**：互補、分裂互補、類似、三角、四角，亮度保持一致；點選即用，也能整組存入色板
- **明暗**：同一色相由暗到亮的九階，可整組存入色板
- **油彩**、**水彩**：直接塗抹顏料來調色

### 油彩與水彩

把 RGB 取平均是混光，藍加黃會變灰；顏料混合是兩邊的吸收相加，藍加黃得到綠。這兩個分頁用 Kubelka–Munk 模型在 16 個波段上計算，內建 12 種常見顏料，第一格則是目前的顏色。

- **油彩**：畫在上過灰底的畫布上。筆毛一束一束刮出稜與溝，打上斜光看得出厚度；帶起的顏色會拖成一絲一絲，來回塗會越混越勻。筆上的顏料越畫越少，最後變成乾筆，只掛在織紋凸起的地方；抬筆再下筆就重新蘸滿。調色刀不加新顏料，刮過去會先拖出大理石般的色絲，多攪幾圈才會勻
- **水彩**：畫在冷壓紙上。水帶著顏料流動、滲開，未乾時有水光；乾掉後在邊緣積出水痕，群青、赭石這類顆粒粗的顏料會沉進紙紋。水量調低時筆毛會分開，順著筆觸留下飛白，半乾時點上清水會推出水花，乾了再畫是疊色
- 支援數位筆壓感：壓得輕，筆觸就細
- 右鍵或吸管吸取混好的顏色，吸到的是顏料本色，不含光影；每一筆都能撤銷
- 展開這兩個分頁時面板會自動加高，切回其他分頁就恢復

顏料表是依常見顏料的光譜特徵擬合的近似值，不是某個品牌的實測數據。

## 快捷欄

在繪畫軟體裡同時按下 X 和 C，快捷欄就會出現在滑鼠位置，可以直接換色、調整明暗、存色、打開面板或開關工具。再按一次、按 Esc、點別處或把滑鼠移開就會關閉；按圖釘可以固定。Halo 的視窗隱藏或最小化時也能用。

點快捷欄上的鉛筆，或從設定頁的「自定义快捷栏…」進入，可以：

- 換快捷鍵：兩個普通鍵一起按，或一般的組合鍵
- 從全部功能裡挑選要放的項目，拖曳排序，點擊移除
- 加入「自己的按键」：把繪畫軟體的快捷鍵做成按鈕，例如復原、畫筆

兩個普通鍵一起按不是 Windows 內建的快捷鍵，所以 Halo 會監聽鍵盤。只有繪畫軟體或 Halo 在最前面時才監聽，不記錄任何按鍵。單獨按 X 或 C 照常有效，只會晚最多 0.15 秒送達；連續打字和在輸入框裡不會觸發。換成帶 Ctrl、Alt 的組合鍵後，只有快捷欄開著時才監聽 Esc。

繪畫軟體以系統管理員身分執行時，Halo 也要以系統管理員身分執行，X + C 和「自己的按键」才有作用。

## 檔案

| 檔案 | 內容 |
| --- | --- |
| `Config.ini` | 設定，鍵名與原版相同；`language` 與 `theme` 是新增的，`auto` 代表跟隨系統 |
| `session.json` | CSP 配對資料，等同密碼，不要分享。`%LOCALAPPDATA%\Halo\sessions.json` 是共用的一份 |
| `hotkey.ini` | 顯示／隱藏、黑白濾鏡與快捷欄的快捷鍵，自動隱藏 |
| `quickbar.json` | 快捷欄的內容 |
| `palettes.json` | 色板 |

## 編譯

需要 Windows 和 Rust 的 `stable-x86_64-pc-windows-gnu` 工具鏈：

```sh
cargo test
cargo build --release    # 輸出在 target/release/halo.exe
```

- 專案路徑含有中文時，GNU 連結器會失敗，請把環境變數 `CARGO_TARGET_DIR` 設到純英文路徑。
- 不要執行 `cargo update`：`Cargo.lock` 固定了幾個套件的版本，較新的版本需要 GNU 工具鏈沒有附帶的 `as`。

翻譯都在 `src/lang/texts.txt`，用文字編輯器就能改；測試會檢查有沒有漏翻、缺字，以及最窄的視窗放不放得下。

`examples/probe.rs` 用來對真正的 CSP、SAI2、Photoshop 測試讀寫，以及查看嵌入時的對齊位置。

## 授權

MIT，見 [LICENSE.txt](LICENSE.txt)。與 CELSYS、SYSTEMAX、Adobe 及 Kroma 的作者沒有關聯。
