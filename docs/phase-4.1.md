# Phase 4.1 影音相容性與播放器釋放

2026-12-15，Windows MSVC 除錯版，Servo de9da00，GStreamer 1.28.9。格式檢查、cargo check、Clippy、cargo build 與 7 項一般回歸測試通過。另有 4 組本機影音測試通過。YouTube 播放仍未通過。

## 修正範圍

Servo 在仍持有播放器時先執行 run_dispose，讓播放器執行緒有機會結束。最後一個參照釋放會再次進入 dispose。原版 1.28.9 會對已清除的 api_bus 呼叫 gst_bus_set_flushing。專案版在匯流排存在時才執行這一步，保留其餘生命週期。參閱 [來源、授權與上游修正](../vendor/gstplay/WISP.md)。

使用開發環境腳本時，只有偵測到 1.28.9 才以 clang-cl 建置專案內的 GstPlay DLL。兩版的 153 個 gst_ 匯出名稱一致。DLL 位在 target/gstplay-1.28.9，透過目前終端機的 PATH 優先載入。直接從其他環境啟動可能仍會載入原版。未替換系統檔案，未新增 WebView 或改變 Servo 路由。

## 操作與重現

從專案根目錄執行。首次建置需要該版本的 GStreamer 開發套件、LLVM clang-cl 和 Visual Studio C++ 工具。

```powershell
. .\scripts\dev-env.ps1
where.exe gstplay-1.0-0.dll
cargo build --locked
.\target\debug\wisp.exe
```

以下測試產生含低音量測試音的 15 秒影片，並在本機迴路伺服器提供 HTTP Range。每次都會測試 WebGL 像素讀回、1920×1080 播放、切頁、頁面嘗試背景重播、手動續播、休眠，以及四輪播放中關閉分頁。

```powershell
. .\scripts\dev-env.ps1
cargo test --locked -- --include-ignored --nocapture
foreach ($format in 'webm','mp4') {
    foreach ($destination in 'blank','home') {
        python scripts/media-test.py --format $format --destination $destination
        if ($LASTEXITCODE) { throw "Failed $format / $destination" }
    }
}
```

測試開啟 G_DEBUG=fatal-criticals，並比對 target/media-test 內的 GstPlay 建立與最終釋放紀錄。每組有 5 個播放器，總計 20 個均完成釋放。每個播放器允許多次 dispose，必須恰有一次 finalize。

## 本機實測

每個 CPU 樣本為 3 秒內整個測試程序消耗的 CPU 毫秒。RSS 為該程序在 Windows 的工作集，單位 MiB，包含 WebGL、UI 和驅動快取。

| 格式及切換目的地 | 播放 CPU → 背景 CPU | 播放 RSS | 背景 RSS | 休眠 RSS | 第四次關閉後 RSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| WebM VP8/Vorbis，空白頁 | 1328 → 0 | 550.49 | 467.71 | 344.66 | 344.96 |
| MP4 H.264/AAC，空白頁 | 1172 → 47 | 514.56 | 499.58 | 447.94 | 454.67 |
| WebM VP8/Vorbis，首頁 | 2219 → 31 | 575.93 | 502.28 | 511.11 | 383.58 |
| MP4 H.264/AAC，首頁 | 1641 → 16 | 517.79 | 510.70 | 465.82 | 462.50 |

空白頁用於隔離首頁繪製成本。首頁測試期間另有回歸或網站測試程序執行。早期一次 MP4 切首頁的程序 CPU 從 1719 增至 2250 ms，未達降幅門檻，當時 GStreamer 已回報暫停。重測通過但原因未定。0 ms 表示取樣精度內未記錄到處理時間。RSS 不一定在休眠當下立即下降。釋放紀錄只驗證 GstPlay 物件，不能排除其他資源洩漏。

## YouTube

使用 [Phase 4 網站驗收指令](phase-4.md) 重測。頁面載入完成，4 個播放器全數釋放，沒有再出現原本的匯流排警訊。播放器回報瀏覽器無法播放。currentSrc 為空，影片為 0×0、0 秒，typeof MediaSource 回傳 undefined。固定版 Servo 尚缺 MSE 介面，未確認這是唯一原因。直接播放本機 WebM 與 MP4 不足以證明網站的自適應串流或音畫同步。尚未進入 Phase 5。
