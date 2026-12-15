# Phase 4.2A 動畫排程

Servo de9da00 自帶 TimerRefreshDriver，透過 Waker 喚醒 Wisp。主頁與附加頁的動畫開始或停止時，Delegate 會要求視窗重繪。一般繪製仍由 Servo 驅動。若可見動畫超過 50 毫秒沒有呈現新畫面，Wisp 會推進 Servo 事件迴圈並要求重繪。50 毫秒是補幀時限，不限制正常更新率。

排程取 egui 與動畫兩個期限中較早的時間。背景分頁不參與補幀。當視窗最小化、尺寸為零、收到遮蔽通知或動畫結束時，取消動畫期限。只有一個時間戳，沒有持有額外 WebView、建立背景執行緒或改變 GL 上下文。

## Windows 驗收

2026-12-15，修改前後 [本機測試頁](../tests/phase42a.html) 均完成 24 次 requestAnimationFrame、一次透明度動畫和一次滑入轉場。修改後加入畫面像素、逾時補幀、egui 期限、模擬遮蔽、切頁及分割畫面檢查，均通過。動畫測試收尾時 RSS 250.32 MiB。一般回歸測試 7 項通過，單頁 267.63 MiB，十頁 387.95 MiB，九頁休眠後 287.36 MiB。

GitHub 公開首頁載入 12 秒後，兩次截圖 SHA-256 一致。兩次均有 22 個 img 元素回報正的 naturalWidth。主標題有排版尺寸，祖先容器 Intro__content__klpGdB 的 opacity 為 0，animation-name 為 none。當時頁面仍回報 animating。IntersectionObserver 為 undefined，尚未驗證其與透明容器的因果關係。網站檢查只收集診斷，不能作為首頁正確顯示的通過證明。

## 重現

在專案根目錄執行。最後一段會連線至 GitHub，輸出截圖至 target/github42.png。本機動畫測試輸出至 target/animation.png。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked -- --include-ignored --nocapture
try {
    $env:WISP_TEST_ANIMATION = '1'
    cargo test --locked render_scroll_resize -- --ignored --nocapture
} finally {
    Remove-Item Env:WISP_TEST_ANIMATION
}
try {
    $env:WISP_TEST_GITHUB = '1'
    cargo test --locked render_scroll_resize -- --ignored --nocapture
} finally {
    Remove-Item Env:WISP_TEST_GITHUB
}
.\scripts\measure.ps1 -Layout
```
