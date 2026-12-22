# 分段串流

2026-12-22，Windows、Wisp Release 測試程式、純 Servo。全部是通用實作，沒有針對個別網站的程式碼。

## 做法

Servo 沒有 Media Source Extensions。Wisp 自行實作標準介面與資料管理，GStreamer 只負責解碼。

- 支援 MP4 與 WebM 分段，影像為 H.264、H.265、VP8、VP9、AV1，聲音為 AAC、Opus、Vorbis、FLAC、AC-3 與 E-AC-3。實際可用的格式取決於電腦的解碼器。
- 播放位置以前超過 20 秒的資料，在總量超過 40 MiB 後釋放。影像上限 128 MiB，聲音上限 16 MiB。
- 提供 `navigator.mediaCapabilities` 與 `getVideoPlaybackQuality`，供播放器選擇畫質。
- 優先使用 Direct3D 11 硬體解碼。GStreamer 1.28.9 的 Direct3D 12 解碼器偶爾在起播時互鎖，並使整個網頁停止回應。

## 實際網站

未登入，2026-12-22 測試。

| 網站 | 結果 |
|---|---|
| YouTube 一般影片 | 播放、跳轉、暫停、換影片、上一頁正常。兩部影片切換畫質共 48 次，每次都能續播 |
| YouTube Shorts 與直播 | 正常 |
| Twitch 首頁直播、Bilibili、Vimeo、Dailymotion | 正常 |
| hls.js 與 dash.js 示範頁 | 正常，自動升到 1080p 與 4K |

YouTube 同一部 60 fps 影片：

| 情境 | 每秒顯示張數 | CPU（單一核心為 100%） | 工作集 |
|---|---:|---:|---:|
| 1080p | 約 60 | 約 100% | 約 710 MiB |
| 4K | 約 55 | 約 220% | 約 960 MiB |

同一頁面不播放影片時約 620 MiB。1080p 連續播放約 220 秒，每秒顯示約 61 張。該次使用 Direct3D 12 解碼器，工作集在 760 至 940 MiB 之間。

## 一併修正

- 影片播放中，狀態再次更新時會被誤判為暫停。
- 以 `cloneNode` 複製的 SVG 圖示只顯示左上角。

## 驗收

    cargo test --release --locked --offline --bin wisp streaming -- --ignored --nocapture --skip streaming_site
    cargo test --release --offline --locked -p servo-media-player --lib

`streaming_site` 用於量測公開網頁，以 `WISP_STREAM_SITE` 指定網址，`WISP_STREAM_STEPS` 指定步驟。

## 已知限制

- 不支援加密內容。有版權保護的影片（包含部分 Vimeo 影片）無法播放，只有 DRM 白名單網站會使用原生引擎。
- 直接把 `.m3u8` 或 `.mpd` 網址放進影片標籤時不會播放，會立即回報不支援，讓網站改用自己的播放器。
- 不接受 HDR 與 10 位元的 VP9，網站會改用一般格式。
- 不支援 Worker 內的 MediaSource 與 `ManagedMediaSource`。
- 無法得知掉了幾張畫面，`droppedVideoFrames` 固定為 0。
- 未測試登入後的內容、會員畫質與需要先看廣告的網站。
