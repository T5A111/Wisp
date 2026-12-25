# Phase 11C 登入與輸入

2026-12-22，Windows、Wisp Release 測試程式、純 Servo。登入流程使用兩個本機來源模擬網站與帳號提供者，未使用真實帳號。

## 修正

| 問題 | 原因 | 處理 |
|---|---|---|
| 網頁無法輸入空白鍵 | winit 的 Space 轉換後成為 Unidentified | 轉為字元 " "，Windows 鍵轉為 Meta |
| 網頁與其他程式無法互相複製貼上 | Servo 的 clipboard 功能未啟用，只用行程內字串 | [clipboard.rs](../src/engine/clipboard.rs) 接上系統剪貼簿，轉換 CRLF 與 LF，只回應畫面上的頁面 |
| 下拉選單沒有反應 | 未處理 SelectElement。Servo 另會在首次聚焦時立即撤回選單 | 加入選單面板，[select_focus.js](../src/engine/select_focus.js) 在 mousedown 先聚焦 |
| confirm 與 prompt 一律視為取消，alert 不顯示 | 未處理 SimpleDialog | 加入標示來源的對話框。背景頁的對話框等使用者返回，重複出現時可停止顯示 |
| HTTP 驗證無法登入 | 未處理 AuthenticationRequest | 加入帳密面板，HTTP 連線顯示未加密提醒，不儲存密碼 |
| 登入視窗關閉後跳到不相關分頁 | 固定選取下一個分頁 | 記錄開啟者並返回該分頁 |
| 登入途中任一方可能休眠 | 守衛不知道視窗關係 | 仍有 opener 連結時，雙方都不休眠 |
| cache.match 遇到相對網址會拒絕 | Servo 只解析絕對網址 | 先以 Request 解析 |

## Service Worker 與 CacheStorage

以下是當時的狀態。2026-12-24 起兩者都已支援，見 [日常功能](daily-features.md#離線功能)。

- 註冊必定失敗。Servo 要求啟用 IndexedDB 才能取得儲存金鑰，Wisp 維持關閉，因此沒有背景 worker 需要回收。ready 與 getRegistrations 也不存在。主文件現在隱藏 navigator.serviceWorker，網站可正確改走一般網路。
- CacheStorage 只保存快取名稱，不保存回應。不同來源互相隔離，重啟後為空。
- 名稱與來源仍寫入設定檔的 client-storage-v1/reg.sqlite，網站資料清除不涵蓋此檔。列入 Phase 12。
- 因此暫不擴充 CacheStorage 的回應儲存。

## 驗收

    cargo test --release --locked --offline --bin wisp phase11c -- --ignored --nocapture --test-threads=1

- phase11c_input：空白鍵、注音組字與取消、複製剪下貼上、六格驗證碼的輸入與貼上、下拉選單、三種對話框、背景對話框與關頁釋放。
- phase11c_login：登入視窗與 postMessage、雙方休眠保護、跨站轉址與 SameSite=Lax、表單 POST、HTTP 驗證的取消與成功、重啟後保留持久 Cookie 並捨棄工作階段 Cookie。
- phase11c_storage：隱藏 Service Worker、快取查詢、來源隔離、刪除與重啟。
- 11B、7B、連續驗證碼測試與全部 JS 測試通過。連續驗證碼測試在舊版也會因視窗焦點競態間歇失敗，現在先取得焦點。

## 公開頁面取樣

未登入，約 8 秒取樣。Gmail 到達 Google 登入頁，有 3 個輸入欄。Outlook 只見標題與一張圖片。Discord 結果不穩定：舊版 2 次均為空白，新版 6 次中 5 次顯示登入表單（兩個輸入欄）。空白時有腳本錯誤，原因未定。

## 尚未驗證與已知限制

- Google、Microsoft 等真實帳號登入，以及實體鍵盤搭配微軟注音。IME 測試使用 winit 事件順序，未經過輸入法程式。
- 自動測試使用記憶體剪貼簿，以免覆寫使用者內容。與其他程式的實際複製貼上需手動確認。
- Servo 對跨來源視窗的 closed 固定回傳 false。網站無法得知使用者自行關閉登入視窗，可能需重新整理。
- Servo 不在 iframe 的首個文件執行相容腳本，框架內的下拉選單可能要點第二次。
- navigator.clipboard 維持關閉。Servo 的 readText 未檢查權限，需先完成 Phase 12 的權限介面。
