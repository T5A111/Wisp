# Wisp 9A 效能基準

本機 8E-4 版本在 Windows、RTX 4060、28 個邏輯處理器上各跑一輪。網頁區 953 × 751，DPR 1。資料見 [JSON](phase-9a.json)。後續比較建議同機各跑至少三輪，固定視窗和桌面可見性，關閉其他 Wisp 程序，不在測試期間操作視窗。

| 離線場景 | 私有工作集 MiB | CPU % | GPU % | 每秒視窗繪製 | rAF 間隔 P95 ms |
|---|---:|---:|---:|---:|---:|
| 空白文件 | 111.97 | 0.020 | 0 | 0 | — |
| 靜態卡片 | 116.00 | 0.007 | 0 | 0 | — |
| 圖片 | 254.93 | 0 | 0 | 0 | — |
| 動畫 | 157.37 | 1.477 | 1.881 | 60.37 | 19.85 |
| 圖片與動畫 | 289.83 | 2.342 | 2.240 | 59.96 | 22.02 |
| 圖片捲動 | 261.32 | 1.696 | 1.820 | 57.48 | 21.99 |

## 重跑

在專案根目錄使用 PowerShell。預設讀取本機 target/phase9/8E-4。外部工作區需自行保留相同版本的執行目錄。使用 -Candidate 量測 target/release。測試僅開啟內建資料頁，請先關閉 Wisp，避免既有 Servo 設定檔鎖定。腳本暫時隔離 LOCALAPPDATA，Windows 的已知資料夾仍可能讓正式版使用原有 Servo 設定檔。

```powershell
. .\scripts\dev-env.ps1
$build = cargo test --offline --locked --release --bin wisp --no-run --message-format=json
if ($LASTEXITCODE) { throw 'Test build failed' }
$diag = $build | ConvertFrom-Json | Where-Object { $_.target.name -eq 'wisp' -and $_.executable } | Select-Object -Last 1 -ExpandProperty executable
.\scripts\phase9.ps1 -Rounds 3 -DiagnosticExe $diag
.\scripts\phase9.ps1 -Candidate -Rounds 3 -DiagnosticExe $diag
```

下列命令的 RUN_DIR 代入測試輸出的資料夾。--baseline 也接受另一輪資料夾。比較不同版本的診斷數字時須各用對應版本的測試程式。只測正式版可省略 -DiagnosticExe。

```powershell
python scripts/phase9_report.py RUN_DIR --baseline docs/phase-9a.json
```

## 口徑

- 正式版逐場景重啟。測試頁含 96 張卡片，圖片組使用 96 張 512 × 320 生成 PNG，動畫組每個 rAF 更新 96 個位移，捲動組按時間往返。ready_ms 包含啟動、產圖、load、兩次 rAF 和視窗標題輪詢，不能等同網站 FCP。
- 就緒後暖機 3 秒，Windows 計數器預設每秒取樣，共 8 個有效間隔。只計 Wisp 主程序，無 DRM 或影音子程序情境。CPU 為全機容量占比，GPU 為該程序每次最忙引擎的使用率，記憶體取最大單一介面卡。零值受取樣精度影響，缺值為 null。未量測瓦數、溫度或風扇轉速。
- summary.csv 為每輪中位數。Python 報告每輪 CPU 與 GPU 用樣本平均，記憶體用中位數，多輪再取中位數。PrivateWS 為主指標，Private 為私有提交，RSS 包含共享頁，三者不相加。
- 診斷版獨立執行相同場景，暖機 3 秒後量 8 秒的 draw、主頁 paint、Servo pump 次數。rAF 間隔從動畫開始計至取樣結束，含暖機，無法直接代表顯示器呈現幀率。測試未涵蓋背景分頁、長時間播放或真實網站。
