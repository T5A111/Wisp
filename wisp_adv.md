# Wisp 專案進度觀察與排查建議（外部參考意見）

> **說明：** 本文件僅整理自外部檢視 `ARCHITECTURE_PLAN.md` 後所提出的觀察意見與排查方向，**不確定負責執行的 Agent 是否已經注意到、驗證過或正在處理以下事項**。請 Agent 視實際程式碼狀態、建置環境與優先順序自行評估採納。

---

## 1. 目前紀錄數據與原定目標落差彙整

以下數字整理自 `ARCHITECTURE_PLAN.md` 的單次／三輪實測紀錄（視口 `1673 × 983`）：

| 指標／項目 | 原定目標 | 目前實測紀錄 | 外部觀察 |
| :--- | :--- | :--- | :--- |
| **空白頁啟動基準** | 45–70 MB RSS | 205.5 MiB RSS / 355.7 MiB 私有提交（1944 控制代碼、100 執行緒） | 基準已明顯高於最初預算 |
| **GitHub 首頁載入** | 85–160 MB RSS（常規圖文） | 4.5E 單次 1228.86 MiB；4.6A-1 播放組 1155.9 MiB vs 取消影片組 607.4 MiB | 影片管線單獨推高 548.5 MiB RSS / 801.0 MiB 私有提交 |
| **關頁後殘留（17 秒）** | 接近單一分頁基準 | 4.6A-2 第三輪：播放組 564.0 / 620.9 MiB vs 取消影片組 380.8 MiB | 播放器與緩衝池雖已全數釋放，仍多出約 183–240 MiB |
| **主執行緒計時器延遲** | 流暢無卡頓 | 4.5E：GitHub 336 ms、YouTube 搜尋 484 ms、首頁 487 ms | 已接近半秒級別延遲 |
| **核心路線圖進度** | Phase 1–6 | 目前停在 Phase 4.6A-2；Phase 5（`adblock-rust`）與 Phase 6（`wry` DRM）尚未啟動 | 尚未進入省資源與混合路由的核心驗證階段 |
| **本機分叉套件** | 最小依賴、跟進上游 | 已累積 5 個 `vendor/` 修補（`stylo`、`gstplay`、`servo-pixels`、`servo-net`、`servo-layout`） | 後續升級 Servo 的維護成本正在上升 |

---

## 2. 四項值得留意的潛在風險與觀察意見

### 2.1 `libservo` 鎖定版本疑慮（`de9da00` vs `v0.9.0`）
- 文件中從 Phase 4.3A 到 4.4G 反覆提及 `Servo de9da00`，且紀錄了「未啟用 `FontFace`」「尚未實作 `aspect-ratio` / `container` 尺寸」等缺口。
- 公開資訊顯示 **Servo 0.9.0** 已於 2026 年 12 月 11 日發布，涵蓋了 `FontFace`/`FontFaceSet`、`aspect-ratio` 以及 HTTP 快取儲存等更新。
- **建議確認：** 不確定專案是否已經升級，建議核對 `Cargo.lock` 中 `libservo` 實際鎖定的 Git rev 是否位於 `v0.9.0` 或之後，以及現有 5 個 `vendor/` 修補中是否有已可移除的項目。

### 2.2 記憶體偏高主因疑為 4K 轉換緩衝池與「至少 4 MiB」大區域
- 4.6A-1 與 4.6A-2 顯示 GstPlay（2/2 或 6/6）與緩衝池（9/9 或 27/27）皆已釋放，HTTP 快取差距也僅約 3–6 MiB，因此主要殘留可能不在播放器未關閉。
- **兩個關鍵數據：**
  - `3840 × 2070` 轉換池設定每幀 `31,795,200 bytes`（約 30.3 MiB，相當於 4K RGBA 單幀），若管線或佇列中保留多幀未壓縮畫面，CPU 記憶體會快速暴增。
  - `HeapOptimizeResources` 僅回收 18.5 MiB RSS（564.0 → 545.5 MiB），但 `VirtualQuery` 統計中單段至少 4 MiB 的已提交私有區域仍維持在 **428.6 MiB**（播放組第一組 487.8 MiB vs 取消影片組 259.2 MiB）。這類大區域較可能是 `VirtualAlloc`、配置器 Arena（如 `jemalloc`）、GStreamer 或圖形驅動／媒體管線保留。
  - 另觀察到 4.6A-2 取消影片組三輪關頁後從 351.8 → 376.9 → 381.1 MiB 微幅上升，三輪樣本仍不足以排除慢洩漏。

