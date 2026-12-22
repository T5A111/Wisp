# 9E 前景動畫與合成

沿用 9A 的離線場景。Windows、953 × 751、DPR 1，預熱 3 秒、取樣 8 秒。診斷版以 GL_TIMESTAMP 在同一個 surfman 上下文記錄最多 480 幀，取樣結束才讀回及釋放查詢。沒有 GL_ARB_timer_query 時跳過 GPU 計時。正式版不建立查詢物件。

## GPU 時間戳間隔

表內為中位數，單位 ms。整段從 Servo paint 前到 egui paint 後，排除 UI 佈局和 present。繪製區間含 Servo 的 renderer.update、背景清除、WebRender 和原生控制器同步，複製區間含父視窗 FBO 準備。間隔可能包含 GPU 等待 CPU 送出命令的時間，不能當作純 GPU 忙碌時間或功耗。各欄獨立取分位數。

| 場景與執行順序 | 幀數 | 網頁繪製 | 複製 | egui | 整段 | 複製 P95 |
|---|---:|---:|---:|---:|---:|---:|
| 混合原版 1 | 480 | 3.117 | 0.176 | 0.210 | 3.615 | 0.289 |
| 混合實驗 1 | 480 | 3.218 | 0.179 | 0.210 | 3.704 | 0.339 |
| 混合實驗 2 | 480 | 3.233 | 0.174 | 0.211 | 3.730 | 0.339 |
| 混合原版 2 | 480 | 2.954 | 0.187 | 0.211 | 3.446 | 0.290 |
| 純動畫原版 | 480 | 1.714 | 0.164 | 0.212 | 2.196 | 0.290 |
| 圖片捲動原版 | 445 | 2.483 | 0.177 | 0.211 | 2.973 | 0.309 |

原版第二輪有 33 次 UI 到期，481 次視窗繪製中只有 456 次網頁重畫。其他三輪混合場景都是 481 次繪製、481 次重畫。混合實驗只在主頁完整等尺寸複製時省略目標清除，改以當下讀取的 FBO 識別碼複製。八種 DPI 與縮放組合共 32 組圖形 RGBA 均相同。整段中位數沒有改善，複製 P95 上升，故保留實驗於測試版，正式版沿用 Servo 回呼。勿依賴交換後的 backbuffer 保留前幀內容。

## 捲動流暢度

關閉 GPU 計時後，首兩輪 rAF P95 為 23.34 和 23.26 ms，比 9A 歷史單輪 21.99 ms 高約 6%，觸發調查。再以保留的 9B 診斷版與本版依序交替測試，9B 為 23.54、23.80 ms，本版為 23.37、22.98 ms。這次兩版都比歷史數據慢，同時段未重現本版相對 9B 的退步。尚未釐清歷史差異，亦未量測實站、風扇或記憶體降幅。

## 重跑

依 [9A](phase-9a.md) 取得 $diag。在獨立 PowerShell 工作階段執行。改用 motion 或 scroll 可切換場景。移除 WISP_TEST_9E 可關閉時間戳和實驗路徑。

```powershell
$env:Path="$PWD\target\release;$env:Path"
$env:WISP_TEST_9A='mixed'
foreach ($mode in 'base','direct','direct','base') {
    $env:WISP_TEST_9E=$mode
    & $diag render_scroll_resize --ignored --nocapture
    if ($LASTEXITCODE) { throw 'Diagnostic failed' }
}
$env:WISP_TEST_9A=$null
$env:WISP_TEST_9E='direct'
$env:WISP_TEST_CORNERS='1'
$env:WISP_TEST_DPI8E='1'
& $diag render_scroll_resize --ignored --nocapture
```
