# Phase 4 影音播放與背景節流

本頁記錄最初的 Phase 4 測試。GstPlay 重複清理的修正、兩種格式與反覆關閉分頁的測試結果見 [Phase 4.1](phase-4.1.md)。

## 2026-12-15 驗收紀錄

Windows 除錯版已通過編譯、Clippy 與連續兩輪 7 項回歸測試。曾有一輪因一個背景分頁沒有在時限內休眠而失敗。現已為非同步位置查詢加上一次延遲重試，切回前景、重新排程或完成快照時取消。尚未證實先前逾時的根因。第二輪一般單頁工作集為 268.48 MiB，十頁為 389.22 MiB，九頁休眠後為 285.59 MiB。

本機測試先用 Servo 建立 WebGL 畫布並讀回綠色像素，再驗證影片尺寸、時間推進、背景暫停、阻止背景重新播放、切回後手動續播及休眠。這項量測包含 WebGL 裝置和視窗本身。GStreamer 釋放播放器時仍會記錄 `gst_bus_set_flushing: assertion 'GST_IS_BUS (bus)' failed`，原因未定。工作集下降無法排除原生資源洩漏。

**YouTube 尚未通過驗收。** 修正 WGL 後一般頁面已載入完成，但播放器顯示瀏覽器無法播放。一般頁和嵌入頁的 video 都沒有可用來源，主動要求播放後仍為 0×0、0 秒。固定版本 Servo de9da00 的 `typeof MediaSource` 回傳 `undefined`。尚無法驗證 YouTube 1080p 或音畫同步，沒有切換到系統 WebView。

### 本機影音獨立量測

| 狀態 | 工作集 MiB | 每 3 秒的程序 CPU 時間 |
| --- | ---: | ---: |
| 1080p 播放 | 542.77 | 2,578 ms |
| 切至背景 | 478.19 | 16 ms |
| 影音分頁休眠 | 357.89 | 未取樣 |

使用 GStreamer 1.28.9，設定 `GST_DEBUG=basesink:6`。首段播放的視訊輸出端收到 154 幀，音訊輸出端收到 262 個緩衝，兩者均記錄 0 筆丟棄。背景期間測試頁再次呼叫 play，進度只由 5.10 秒變為 5.12 秒。[播放截圖](phase-4-playback.png)

## 執行方式

在專案根目錄使用 Windows PowerShell。測試需要桌面、OpenGL、Python 3、GStreamer 與 VP8、Vorbis、WebM 外掛。測試影片會發出低音量測試音。

```powershell
. .\scripts\dev-env.ps1
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked -- --include-ignored --nocapture
python scripts/media-test.py
```

測試在 target/media-test 產生 15 秒的 1920×1080、30 fps WebM 動畫，含 48 kHz 測試音。僅在 127.0.0.1 的臨時連接埠提供測試頁和影片。測量程序在 3 秒內消耗的 CPU 時間以及 Windows 工作集。播放和背景的取樣時間相同，CPU 毫秒可以直接比較。視窗截圖輸出於 target/media.png 和 target/media-later.png。

另以公開 YouTube 影片測試實際相容性。將 watch 改成 embed 可測試嵌入頁。此測試獨立於本機驗收，要求載入後能讀到 1080p 以上的播放中影片。仍須另外核對音畫同步。

```powershell
$env:WISP_TEST_YOUTUBE = 'watch'
try {
    cargo test --locked render_scroll_resize -- --ignored --nocapture
} finally {
    Remove-Item Env:WISP_TEST_YOUTUBE
}
```

啟動 Wisp 並量測指定網址的 RSS 與私有記憶體。

```powershell
.\scripts\measure.ps1 -Url 'https://www.youtube.com/watch?v=aqz-KE-bpKQ'
```

## 分頁行為

- 切走分頁時，針對該 Servo WebView 的文件暫停 HTML audio 與 video。捕捉後續 play 事件，並在背景導覽、載入完成或 Servo 通報播放時重新套用。回到前景時移除監聽器，不自動續播。
- 事件只傳遞 WebViewId。主執行緒再次確認分頁仍在背景，避免延遲事件暫停前景頁。可見的 Split View 和 Peek 不會被當作背景分頁。
- 暫停時保留播放器與緩衝區以供續播。閒置休眠才會釋放 WebView。休眠後仍沿用 Phase 3 的 URL 和捲動位置復原方式，沒有儲存影片時間。
- DOM 節流涵蓋主文件和可讀取的同源 iframe。跨來源 iframe、封閉 Shadow DOM、Web Audio 和脫離文件的播放器不保證能暫停。
- Windows WebGL 初始化修正見 [Surfman 變更說明](../vendor/surfman/WISP.md)。