### 2.3 `vendor/` 分叉、JS 相容墊片與 GStreamer SDK 的副作用
- **JS 相容墊片對延遲與快取的影響：** `svg_color.js` 會改寫呈現屬性並寫入暫時根屬性強制刷新 SVG 序列化快取，加上 `media_containers.js` 以 `ResizeObserver` 反覆回寫 `--wisp-cq-width`/`--wisp-cq-height`，在動態頁面上可能增加額外樣式重算與快取堆積，進而影響計時器延遲（336–487 ms）。
- **GStreamer SDK 過大與安全性提醒：** 測試紀錄出現外部掃描器、`giolibproxy.dll` 與 `gstpython.dll` 載入警告，可能推高啟動時間與空白頁控制代碼／執行緒數（1944 handles / 100 threads）。此外文件目前使用 **GStreamer 1.28.9**，而 **1.28.10** 已於 2026 年 12 月 10 日釋出，修補了多項安全通報與 `glcolorconvert` 在 10-bit WebM/VP9 的 Alpha 錯誤。
- **其他已知邊界：** `document.all` 暫以 `NaN` 替代可能誤觸 `typeof` 偵測；`WISP_HTTP_CACHE_ENTRIES` 預設 5,000 項且未設位元組上限，長時間多站瀏覽可能有膨脹風險。

### 2.4 圖片鋸齒線索與文件目錄落後
- 4.5D 修正的是向量光柵化（SVG 等）在非整數 DPI 下的像素取整，通常**不涵蓋點陣圖大幅縮小時的取樣濾波鋸齒**。
- 4.5E 紀錄中 Google 臺北市立動物園左上圖示（`ratings-corner.png`）仍疑似裁切，尚未結案。
- 第 4 節目錄結構尚未反映新增的 `svg_color.js`、`media_containers.js`、`visibility.js` 與 5 個 `vendor/` 目錄。

---

## 3. 建議的下一步排查順序（供參考）

1. **核對 `Cargo.lock` 的 `libservo` 版本並盤點 `vendor/`**
   - 確認實際 commit 與 `v0.9.0` 的關係，暫緩新增非必要的 `vendor/` 分叉。
   - *驗證方式：* 確認 `libservo` rev 並列出仍需保留與可移除的本機修補。

2. **追蹤大區域記憶體持有者，並評估瘦身與升級 GStreamer**
   - 在 Windows 上使用 WPR / WPA 啟用 `VirtualAlloc Commit` 追蹤並載入 PDB，重跑 `.\scripts\media-memory.ps1 -Repeat`，確認關頁後未釋放之 428.6–487.8 MiB 大區域的實際呼叫堆疊。
   - 評估限縮 `GST_PLUGIN_PATH_1_0` 至最小必要外掛（排除 `gstpython.dll`、`giolibproxy.dll` 等），並評估升級至 GStreamer `1.28.10`。
   - 檢查 `vendor/gstplay` 的視訊輸出格式是否被迫走 CPU 端 `3840 × 2070` RGBA 轉換池與其佇列深度。
   - *驗證方式：* 確認無多餘外掛載入警告，並能指認出播放組與對照組差額最大的前三名配置來源。

3. **隔離測試 JS 墊片與釐清圖片鋸齒類型**
   - 以 `WISP_TEST_BASELINE=1`（或單獨開關 `svg_color.js`、`media_containers.js`）對照 4.5E 測試頁，觀察延遲與 `image_cache` 差異。
   - 針對實際出現鋸齒的圖片，確認其屬於 `<img>` 點陣圖（比對 `naturalWidth` 與顯示尺寸比例）還是 `<svg>`，再決定對應修正方向。
   - *驗證方式：* 取得墊片開關前後的延遲與記憶體差異，並標出鋸齒圖片的 DOM 類型與像素尺寸。

4. **視情況推進 Phase 5（`adblock-rust`）與 Phase 6（`wry` DRM）**
   - 透過 `WebViewDelegate::load_web_resource` 整合 `adblock-rust` 攔截廣告腳本與多餘影片，對一般網站降低 RAM 的效果可能比持續修補單站視覺更直接；完成 Phase 6 也能驗證混合雙引擎架構。
   - *驗證方式：* 啟用 Phase 5 後重跑 `.\scripts\regression-45e.ps1` 比較阻擋數與 RSS；確認進入 DRM 網域及關閉分頁後 `wry` 子行程可正確回收。