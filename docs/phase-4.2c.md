# Phase 4.2C　SVG 與圖片相容性

## 已修正的問題

Servo de9da00 會把內嵌 SVG 子樹序列化為獨立的 XML 再交給圖片解碼器。當元素已宣告 SVG 命名空間時，xml5ever 0.40.0 可能先自動寫入一次，再從屬性清單寫入一次。重複屬性使 XML 無效。本機相同輸入的左上格由背景色變為 RGB(55,168,121)，XMLSerializer 輸出的預設命名空間宣告由兩筆減為一筆。

| 案例 | 修正前 | 修正後 |
|---|---|---|
| 相同 SVG 測試頁 | [左上格空白](design/phase-4.2c/xmlns-before.png) | [左上格綠色](design/phase-4.2c/xmlns-after.png) |
| YouTube 搜尋 big buck bunny | [頂部圖示缺失](design/phase-4.2c/youtube-before.png) | [標誌、選單、清除與搜尋可見](design/phase-4.2c/youtube-after.png) |
| GitHub 首頁 | [主內容空白](design/phase-4.2c/github-before.png) | [主內容仍空白](design/phase-4.2c/github-after.png) |

Cargo 透過本機 patch 使用 vendor/xml5ever。來源是原本鎖定的 crates.io 0.40.0 套件，保留 MIT 與 Apache 授權。唯一的程式變更在 src/serialize/mod.rs，只略過當前起始標籤已輸出且前綴與 URI 完全一致的宣告。影響範圍包含使用同一序列化器的其他 XML。升級時須先驗證上游版本，再考慮移除 patch。

未新增網頁注入、背景輪詢、額外視窗或 GL context。測試版 delegate 只列印特定 CDN 的主機名與請求類型，離開回呼即釋放 WebResourceLoad，由 Servo 繼續處理。沒有攔截或保留回應。正式版仍沿用預設的 IntersectionObserver 設定。

## 驗收範圍與限制

- 獨立 Rust 測試涵蓋有無前綴、有無顯式宣告、額外命名空間保留，並以 resvg 驗證全部 24 × 24 像素。桌面測試另從共用 framebuffer 讀取各格左右兩點。
- 九格依列分別為顯式 xmlns、繼承 currentColor、use、動態 path、SVG 圖片、CSS 漸層遮罩、WebP、AVIF、picture 備援。除以下三格外，六格都通過綠色像素斷言。繼承色仍為黑色，遮罩右半部未被裁掉，單獨 AVIF 無法解碼。這三格僅記錄觀察值。另一次[百分比尺寸測試](design/phase-4.2c/images42.png)左上格只填滿部分區域。
- green.avif 取自鎖定 Servo 的 tests/wpt/tests/images/green.avif，授權見 [WPT BSD](../tests/green.avif.LICENSE.md)。WebP 由測試產生。picture 選到 WebP，未新增 AVIF 解碼器。
- 分別啟動網站約 15 秒後，YouTube 的 45 個 img 都沒有 currentSrc，縮圖與搜尋結果仍空白。取樣的前三個 SVG 在這次網站回應中不帶 xmlns，故只能確認圖示出現在修正後截圖，不能將網站差異全歸因於本次修正。未驗證影片播放。
- GitHub 的 22 個 img 均有有效尺寸，主標題仍有隱藏祖先。單獨試開 Web Animations API 也未解除隱藏，未保留該開關。
- 並行測試曾有一次 YouTube 在 Host dropped 後超過 35 秒，另有縮小的視窗截圖。最終循序執行兩站都正常結束，未定位先前逾時原因。網站測試確認能取樣與關閉，未斷言內容完整。

## Windows PowerShell 複驗

請保持測試視窗可見。網站截圖輸出名中的 before 表示未啟用 4.2B 實驗偏好。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo build --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored --nocapture
try {
    $env:WISP_TEST_IMAGES = '1'
    cargo test --locked --bin wisp render_scroll_resize -- --ignored --nocapture
} finally {
    Remove-Item Env:WISP_TEST_IMAGES
}
try {
    foreach ($site in 'youtube','github') {
        $env:WISP_TEST_SITE = $site
        cargo test --locked --bin wisp render_scroll_resize -- --ignored --nocapture
    }
} finally {
    Remove-Item Env:WISP_TEST_SITE
}
```

編譯、格式、Clippy、7 項原有測試與 1 項 XML 像素測試通過，另行執行九格桌面測試通過。Cargo 仍會列出 Servo python/tidy 測試資料內 foo = true 的既有診斷，各命令退出碼為 0。

Debug 工作集在單頁、兩頁、十頁、九頁休眠時依序為 354.79、363.74、475.94、372.07 MiB。九格測試為 373.50 MiB。循序網站測試在釋放 ServoHost 前為 YouTube 618.11 MiB、GitHub 828.07 MiB。前後執行負載不同，這些是單次觀測值。

在新的 PowerShell 可用 `.\scripts\measure.ps1 -Layout` 啟動本機頁面並量測五次工作集。
