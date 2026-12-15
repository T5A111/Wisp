# Phase 4.2D　大型網站顯示與載入時間

## 驗收

Windows、Servo de9da00、debug 測試程式、1200 × 800 視窗。各站獨立啟動，約 15 秒後取樣，共用 GL framebuffer 截圖。時間以頁面導覽為起點，單位為毫秒。FCP 指第一次繪出內容，可能只有搜尋列或頁首。

| 網站與截圖 | 主文件收完 | FCP | load | 第一張搜尋縮圖載入 | 驗收 | 關閉前 RSS |
|---|---:|---:|---:|---:|---|---:|
| [GitHub 對照](design/phase-4.2d/github-baseline.png) | 494 | 2112 | 3152 | — | 標題透明 | 816 MiB |
| [GitHub 修正後](design/phase-4.2d/github.png) | 458 | 1996 | 3077 | — | 主標題可見 | 877 MiB |
| [YouTube 對照](design/phase-4.2d/youtube-baseline.png) | 598 | 2044 | 3268 | 未觀察到 | 可見縮圖 0 張 | 570 MiB |
| [YouTube 修正後](design/phase-4.2d/youtube.png) | 615 | 3977 | 4059 | 6121 | 可見縮圖 3 張 | 608 MiB |

各截圖旁有同名 JSON。最後兩輪修正版 YouTube 的縮圖載入分別為 5713 及 6121 ms，均在畫面內找到 3 張寬度至少 120 像素且已解碼的圖片。縮圖時間來自搜尋區圖片的 load 事件，實際呈現可能更晚。對照組雖然 FCP 較早，15 秒時仍看不到縮圖。網路、站點回應和工作負載有變化，這幾次取樣無法得出整體加速比例。

## 修正範圍

ServoHost 共享一個 UserContentManager，涵蓋初始頁、新分頁、還原、分割畫面及子視窗。固定的 visibility.js 會在文件開始時檢查來源，只在缺少 IntersectionObserver 的兩個指定 HTTPS 站點頂層頁面啟用。未開放自訂腳本或修改路由。沒有新增 WebView、GL 上下文或網路攔截。

- GitHub 未登入首頁的主標題外層維持透明。完整啟用可見性觀察的實驗曾達 2463 MiB。改為只在 DOMContentLoaded 時檢查首頁行銷區標題容器，恢復透明度。網站仍回報 IntersectionObserver 缺失，其他動畫和互動未全面驗證。
- YouTube 可產生 14 筆結果，但[外層容器仍被隱藏](design/phase-4.2d/youtube-hidden.png)。在載入與站內導覽事件檢查目前搜尋頁，僅處理含影片連結的結果區。提供網站所需的部分可見性觀察行為，合併同一幀的讀取，讀完才呼叫回呼。分頁隱藏時停止安排更新，最後一個觀察目標取消後移除觀察用監聽器。搜尋導覽監聽器隨文件釋放。
- 此實作依賴站點結構，未完整模擬祖先裁切、所有 CSS 位移及原生佇列語意。未驗證登入頁面、首頁推薦、影音播放或全站相容。早期測試曾在關閉時觸發 Servo 腳本執行緒斷言，該程序已終止。最後兩輪修正版均正常釋放及退出，斷言原因尚未確認。

## 效能與複驗

主文件收完到 FCP 在最後一次修正版 GitHub 相隔 1.54 秒，YouTube 相隔 3.36 秒。YouTube 的 load 到首張縮圖載入又相隔 2.06 秒。這些區間可能同時包含子資源請求、腳本、排版、繪製與解碼。下一輪建議先比較同機 release 與 debug，再分別量測縮圖請求開始、回應與解碼，避免只用 FCP 判斷改善。

開發版測試工作集為一頁 264.57 MiB、兩頁 274.38 MiB、十頁 385.38 MiB、九頁休眠後 284.89 MiB。格式、check、build、Clippy 與 8 項回歸測試通過。Servo 上游 tidy 測試資料 foo = true 仍會輸出既有診斷，命令退出碼均為 0。

以下網站腳本會自行準備環境。請逐一執行，保留可見視窗。省略 -Baseline 時會驗證標題或縮圖，逾時只終止當次測試程序。診斷腳本 site_probe.js 只編入測試程式。

```powershell
.\scripts\observer-site.ps1 -Site github -Baseline
.\scripts\observer-site.ps1 -Site github
.\scripts\observer-site.ps1 -Site youtube -Baseline
.\scripts\observer-site.ps1 -Site youtube
.\scripts\measure.ps1 -Layout
```

在新的 PowerShell 執行本機測試及啟動瀏覽器。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo build --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored --nocapture
.\target\debug\wisp.exe
```
