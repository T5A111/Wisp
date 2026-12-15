# Wisp 3.5B 至 3.5D

以下截圖來自 Windows 視窗測試，網頁使用本機測試內容。

## 3.5B 分頁整理

橫向和垂直排列共用分頁資料。把分頁拖到另一頁的位置，可沿用目標的釘選或資料夾狀態。用[分頁右鍵選單](tab-menu.png)管理資料夾、釘選及複製分頁。Ctrl+Shift+T 復原最近關閉的分頁，最多保留 20 筆。復原時重新載入網址，不保留 JS 或未送出的表單內容。

## 3.5C 搜尋和偏好

- Ctrl+K 開啟[快速搜尋](smart-search.png)，使用上下鍵和 Enter 選擇分頁、書籤或歷史紀錄。Ctrl+L 編輯網址。
- Ctrl+F [在頁面中尋找](page-find.png)。目前按文字節點搜尋，不含跨節點與內嵌框架的比對。
- Ctrl 搭配加號、減號或滾輪縮放，Ctrl+0 重設。F11 切換全螢幕。
- Ctrl+, 開啟[設定中心](settings-center.png)，可調整外觀、搜尋引擎、休眠時間及清除歷史。

## 3.5D 工作區、雙欄和預覽

- Ctrl+Shift+S 開啟[工作區](spaces.png)，Ctrl+Alt+1、2、3 分別切換個人、工作、娛樂。分頁右鍵可移動到其他工作區。工作區只整理本次執行中的分頁，共用書籤、歷史及網站登入資料。
- 在網頁上[右鍵點選連結](link-menu.png)，選擇在右側開啟，再拖曳[雙欄](split.png)中間的分隔線。分頁右鍵也可在右側開啟網址副本。
- Shift 點選 HTTP(S) 連結開啟 [Peek](peek.png)，點外側或按 Esc 關閉。附加頁面可轉為新分頁，轉換時會重新載入網址。
- 主頁與附加頁共用 surfman 的 GL 上下文。附加頁只在需要時建立 Servo WebView 和離屏繪圖緩衝區。依游標位置與焦點分派事件。關閉附加頁時釋放 Wisp 持有的相關資源，驅動程式和配置器仍可能保留快取。

## 驗收

在專案根目錄執行下列 PowerShell 指令。測試會開啟視窗。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked -- --include-ignored --nocapture
```

本次 7 項測試通過。測試程序的 Windows 工作集依序為單頁 268.11 MiB、兩頁 278.13 MiB、十頁 387.56 MiB、九頁休眠後 287.09 MiB。這組測試使用合成負載和縮短的休眠時間，驗收重點是休眠後接近單頁用量。實際網站、顯示驅動和快取都會影響結果。

啟動並查看本次程序的工作集，重複執行最後一行可重新取樣。

```powershell
. .\scripts\dev-env.ps1
$wisp = Start-Process .\target\debug\wisp.exe -PassThru
Get-Process -Id $wisp.Id | Select-Object Id, @{Name='RSS_MiB';Expression={[math]::Round($_.WorkingSet64 / 1MB, 2)}}
```
