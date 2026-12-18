# Phase 4.3C-1 圖示診斷

Windows Release 測試使用 1200 × 800 的 Wisp 視窗，扣除側欄和邊框後，網頁起點為 (240, 42)。Chrome 使用獨立設定檔和無頭模式。兩邊的網頁區域皆為 953 × 751，縮放比例為 1。

| YouTube 首頁 | 窄版側欄可見圖示 |
| --- | --- |
| [Wisp 原始畫面](design/phase-4.3c-1/youtube-home-compat-release.png) | 0 / 4 |
| [Wisp 測試頁覆寫 display](design/phase-4.3c-1/youtube-home-display.png) | 4 / 4 |
| [Chrome 對照](design/phase-4.3c-1/chrome-c1.png) | 4 / 4 |

四列各有一個內嵌 SVG 及一條 path，圖示宿主 yt-icon 的計算樣式均為 display: none，四列各高 46 px。首列宿主帶有 hidden 屬性，符合 [hidden] 隱藏規則。其 SVG 的 viewBox 為 0 0 24 24，填色為 rgb(15, 15, 15)，排版尺寸為零。頁首選單圖示為 24 × 24。

取得原始截圖後，測試只對這四個宿主設定 display: inline-flex !important。原有 SVG 隨即顯示。此處不需要下載外部圖檔或切換解碼器。仍須確認 hidden 在哪個時間點設置、是否有後續更新，以及兩個瀏覽器取得的元件版本是否相同。不要在正式瀏覽器覆寫全域 [hidden]。

GitHub 同尺寸對照中，兩邊左上角標誌均可見。Wisp 抽樣的 6 個 header 和 6 個 main SVG 都有非零尺寸及 path。尺寸不代表每個圖案都正確繪製。此次沒有涵蓋所有網站、登入狀態或圖片格式。

## 重現

在專案根目錄執行以下 PowerShell。測試開啟公開網頁，測量值可能隨網站改版而變動。

```powershell
$env:WISP_TEST_ICON_AB = '1'
try {
    .\scripts\observer-site.ps1 -Site youtube-home -Profile release
} finally {
    Remove-Item Env:WISP_TEST_ICON_AB -ErrorAction SilentlyContinue
}
.\scripts\observer-site.ps1 -Site github -Profile release
```

比對 target/youtube-home-compat-release.png 和 target/youtube-home-display.png。原始樣式記錄於 target/youtube-home-compat-release.json 的 icons。CSS 規則只供輔助判讀，跨來源樣式表可能無法讀取，選擇器命中也不保證該規則在層疊中生效。測試計時器與畫面取樣不會加入正式版。
