# 日常功能

## 啟動

- 「啟動時」可選開新分頁（預設）或接續上次的分頁。接續時只載入上次使用中的分頁，其餘先休眠。
- 逐一關閉到最後一個分頁時，下次不接續。不正常結束時仍會先詢問是否復原。
- 由連結啟動時，連結留在最前面，上次的分頁接在後面。

## 預設瀏覽器與外部連結

- 按下「設為預設…」後，才在目前使用者的登錄檔登記 Wisp（只有 http 與 https），並開啟 Windows 的預設應用程式設定。Windows 不允許程式自行變更預設值。
- 登記的是目前執行檔的位置。移動執行檔後需要再按一次。
- Wisp 已開啟時，連結在現有視窗的新分頁開啟。沒有指定使用者時，優先使用上次的使用者，其次是已開啟視窗的使用者。
- 視窗之間以 `\\.\pipe\wisp-window-<pid>` 傳遞，只接受 http 與 https 網址，長度上限 16 KiB。視窗確認收到後，第二個程序才結束。

## 書籤

- 可從找到的 Chrome、Edge 設定檔或 HTML 檔匯入。只讀取對方的檔案，已有的網址不會重複或被改寫。
- 書籤可以搜尋、編輯、移到資料夾與刪除，刪除單一書籤後可以復原。刪除資料夾會先詢問。
- 資料夾只有一層，匯入時以「上層 / 下層」作為名稱。側欄中的資料夾預設收合。

## 歷史紀錄

- 可依標題或網址搜尋，刪除單筆、所有搜尋結果，或最近一小時、今天、最近 7 天、全部。
- 同一個網址只保留最近一次造訪。

## 下載

- 可暫停、繼續與取消。伺服器支援時從中斷處接續，連線中斷會自動重試；不支援時暫停只會停止接收，太久可能被伺服器中斷。
- 接續前以 ETag 或修改時間確認檔案沒有改變。關閉 Wisp 後不能接續。
- 可以指定存放位置。指定的磁碟不存在時，改存到系統的下載資料夾。

## 分頁聲音

- 正在播放聲音的分頁顯示喇叭，按下即可靜音，快捷鍵為 Ctrl + Shift + M。網頁不會知道自己被靜音。
- 只使用 Web Audio 的網頁可以從分頁選單靜音，但不顯示喇叭。

## 多組帳密

- 同一個網站可以儲存多個帳號。網址列的「填入帳密」在只有一組時直接填入，有多組時先選擇。
- 原有的密碼不需要轉換。

## 深色網頁

- 設定的「使用深色主題時的網頁」可選「維持淺色」、「由網站決定」（預設）或「全部深色」。
- 「全部深色」由引擎在繪製時替沒有深色設計的網頁換色，不改動網頁，照片與影片維持原色。可從 Wisp 選單讓個別網站維持原色。
- 以 `<img>` 載入的 SVG 圖示與 canvas 不會換色，深色圖示在深色背景上可能不明顯。

## 使用者腳本

- 可安裝 `.user.js`，例如 Greasy Fork 提供的腳本。安裝前會顯示名稱、適用的網頁與缺少的功能。
- 支援 `@match`、`@include`、`@exclude`、`@require`、`@run-at`、`@noframes`，以及 `GM_addStyle`、`GM_getValue` 系列、`GM_openInTab`、`GM_setClipboard`、`GM_log` 與 `unsafeWindow`。不支援 `GM_xmlhttpRequest`。

## 翻譯

- 把網頁翻成繁體中文或英文。翻譯在這台電腦上執行，網頁文字不會傳送。
- 每種語言第一次使用時，從 Mozilla 下載模型，畫面會顯示大小，內容以 SHA-256 核對。
- 翻譯時引擎約使用 300 MB 記憶體，停用 45 秒後釋放。
- 使用 Mozilla 的 [Bergamot](https://github.com/browsermt/bergamot-translator) 引擎（MPL-2.0），檔案在 `src/engine/translate`。繁體中文由簡體模型轉換，用詞可能偏向中國大陸。

## 離線功能

- 支援 IndexedDB、Cache API 與 Service Worker，網站可以在沒有網路時開啟。只有 https 與本機網址能使用 Service Worker。
- 網站的 worker 沒有工作 30 秒後結束，不會常駐。
- 清除網站資料時一併刪除。無痕視窗的資料在關閉時刪除。
- 尚未支援：推播通知、背景同步、module worker、`openWindow`、navigation preload。帶有內容的要求（例如送出表單）直接送往網路，不經過 worker。

## 回報網站問題

- 主選單的「回報網站問題」把目前網頁的網址、畫面、錯誤訊息與相關設定存成一個資料夾，內有 `report.txt` 與 `page.png`。
- 只存在這台電腦的使用者資料夾 `Reports`，不會傳送。從「設定 → 關於」開啟，可以自行刪除。
- 畫面與網址可能含有個人資料，交給別人之前請先看過。
- 無痕視窗、首頁與設定頁沒有這個項目。

## 測試

    cargo test --release --locked --offline --bin wisp
    cargo test --release --locked --offline --bin wisp <名稱> -- --ignored --nocapture

桌面測試名稱：`copied_formats`、`dark_pages`、`tab_sound`（需要音效裝置，實際量測輸出音量）、`library_pages`、`last_tabs`、`links_from_outside`、`offline_pages`、`paused_download`、`phase14_passwords`、`settings_page`、`site_report`、`translation`、`user_scripts`、`users_and_backups`。每項使用各自的程序。

測試不得讀取真實的瀏覽器設定檔，以 `WISP_TEST_BROWSERS` 指向暫存資料夾。登錄檔測試只寫入暫時的機碼，結束後刪除。
