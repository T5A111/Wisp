# Phase 4.2B 可見性與圖片載入

正式版沿用 Servo de9da00 預設值。只有測試執行檔可以開啟原生 IntersectionObserver。未新增常駐計時器、網頁腳本注入、WebView 或 GL 上下文。

## 測試結果

本機頁面將卡片放在兩個視窗高度以外。首次回呼確認圖片沒有 src。捲動至可見比例至少 50% 時才設定 PNG，讀回共享 framebuffer 的像素為 RGB(55, 168, 121)。離開再進入時載入計數仍為 1，隨即 disconnect。這項測試涵蓋網頁腳本控制的載入。兩種設定下 HTMLImageElement.prototype 均未提供 loading 屬性。

公開網站各開新程序，約 15 秒後取樣。分子為 naturalWidth 大於零的 img 數量，無法據此判定圖片是否可見。網站回應可能因時間與工作階段而異。

| 頁面 | 預設值 | 開啟觀察器 | 畫面 |
|---|---|---|---|
| GitHub 首頁 | [22/22](design/phase-4.2b/github-before.png) | [22/22](design/phase-4.2b/github-after.png) | 主標題外層 Intro__content__klpGdB 的 opacity 仍為 0 |
| YouTube 搜尋 big buck bunny | [0/6](design/phase-4.2b/youtube-before.png) | [0/60](design/phase-4.2b/youtube-after.png) | 結果區仍空白，未驗證影片播放 |

GitHub 啟用實驗功能後有兩次測試超過 60 秒未結束。另一次加上記錄後，在釋放 ServoHost 前量到 2360.95 MiB，35 秒程序時限內未印出 Host dropped。尚未定位到特定子元件，也無法由單次 RSS 推斷記憶體洩漏。待釐清釋放卡住與主內容隱藏的原因後再評估啟用。

GitHub 預設組兩次釋放前分別為 810.22 與 798.25 MiB，都印出 Host dropped，約 16 秒結束。

## Windows PowerShell 複驗

網站測試腳本會自動載入開發環境，將結果與截圖存入 target。超過 35 秒只終止該次建立的測試程序並回報失敗。GitHub 實驗組可能消耗超過 2 GiB。

```powershell
.\scripts\observer-site.ps1 -Site github
.\scripts\observer-site.ps1 -Site youtube
.\scripts\observer-site.ps1 -Site youtube -Observer
.\scripts\observer-site.ps1 -Site github -Observer
```

在新的 PowerShell 工作階段執行本機驗證。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked -- --include-ignored --nocapture
try {
    $env:WISP_TEST_OBSERVER = '1'
    cargo test --locked render_scroll_resize -- --ignored --nocapture
} finally {
    Remove-Item Env:WISP_TEST_OBSERVER
}
.\scripts\measure.ps1 -Layout
```

本機 debug 回歸測試的 Windows 工作集為單頁 268.07 MiB、兩頁 277.60 MiB、十頁 387.20 MiB、九頁休眠後 286.78 MiB。獨立觀察器測試為 237.59 MiB。這些數字供本機比較，實際網站佔用會隨內容變動。
