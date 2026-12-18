# Phase 4.3B 影音驗收

2026-12-16，Windows Release，Servo de9da00，GStreamer 1.28.9。指標為單次程序工作集，包含 GPU 驅動及引擎配置，不能解讀為解碼器獨占用量。

## 公開首頁

GitHub 首頁展示區只有兩個影片位置。修正前曾觀察到 16 個新影片、14 個移除，且 GstPlay 有時卡在 D3D12 AV1 解碼器的 PAUSED → READY。單獨停用 IntersectionObserver 會使網站腳本報錯，因此保留觀察器。Servo 的實驗版動畫物件缺少進度條需要的 pause 和 cancel。

採用 npm 套件 web-animations-js 2.3.2 的 web-animations.min.js，原檔與 Apache-2.0 授權在 vendor/web-animations-js。HTTP(S) 文件有原生 animate 時不覆寫，缺少時在首次讀取該方法才初始化。沒有修改影片 src、強制播放或加入 GitHub 專用的播放器。基本版不保證支援 finished 等完整動畫 API。

兩次按需載入測試在 1673 × 983 網頁區各觀察約 15 秒。兩次都建立 2 個影片元素，移除 0 個，GstPlay 各建立 2 個並完成 2 次 finalize。第一輪工作集 1283.87 MiB，主標題可見，首段進度 13.01 秒。最後一輪兩段進度分別為 13.01 與 3.50 秒，工作集 1975.51 MiB，關閉正常。最後一輪標題在視窗上方（y = -4142），因此網站腳本的標題可見性檢查未通過，另記錄到 acquireProgram 呼叫堆疊的 Value is not an object 錯誤。實站進度無法證明每一幀均正常顯示。未驗證 YouTube 串流。

## 1080p 本機測試

| 測試 | 播放 RSS | 休眠 RSS | 第四輪關頁 RSS | 播放器完成釋放 |
|---|---:|---:|---:|---:|
| MP4 H.264/AAC | 532.09 MiB | 464.48 MiB | 460.92 MiB | 5/5 |
| WebM VP8/Vorbis | 518.27 MiB | 305.82 MiB | 308.47 MiB | 5/5 |

兩種格式均通過播放時間推進、前後兩張 framebuffer 各 12 個藍色背景取樣、背景暫停、手動續播、休眠、四輪播放中關頁。WebM 於加入動畫備援前測量，MP4 再以最終版測試進度條 pause、設定 currentTime、play、cancel。取樣能排除整片黑屏，不能驗證每個像素或流暢度。

## 重現方式

從專案根目錄執行，測試用的每一輪程序會分開啟動。GitHub 測試期間保持首頁置頂。網站測試每 250 毫秒檢查一次工作集和時間，超過 3 GiB 或 35 秒會停止該測試程序。正式版不受此測試門檻限制。

```powershell
. .\scripts\dev-env.ps1
python scripts/media-test.py --release --format mp4
python scripts/media-test.py --release --format webm
$env:WISP_TEST_WIDE='1'
$env:GST_DEBUG='gst-play:7,GST_ELEMENT_FACTORY:4'
$env:GST_DEBUG_FILE="$PWD\target\43b-github.log"
.\scripts\observer-site.ps1 -Site github -Profile release
Select-String -Path $env:GST_DEBUG_FILE -Pattern 'Starting main thread|Finalizing'
```
