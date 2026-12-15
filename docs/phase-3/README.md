# Wisp · Phase 3

## 操作

| 功能 | 操作 |
|---|---|
| 新增 | 點頁籤列的＋或按 `Ctrl+T`，接著輸入網址 |
| 關閉 | 按 `Ctrl+W`、中鍵點分頁或點懸停時的 ×。關閉最後一頁會結束視窗 |
| 切換 | 點分頁或按 `Ctrl+Tab`、`Ctrl+Shift+Tab`。頁籤放不下時可在列上捲動 |
| 釘選 | 右鍵點頁籤切換。釘選分頁排在前面，仍會休眠，釘選順序限本次視窗 |
| 書籤 | 星號或 `Ctrl+D`，用 `Ctrl+K` 搜尋 |
| 歷史紀錄 | 波紋選單或 `Ctrl+H`，點選網址在當前分頁開啟 |
| 切換排列 | `Ctrl+Shift+L` |

SQLite 檔案位於 `%LOCALAPPDATA%\Wisp\browser.sqlite3`。書籤和歷史紀錄以網址為鍵。歷史面板列出最近 500 個不同網址，重訪時更新順序。僅寫入 HTTP(S) 網頁，含密碼的 URL 不寫入。資料庫未加密，網址查詢參數亦會保存。

## 休眠

背景計時預設 300 秒，可在啟動前設定 `WISP_SLEEP_SECONDS`（1 至 86400 秒）。Tokio 計時器只傳送分頁 ID 與版本號。視窗執行緒確認分頁仍在背景後讀取捲動座標，寫入 SQLite 暫存表，再釋放 WebView。背景頁仍在載入或讀取位置失敗時會延後重試。關閉視窗後暫存表消失。

切回休眠頁時重新載入 URL，待文件載入完成後還原頂層視窗的 X、Y。表單、JavaScript 狀態、分頁的上一頁堆疊與巢狀捲動區不會保存。需重新登入、動態改變高度或無法從網址重建的頁面可能無法回到原狀。

## 驗證

在專案根目錄使用 PowerShell，執行桌面驗證需有可用的 Windows 桌面和 OpenGL。

```powershell
. .\scripts\dev-env.ps1
cargo check --locked
cargo build --locked
cargo test --locked -- --include-ignored --nocapture
```

視窗測試使用獨立記憶體資料庫。第 1 頁是本機 CSS 測試頁，第 2 至 10 頁各保留 8 MiB 的 JavaScript 緩衝區，用來檢查銷毀 WebView 後的回收效果。測試將閒置時間縮短至 8 秒，量測同一測試程序的 Windows WorkingSet64，並在只剩一個 WebView 後再等 3 秒取樣。此結果適合比較同一輪負載下的差異，不代表一般網頁或正式版的記憶體用量。

[十個分頁](phase3-live.png) · [背景休眠](phase3-sleep.png) · [橫向排列](phase3-horizontal.png)
