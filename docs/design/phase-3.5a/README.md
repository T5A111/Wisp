# Wisp · 3.5A

[石墨灰直式](home-vertical.png) · [珍珠白橫式](home-horizontal.png) · [捷徑編輯器](home-editor.png)

不指定啟動網址或按 `Ctrl+T` 會顯示霧林首頁。中央可輸入網址或關鍵字，按 Enter 前往。時鐘使用電腦的本地時間，縮小視窗時會優先保留日期與搜尋框。

## 常用網站

- 首頁和側欄共用最多七個捷徑。點「＋」新增，在網頁上從側欄新增會預填頁面資料。
- 拖曳至另一個捷徑可排序，右鍵編輯或移除。全部刪除後不會在下次啟動重新加入預設網站。
- SQLite 在 `%LOCALAPPDATA%\Wisp\browser.sqlite3` 保存排序、名稱、網址與網站縮圖。常用網站與書籤各自管理。
- 首次使用的三個捷徑圖示來自 [Google](https://www.google.com/images/branding/googleg/1x/googleg_standard_color_128dp.png)、[GitHub](https://github.githubassets.com/favicons/favicon.png)、[YouTube](https://www.youtube.com/s/desktop/12d6b690/img/favicon_96x96.png)。圖示隨程式提供，顯示首頁時不會連線查詢。
- 自訂網站在 Servo 提供圖示前顯示首字。分頁保存 32×32 RGBA 縮圖，休眠時保留縮圖並疊加小月亮。外觀設定可切換灰階。
- 側欄下方「個人空間」為目前的空間標示。旁邊提供快速搜尋、歷史紀錄及設定。工作空間切換留至 3.5D。

## 渲染與驗證

霧林桌布由 ImageGen 製作。各首頁共用一張按需載入的 GPU 貼圖。首頁由 egui 在原本的視窗畫面上繪製，使用目前分頁的空白 Servo WebView，沒有額外建立首頁專用的 WebView。頁面輸入交給 egui。沒有使用中的首頁時會釋放桌布貼圖。

```powershell
. .\scripts\dev-env.ps1
cargo test --locked -- --include-ignored --nocapture
```
