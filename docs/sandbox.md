# 網頁隔離

「設定 → 網頁隔離」預設開啟，變更後重新啟動生效。開啟時，網頁在另外的程序執行，同一個分頁裡同網站的頁面共用一個程序。網站的 Service Worker 也在自己的隔離程序執行。Windows 不讓這些程序存取使用者的檔案、網路或其他程式，檔案、網路與畫面都由 Wisp 的主程序代為處理。

## 限制

每個網頁程序：

- 是沒有任何 capability 的 AppContainer（`Wisp.Page`），只能讀取 Wisp 的執行檔、程式庫、影音外掛與外掛清單。
- 在一個 job 裡：不能啟動其他程序，不能讀寫剪貼簿或存取其他程式的視窗，主程序結束時一起結束。
- 不能載入網路位置或低完整性的程式庫。
- 不能開啟主程序。需要交換 handle 時由主程序拿取，並先確認網頁程序是該管道的接收端，見 [ipc-channel 的說明](../vendor/ipc-channel/WISP.md)。

網頁程序無法啟動時會再試三次，之後只有該網頁失敗，不會不受限制地執行。

## 已知限制

- PDF 仍在主程序內解析，受保護影片使用的 WebView2 有自己的隔離。
- 被入侵的網頁程序仍可使用一般網頁能用的功能，例如送出網路要求，也能替自己觸發的憑證警告按下略過。要求一律使用安全連線（HSTS）的網站除外。
- 所有網頁共用同一個 AppContainer 身分。網頁程序不應寫入其中的資料夾，但 Windows 不會阻止。
- 用剛安裝好的程式同時播放多支影片時，測試曾有 2 次在結束時卡住，原因不明，之後 80 次沒有再發生。
- GPU 驅動程式由主程序與網頁程序使用，它的漏洞不在這項保護範圍內。

## 檢查

    cargo run --release --offline --manifest-path sandbox-test/Cargo.toml --target-dir target/sandbox-test
    python scripts/desktop_tests.py --sandbox
    python scripts/phase16.py --sandbox
    python scripts/sandbox-cost.py

第一項從受限的程序嘗試讀寫檔案、連線、開啟主程序、啟動程式與冒領 handle，並檢查訊息傳遞。其餘需要先建置測試程式與 `wisp.exe`。

## 成本

2026-12-24，Windows 11，主程序與網頁程序合計，同樣的公開網頁：

| 分頁 | 項目 | 一般 | 隔離 |
|---:|---|---:|---:|
| 1 | 私有工作集 | 136 MB | 142 MB |
| 5 | 私有工作集 | 443 MB | 480 MB |
| 5 | CPU 時間 | 8.5 秒 | 9.6 秒 |
