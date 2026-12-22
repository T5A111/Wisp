# Phase 11D 上傳與下載

2026-12-22，Windows、Wisp Release 測試程式、純 Servo、本機伺服器。

## 原本的缺口

- 選檔欄位沒有反應，Wisp 未處理 Servo 的 FilePicker。
- Servo 不處理 Content-Disposition，沒有 a[download]，也沒有拖放事件。登入後的附件會變成亂碼頁面，或無法下載。
- 右鍵下載使用獨立連線，不含網站登入狀態。

## 做法

| 項目 | 處理 |
|---|---|
| 附件與無法顯示的類型 | [servo-net 修補](../vendor/servo-net/WISP.md) 在頁面導覽的回應中接手串流，Cookie、來源與轉址都沿用該次請求。原頁面停留不動 |
| a[download]、blob: 與 data: | [files.js](../src/engine/files.js) 處理同源連結，並保留 blob 直到網頁撤銷。常見存檔函式庫在點擊後立即撤銷也能存檔 |
| 右鍵下載 | 改由目前頁面發出，帶有登入狀態。DRM 分頁仍使用獨立連線 |
| 選檔 | [files.rs](../src/engine/files.rs) 在獨立執行緒開啟 Windows 對話框，支援多選、資料夾與檔案類型。對話框開啟時網頁與影片繼續運作 |
| 拖放上傳 | 送出 dragenter、dragover 與 drop，或填入游標下的選檔欄位。放在其他位置不會上傳，也不會離開頁面 |
| 安全 | 檔名移除路徑、控制字元、雙向文字控制碼與保留裝置名稱。同名加序號。完成檔標記為來自網際網路，不自動開啟 |
| 連續下載 | 同一頁 10 秒內超過 3 個檔案時，其餘等使用者允許。最多同時 4 筆，未完成上限 20 筆 |

## 驗收

    cargo test --release --locked --offline --bin wisp phase11d -- --ignored --nocapture

- 登入附件（Cookie 與 Referer）、轉址、PDF、中文檔名、自訂檔名、快取回應、data:、立即撤銷的 blob、iframe、只為下載而開的視窗。
- 右鍵下載、HTTP 403 錯誤、連續下載的詢問與允許、取消後移除 .part 並關閉連線。
- 拖放到選檔欄位、自訂區域與其他位置，實際上傳至伺服器。開啟並關閉真正的系統對話框，取消時保留原先的選擇。
- 11B、11C、7B、輸入法、遮罩與全部 JS 測試通過。

## 尚未驗證與已知限制

- 真實網站（雲端硬碟、信箱附件）尚未驗證。從檔案總管實際拖曳需手動確認，測試由程式內部的放下位置開始。
- PDF 目前一律下載，檢視功能屬於 Phase 14。
- 拖放事件以 MouseEvent 加上 dataTransfer 模擬，沒有 DragEvent 介面。拖曳過程沒有即時提示，跨來源 iframe 無法接收。網頁內部元素的拖曳仍不支援。
- Servo 的 window.open 不送出 Referer，要求 Referer 的附件網站可能拒絕。
- 不支援續傳。iframe 的 sandbox 下載限制尚未套用。
