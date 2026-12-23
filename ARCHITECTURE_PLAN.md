# ARCHITECTURE_PLAN.md — 高效能低資源 Rust 混合雙引擎瀏覽器架構藍圖

## 1. 專案願景與核心效能目標
本專案旨在打造一款兼顧**極致低資源佔用**、**多核心並行渲染效能**與**商業串流相容性**的現代桌面瀏覽器。
- **主渲染核心（99% 網頁與開放媒體）：** 採用純 Rust 編寫的 **Servo 引擎（`libservo`）**，結合 **WebRender** GPU 合成器、**SpiderMonkey** JS/WASM 引擎與 **GStreamer** 多媒體管線，實現單一引擎多執行緒共用快取與多核心並行 CSS 排版。
- **混合 DRM 路由核心（受保護商業串流）：** 針對 Netflix、Disney+ 等強制要求 Widevine/PlayReady VMP 簽章的網域，透過**網域分流路由器**在同一個視窗框線內按需掛載作業系統原生 WebView（`wry`），一旦離開該網域或關閉分頁即刻銷毀釋放，確保主程式不受重型行程拖累。
- **資源預算目標（視作業系統與媒體緩衝而定）：**
  - 啟動閒置基準：約 45–70 MB RSS
  - 單一常規圖文網頁：約 85–160 MB RSS
  - 開啟 10 個分頁並觸發背景休眠後：總體 RSS 維持在接近 1–2 個作用中分頁的水準

---

## 2. Rust 核心依賴選型（Crate Stack）

嚴格控制依賴樹規模，關閉非必要預設功能旗標：

| 架構層級 | 指定 Rust Crates | 職責與整合約束 |
| :--- | :--- | :--- |
| **主渲染引擎** | `libservo`（Git `servo/servo`，啟用 `media-gstreamer`） | 負責 HTML5 解析、Stylo 並行 CSS 計算、排版、SpiderMonkey JS 執行、WebGL 與 HTML5 影音播放。 |
| **視窗與事件迴圈** | `winit` | 建立跨平台原生視窗，管理鍵鼠輸入、滾輪捲動、視窗縮放與背景執行緒喚醒（`EventLoopProxy`）。 |
| **GPU 圖形橋接** | `surfman` | 透過 `raw-window-handle` 綁定 `winit` 視窗，提供跨平台 OpenGL ES / ANGLE 表面供 WebRender 繪製。 |
| **零負擔 GPU 介面** | `egui` + `egui_glow` | **複用 `surfman` 的同一個 OpenGL 上下文**，直接在視窗頂部區域繪製分頁列、網址列與書籤列，無需額外 WebView。 |
| **按需 DRM 備援層** | `wry` | 僅在命中 DRM 網域白名單時動態建立子視圖（Child WebView）承接 Widevine/PlayReady 播放；非 DRM 狀態下零實例駐留。 |
| **網路層廣告攔截** | `adblock`（`adblock-rust`） | 在發起網路請求前比對 EasyList 規則，直接阻擋廣告與第三方追蹤腳本，降低頻寬與記憶體消耗。 |
| **非同步與本地儲存** | `tokio` + `rusqlite`（`bundled`） | `tokio` 負責檔案下載與休眠排程；`rusqlite` 儲存書籤、歷史紀錄、DRM 網域清單與休眠分頁快照。 |

---

## 3. 視窗空間配置與雙引擎切換機制

### 3.1 視窗幾何劃分
- **垂直排列（預設）** 使用 42 邏輯像素的頂部導覽列及左側頁籤。側欄預設 240，可拖曳調寬、收合至 48 或自動隱藏。
- **水平排列** 將 36 邏輯像素的頁籤列放在 42 邏輯像素的導覽列上方。
- **共用內容視口** 依排列、間距與 DPI 算出實體矩形，繪圖、指標命中與座標轉換共用此矩形。切換時保留原有 WebView。Servo 使用同一個 surfman GL 上下文的內容緩衝區，合成至視窗預設 framebuffer，egui_glow 直接在該 framebuffer 繪製介面。Phase 6 的 DRM 子視圖也須對齊此矩形。

### 3.2 分頁後端狀態機（`TabEngineBackend`）
每個分頁在生命週期中僅處於以下三種互斥狀態之一：
```rust
pub enum TabEngineBackend {
    /// 預設高效能模式：由主 Servo 引擎管理的輕量 WebView
    Servo {
        webview_id: ServoWebViewId,
    },
    /// 受保護串流模式：僅在 DRM 網域啟用，離開網域或關閉分頁立即 Drop
    NativeDrm {
        webview: wry::WebView,
        domain: String,
    },
    /// 深度休眠模式：背景閒置逾時後釋放所有引擎資源，僅保留狀態快照
    Hibernated {
        url: String,
        title: String,
        scroll_y: f32,
    },
}
```

---

## 4. 專案目錄結構規範

```text
src/
├── main.rs                  # 程式進入點、winit 事件迴圈、OpenGL 幀合成與全域快捷鍵
├── engine/
│   ├── router.rs            # 網域分流路由器：判斷目標 URL 應交由 Servo 或 NativeDrm 處理
│   ├── servo_host.rs        # 初始化 surfman GL 上下文、管理 libservo 實例與 WebRender 視口
│   ├── drm_host.rs          # 封裝 wry 子視圖的按需掛載、尺寸同步與徹底銷毀邏輯
│   ├── delegate.rs          # 實作 ServoDelegate / WebViewDelegate（標題、URL、載入進度、新視窗攔截）
│   └── net_interceptor.rs   # 整合 adblock-rust 過濾器與 User-Agent 相容性標頭控制
├── browser/
│   ├── tab_manager.rs       # 多分頁排程器、狀態切換與背景分頁休眠回收守護者
│   ├── media_policy.rs      # 背景分頁影音自動暫停與 GStreamer 管線節流策略
│   └── storage.rs           # rusqlite 書籤、歷史紀錄、自訂 DRM 網域清單持久化
└── ui/
    └── chrome_overlay.rs    # 基於 egui_glow 的極簡分頁列、網址列與書籤列
```

---

## 5. 分階段實作路線圖（Phased Execution Roadmap）

### Phase 1：建置環境驗證與單一 Servo `WebView` 渲染
- **目標：** 完成 `libservo` 編譯對接，建立 `winit` 主視窗與 `surfman` OpenGL 上下文，實作 `ServoDelegate` 與 `EventLoopProxy` 喚醒迴圈，成功渲染網頁並支援滾輪捲動與視窗縮放。
- **驗收標準：** 能正常開啟靜態與現代 CSS 排版網頁，畫面流暢無撕裂。

### Phase 2：共享 GPU 上下文的雙排列介面與事件分流
- **排列與偏好** 支援垂直和水平切換、側欄調整及淺色／深色／跟隨系統主題。Phase 2 僅顯示目前頁籤，書籤限本次使用。多分頁、釘選及持久化留至 Phase 3。
- **目標：** 在同一個 OpenGL Framebuffer 上繪製頂部 `42px` 工具列（分頁標籤、網址輸入框、前進／後退／重新整理、書籤按鈕），並精準分流滑鼠與鍵盤焦點（點擊工具列時不穿透至下方網頁）。
- **驗收標準：** 網址列可輸入網址或搜尋關鍵字跳轉，網頁標題與實際 URL 即時同步顯示。

### Phase 2.5：Wisp Glass
- **外觀** 預設為石墨灰，另提供珍珠白、曜石黑與跟隨系統。排列、主題、網站圖示色彩、搜尋框設定獨立保存。網頁本身的色彩不變。
- **互動** 波紋 Logo 選單、浮動搜尋框及外觀設定攔截輸入。主題切換只放在外觀設定，移除常駐引擎標示與狀態燈。沉浸模式使用完整視窗，滑鼠靠近邊緣才顯示導覽列或側欄。覆蓋區不觸發內容重排。
- **效能** 在共用 GL 上下文用漸層、亮邊與陰影表現霧面玻璃，避免每幀取樣並模糊整個畫面。網頁圖示只在圖示或偏好變更時更新。

### Phase 3：多分頁管理、新視窗攔截與激進分頁休眠
- **目標：** 實作 `Ctrl/Cmd + T` 新增分頁、`Ctrl/Cmd + W` 關閉分頁，攔截 `target="_blank"` 與 `window.open()` 轉為內部新分頁；串接 `rusqlite` 保存書籤與歷史紀錄；實作背景分頁休眠排程器（閒置超過設定時間自動保存 URL 與捲動座標並銷毀 `WebView`，切回時自動重建）。
- **驗收標準：** 開啟 10 個分頁並靜置觸發休眠後，系統 RSS 記憶體顯著回落至接近單一分頁水準。

### Phase 3.5：桌面瀏覽操作
- **3.5A** 新分頁首頁與捷徑管理。
- **3.5B** 橫向與垂直分頁共用拖曳排序、釘選、資料夾、右鍵選單及復原關閉分頁。
- **3.5C** 整合分頁、書籤與歷史搜尋，加入頁內尋找、縮放與設定中心。
- **3.5D** 工作區、可調整寬度的雙欄與 Peek 預覽。附加頁面使用共用 GL 上下文的 Servo 離屏渲染，關閉即釋放附加頁面。
- [操作、驗收與限制](docs/design/phase-3.5d/README.md)

### Phase 4：HTML5 影音串流（GStreamer）與背景媒體節流
- **目標：** 驗證 GStreamer 媒體管線可流暢播放 1080p HTML5 影片（如 YouTube），並實作 `media_policy.rs`，當使用者切換至其他分頁時自動暫停背景分頁的媒體播放以釋放 CPU 與解碼緩衝。
- **驗收標準：** YouTube 播放音畫同步，切換分頁後背景分頁 CPU 佔用迅速下降。

### Phase 4.1：播放器相容性與資源釋放
- 檢查 GStreamer 播放器在休眠和關閉分頁時的生命週期，分別驗證 WebM 和 MP4 的 1080p 播放與背景 CPU。詳見 [Phase 4.1 驗收紀錄](docs/phase-4.1.md)。
- YouTube 另行驗收，保持 Servo 路由。直接播放本機檔案的測試無法涵蓋 MSE 自適應串流。

### Phase 4.2A：可見頁面的動畫排程
- 沿用 Servo 的刷新驅動，補上動畫起停通知及可見動畫逾時補幀。檢查 CSS 動畫、轉場、requestAnimationFrame 與閒置行為。[測試方法與 GitHub 前後對照](docs/phase-4.2a.md)

### Phase 4.2B：可見性觀察與圖片延遲載入
- 在桌面測試中開關 Servo 的 IntersectionObserver，比對本機捲動、GitHub 首頁與 YouTube 搜尋結果。啟用前須確認網站顯示與關閉時的資源釋放。[驗收紀錄](docs/phase-4.2b.md)

### Phase 4.2C：SVG 序列化與圖片相容性
- 修正內嵌 SVG 重複輸出的命名空間宣告。驗證 SVG 像素、CSS 遮罩、WebP、AVIF 與備援圖片選擇，並記錄網站圖片請求與顯示結果。[驗收紀錄與截圖](docs/phase-4.2c.md)

### Phase 4.2D：大型網站的可見性與載入量測
- 驗證 GitHub 登出首頁標題及 YouTube 搜尋頁可見縮圖。以相同測試程式比對停用相容處理後的結果，記錄主文件收完、首次內容繪製、載入事件與縮圖時間。[驗收紀錄及限制](docs/phase-4.2d.md)

### Phase 4.2E-1：Release 建置與量測基準
- 使用 Cargo 標準 release 設定，保留 debug 快取。以 `.\scripts\run.ps1` 啟動，加入 `-Profile debug` 可對照。
- 按需使用 `.\scripts\observer-site.ps1 -Site youtube -Profile release` 量測載入時間，或以 `.\scripts\measure.ps1 -Layout -Profile release` 量測工作集。兩種組態的 JSON 和截圖分別保存，請循序執行。

### Phase 4.2E-2：輸入焦點、事件迴圈與圖片可見性
- Windows 組字結束只清除尚未完成的組字，保留網頁焦點。本機六位數輸入測試可用 `WISP_TEST_IME=1` 執行桌面測試，無須登入。
- 滑鼠移動和滾輪事件按順序傳給 Servo，透過既有 Waker 合併待處理的喚醒。鍵盤及點擊保留即時處理。
- YouTube 相容層在目標尺寸改變後重新判斷可見性，每幀共用同一元素的位置讀取，移除最後一個觀察者時解除尺寸監聽。其他網站缺圖仍需逐站診斷。

### Phase 4.2E-3：GPU 合成、捲動與圖示
- 主頁和分割頁各自記錄重繪需求。僅 UI 更新時重用現有離屏 framebuffer，仍逐幀合成至視窗。切換分頁、改變尺寸、縮放、解除遮蔽、動畫補幀與 Servo 通知可觸發重畫。未新增 GL context 或畫面副本。
- 內嵌 SVG 的 XLink 屬性在缺少宣告時補上命名空間。分頁可沿用同來源捷徑圖示，忽略全透明圖片，並在深淺色背景上補足對比。此修正不涵蓋 CSS mask、AVIF 或站點資源請求失敗。
- `cargo test --locked --test svg_namespace` 驗證 SVG。載入開發環境後可用 `WISP_TEST_COMPOSITE=1` 執行桌面測試，檢查連續八幀 UI 重繪、捲動與視窗尺寸改變。

### Phase 4.2E-4：HTTP 快取與圖示記憶體
- 網頁圖片和其他資源沿用 Servo 的 HTTP 快取及解碼流程。預設記憶體快取容量為 5,000 項，可用 `WISP_HTTP_CACHE_ENTRIES` 指定 128 至 16,384 項。此數值不限制 RSS 或解碼後的像素用量。
- 選用 `WISP_SESSION_DISK_CACHE=1` 時，Servo 可將一般工作階段淘汰的項目寫入暫存目錄，容量目標約 100 MiB。預設關閉，不設定跨次啟動的持久路徑。比較時使用相同網站與捲動路徑，觀察首次與同次啟動內重訪的載入時間及 RSS。
- 分頁與捷徑透過 [quick_cache](https://github.com/arthurprs/quick-cache)（MIT）按 HTTP(S) 來源共用 32 × 32 圖示，容量設為 128 個來源。像素變更時更新紋理，清除歷史或切換圖示色彩時清空快取。仍在使用的分頁和捷徑各自保留引用，最後一個引用釋放後由 egui 回收紋理。
- Servo 圖示以預乘 Alpha 縮放後才轉為直通 Alpha。此處未新增 AVIF 解碼或 CSS 遮罩支援，網頁內的延遲載入與動畫問題由下一節處理。

### Phase 4.2E-5：網頁相容性墊片層
- 實作進度：已加入觀察器備援及首頁樣式，待實站驗收。鎖定版 Servo 在 `<head>` 掛入文件時排程 UserScript，未保證早於所有頁內腳本。僅 GitHub 和 www.youtube.com 頂層文件補缺少的 API。沿用每幀共用的幾何量測，調整自 [intersection-observer 0.12.2](https://github.com/GoogleChromeLabs/intersection-observer) 的參數解析，保留 W3C 授權。缺少原生尺寸觀察器時才初始化 [@juggle/resize-observer 3.4.0](https://github.com/juggle/resize-observer)（Apache-2.0）。套件與授權隨專案提供，無須執行期連線。
- 目前限制：Servo 會共用 User Stylesheet。CSS 以首頁中繼資料、登出狀態及主標題結構縮小範圍，無法單靠選擇器驗證來源、視窗交集或動畫是否停滯。未實作跨框架與所有巢狀裁切的交集運算。測試版可設定 `WISP_TEST_BASELINE=1` 停用以上注入以供比對。
- 延續 E-2 的問題清單，以純 Servo `UserContentManager` 在 `document_start` 注入輕量 `IntersectionObserver` 與 `ResizeObserver` 相容實作，先補齊 GitHub 等已確認受影響站點需要的 API，再依實測擴大範圍。Polyfill 須符合觀察目標、捲動與尺寸變動通知，並在取消觀察或文件卸載時釋放監聽器。
- 採用只讀取、不改寫頁面 DOM 的保底顯示 User Stylesheet，僅讓可見範圍內、因入場動畫尚未觸發而透明的內容先顯示。保留 `[hidden]`、`display:none`、`visibility:hidden`、`inert`、`aria-hidden`、模態層與使用者刻意設定的透明狀態；避免全站 `* { opacity:1 !important }` 規則。
- 驗收須比較注入前後的 GitHub 首頁、YouTube 搜尋頁及一般含隱藏內容的測試頁，確認可見內容恢復、捲動及延遲載入正常，瀏覽器關閉可釋放文件與監聽器，未登入表單或互動視窗沒有非預期顯示。這是相容性補救層，不取代 Servo 原生 API 的實作或網站相容性修復。

### Phase 4.3A：跨網站響應式排版
- 在 Stylo 解析 `cqw`、`cqh`、`cqi`、`cqb`、`cqmin`、`cqmax`，讓使用這些單位的 `calc()` 和 `min()` 宣告參與排版。移除 GitHub 展示區的寬度覆寫。開啟 Servo 非替換元素的 `aspect-ratio`，沿用原生 Flexbox 與 Grid。
- Servo de9da00 尚未實作查詢容器尺寸。啟用 `container-type` 後，`media_containers.js` 以 ResizeObserver 量測圖片、影片、畫布上層的尺寸容器，透過行內 CSS 自訂屬性 `--wisp-cq-width`、`--wisp-cq-height` 傳遞 CSS 像素值。數值可能延後一幀更新。未量測的軸沿用 Stylo 的小視窗備援。未支援完整 `@container`、`container` 簡寫或所有動態容器。來源、授權與升級條件見 [Stylo 修補說明](vendor/stylo/WISP.md)。
- 載入 `scripts/dev-env.ps1` 後，以 `$env:WISP_TEST_LAYOUT43='1'` 執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。本機測試頁比較兩種視窗尺寸、等比網格、置中媒體、六種相對單位及刻意裁切的畫布。

### Phase 4.3B：影音解碼、背景資源與播放器釋放
- HTTP(S) 文件缺少 `Element.animate` 時，首次存取才初始化 [web-animations-js 2.3.2](https://github.com/web-animations/web-animations-js) 基礎版。保留既有原生 API。支援進度條常用的播放、暫停、跳轉與取消。未實作完整 Web Animations 規格。
- Windows GStreamer 1.28.9 使用 [專案版 GstPlay](vendor/gstplay/WISP.md)，調整 AV1 解碼器優先序、媒體佇列及停止流程。仍由 Servo 渲染。透過 `scripts/run.ps1` 啟動以載入專案 DLL。
- 驗收：本機 MP4、WebM 的 1080p 畫面取樣、切頁暫停、休眠與重複關頁；實站比對影片元素重建次數、播放進度、RSS 和播放器釋放。見 [4.3B 紀錄](docs/phase-4.3b.md)。

### Phase 4.3C：JavaScript 與主執行緒負載
- 跨站媒體容器檢查每幀最多處理 32 個媒體元素，在兩條祖先鏈之間檢查 2 ms 軟預算。單次樣式查詢仍可能超時。隱藏時暫停，恢復可見時續做，離頁清空佇列。大量媒體的容器尺寸可能延後數幀更新。
- 既有可見性補丁共用每幀的視窗尺寸，預先解析邊距。維持原網站範圍。以 `node tests/media_containers.cjs` 檢查分批、暫停、恢復與清理。
- 桌面測試的 HostPerf 記錄 Servo 事件處理與繪製耗時，兩者可能重疊。網頁探針在前 8 秒抽樣計時器延遲，包含腳本、排版及排程等待。GitHub 寬版單次對照的 FCP 從 677 到 702 ms，load 從 1173 到 1167 ms，延遲至少 50 ms 均為 3 次。尚無穩定加速證據。曾在 Host dropped 後超過 35 秒，重測正常退出，原因待查。

### Phase 4.3C-1：跨站圖示診斷
- 在 953 × 751 網頁區域對照 Wisp 和 Chrome。YouTube 窄版側欄四個 SVG 已建立，外層圖示的顯示狀態阻止排版。測試頁單獨改變 display 後四個圖示可見。GitHub 頁首標誌在兩邊都可見。詳見[量測、限制及重現步驟](docs/phase-4.3c-1.md)。
- 後續優先追查元件建立時的 hidden 屬性與更新流程。維持正式版行為，避免強制顯示其他隱藏內容。

### Phase 4.3C-2：動態圖示顯示狀態
> 歷史紀錄。4.4F 已移除下述站別補丁並替換測試。
- YouTube 迷你側欄的圖示綁定使用 `[[data.thumbnail]]`。在缺少 thumbnail 的四列，追蹤到元件連線後、SVG 插入前寫入物件值，導致 hidden 生效。沒有確認該物件的產生原因，亦未證實 Servo 的通用元件生命週期有誤。
- 僅在 www.youtube.com 頂層頁面，針對具有圖示資料、沒有縮圖、已產生 SVG 路徑的迷你導覽列圖示，移除空值 hidden。保留作者 CSS、隱藏容器與其他元件。導覽及視窗事件合併至下一幀，另在最後一次事件後 1.2 秒補查一次，離頁取消待辦工作。更慢的非同步更新可能漏檢。
- `node tests/guide_icons.cjs` 檢查排程、排除條件及離頁清理。未設定 WISP_TEST_ICON_AB 和 WISP_TEST_WIDE 時，執行 `.\scripts\observer-site.ps1 -Site youtube-home -Profile release` 檢查正常模式 SVG 尺寸。953 × 751 實測四列皆為 24 × 24，見[修正後截圖](docs/design/phase-4.3c-1/youtube-home-recovered.png)。4.3C-1 的原始截圖保留歷史基準。

### Phase 4.3C-3：跨站 SVG、遮罩與字型圖示
- Servo de9da00 會把內嵌 SVG 序列化為獨立圖片。新增 `src/engine/svg_color.js`，將 HTML 內使用 fill 或 stroke 屬性指定 currentColor 的 SVG 計算色寫入根節點 color 屬性。保留原有顏色。每幀最多處理 32 個待辦 SVG，在兩次讀取之間檢查 2 ms 軟預算。離頁斷開觀察器、清空佇列。尚未涵蓋純 CSS 指定的填色、所有互動變色與封閉 Shadow DOM。
- [Stylo 修補](vendor/stylo/WISP.md) 以 inset 裁切模擬單層水平或垂直硬邊 mask-image。僅支援兩個同百分比色標且一個全透明、另一個完全不透明的情形。保留既有 clip-path。URL、柔邊及多層遮罩未實作。
- [本機桌面測試截圖](docs/design/phase-4.3c-1/icons-43c3.png) 驗證靜態及動態填色、描邊、作者指定色、兩方向遮罩與 WOFF2 字形。字型取自鎖定 Servo 的 tests/wpt/tests/css/WOFF2/support/valid-001.woff2，沿用 [WPT BSD 授權](tests/green.avif.LICENSE.md)。字元 P 顯示為 PASS。此樣本已可解碼，未更換字型引擎。底排中間的 AVIF 仍未解碼。
- 重現方式為載入 `scripts/dev-env.ps1`，設定 `$env:WISP_TEST_IMAGES='1'`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。測試完成後移除該環境變數。

### Phase 4.3C-4：AVIF、SVG 遮罩與延遲載入
- [Servo pixels 修補](vendor/servo-pixels/WISP.md) 透過 image、mp4parse 和 dav1d 解碼主要品牌為 avif 的靜態圖片。沿用既有快取、跨來源狀態及預乘 Alpha 流程。未新增動畫 AVIF，也未修改 Servo 的 picture 類型清單。Windows 請透過 `scripts/run.ps1` 啟動，讓程式找到 SDK 的 dav1d.dll。
- [本機測試截圖](docs/design/phase-4.3c-4/images.png) 底排中間為直接載入的 AVIF，右側是 picture 選到的 WebP。右上方另測 SVG 內部 url(#id) 遮罩與 CSS 內嵌 SVG 資料網址。後者僅處理空元素的單一行內 mask-image 宣告，要求純色背景、固有尺寸等於元素尺寸、最大 256 × 256，且樣式長度不超過 32768。未支援外部 URL、一般樣式表遮罩及多層合成。
- 頂層 HTTP、HTTPS 與 data 文件缺少原生 IntersectionObserver 時提供視窗相交判定。第一個目標開始觀察後才啟動監聽，最後一個目標移除時停止。未完整模擬所有祖先裁切及 iframe，也未改動 HTML loading 屬性。
- 本機測試沿用 4.3C-3 指令。另以 `WISP_TEST_LAZY=1` 單獨測試延後載入、捲入、離開和再次進入。實站使用 `scripts/observer-site.ps1 -Profile release` 搭配 `-Site github`、`-Site youtube` 或 `-Site youtube-home`。GitHub 可另設 `WISP_TEST_TOP=1`，在第五秒捲回頁首取樣，與一般 15 秒效能測試分開。

### Phase 4.4A：跨網站 CSS 具名容器與尺寸查詢
- 啟用 Stylo 的 `container` 簡寫、`@container`、具名祖先查找與巢狀條件。尺寸、名稱或查詢軸改變時重新比對後代規則。網站樣式由 Stylo 判定，沒有為 GitHub 表單加入 CSS 覆寫。
- Servo de9da00 尚未實作原生容器尺寸回傳。沿用 ResizeObserver 量測內容框，先檢查表單與媒體祖先，再分幀走訪其餘元素。新增子樹與類別變更會觸發檢查。離頁中斷觀察並釋放待辦項目。大型文件可能延後套用，尚未涵蓋所有動態樣式或 Shadow DOM。CSSOM 以 CSSMediaRule 暫代 CSSContainerRule，詳見 [Stylo 修補紀錄](vendor/stylo/WISP.md)。
- 本機固定視窗測試含 455 → 456 → 400 px、內層容器高度切換、名稱不符、純文字區塊及讀取 cssRules。舊版 573 × 801、1153 × 671 版面測試亦通過。GitHub 1673 × 983 的具名容器內容寬 1158 px，欄位與按鈕垂直中心皆為 371.5 px。[表單實測截圖](docs/design/phase-4.4a/github-form.png)
- 載入 `scripts/dev-env.ps1` 後，單獨設定 `WISP_TEST_CONTAINERS=1` 或 `WISP_TEST_LAYOUT43=1` 並執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。實站使用 `WISP_TEST_TOP=1` 和 `WISP_TEST_WIDE=1`，執行 `scripts/observer-site.ps1 -Site github -Profile release` 後檢查報告中的 `layout.signup`。

### Phase 4.4B：內嵌 SVG 的外部樣式與顏色
- Servo de9da00 將 SVG 子樹序列化成獨立圖片。GitHub 網格矩形和路徑屬性引用的 CSS 變數失去文件環境，導致底色變黑且描邊消失。擴充 `src/engine/svg_color.js`，在 HTML 文件中分批將可解析的顏色、外部填色、描邊寬度及靜態透明度寫到 SVG 呈現屬性。子元素改變後以暫時根屬性讓 Servo 更新快取。保留明確的色彩和 URL 參照。離頁停止觀察與排程。
- 此為可被頁面觀察到的 DOM 相容性處理。僅涵蓋部分色彩語法與狀態變更，未完整支援 CSS 動畫、外部 SVG 檔案和 Shadow DOM。尚未在其他實站驗證。GitHub 回報 ResizeObserver 通知未送達，未定位成因。
- [修正前](docs/design/phase-4.4b/before.png) 與 [修正後](docs/design/phase-4.4b/after.png) 均為 1673 × 983 網頁視窗。截圖自 (260, 620) 起取 200 × 200 像素，亮度低於 5% 的像素由 40000 降至 0。網格背景與線條分別為 #f2f5f3、#d2d9d4。表單依然橫排。
- 載入 `scripts/dev-env.ps1` 後，分別單獨設定 `WISP_TEST_SVG_PAINT=1`、`WISP_TEST_IMAGES=1` 執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。前者使用 `tests/phase44b.html` 驗證主題、類別、變數備援、透明度和黑色保留，後者驗證既有圖片、遮罩與字型。GitHub 測試的 `layout.svg` 記錄圖層樣式。

### Phase 4.4C：跨網站透明度與圖層合成
- 網頁相容性修正的最高原則是依通用標準行為處理。禁止依網站、專屬元件或私有資料欄位新增補丁。特定網站只用於診斷與回歸比對。既有站別例外應在通用方案驗證後移除。
- 內嵌 SVG 的呈現屬性 `fill-opacity`、`stroke-opacity`、`stop-opacity` 和子圖層 `opacity` 可解析簡單 var() 數字、百分比與備援值。限制六層變數，僅接受有限數值並限制在 0 到 1。沿用分幀排程及離頁清理，根層 CSS 透明度交由 WebRender。未處理 calc() 或完整動畫。
- `tests/phase44c.html` 使用八個色塊檢查主題切換後的填色、描邊、重疊群組、根層透明度、hidden、零透明度、巢狀合成及 HTML 對照。載入 scripts/dev-env.ps1 後設定 `WISP_TEST_COMPOSITE44=1`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。修正前零透明度色塊為黑色，修正後為白底，八組均通過。此測試未覆蓋漸層色標。
- 後續依序處理 4.4D 遮罩、漸層與裁切，4.4E 字型、Grid 和 Flex 排版，4.4F Web Components 與動態顯示狀態。4.4F 需追查屬性綁定及 hidden 寫入來源，保留作者有意隱藏的元素。實站診斷可用 `WISP_TEST_WIDE=1` 和 `WISP_TEST_TOP=1` 執行 `scripts/observer-site.ps1 -Site youtube-home -Profile release`。1673 × 983 下前六列皆有 SVG path，但圖示宿主有 hidden、display:none 且為 0 × 0，尚未確定觸發原因。

### Phase 4.4D：內嵌 SVG 遮罩、漸層與裁切
- 延伸 4.4C 的呈現屬性解析。fill、stroke、mask、clip-path 的 var() 可引用同一 SVG 中類型相符的線性或放射漸層、遮罩、裁切路徑。僅解析簡單本地片段 ID，不展開外部網址。此處理會改寫 DOM，未涵蓋跨 SVG 引用、一般 HTML 的 CSS 遮罩或完整動畫。
- 僅在效果定義子樹監聽幾何屬性、漸層色標位置及子節點增刪。每幀合併到同一 SVG 根節點更新序列化快取，離頁清空集合並中斷監聽。
- 載入 scripts/dev-env.ps1 後設定 `WISP_TEST_EFFECTS44=1`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。tests/phase44d.html 修正前八組中心像素有七組不符，修正後八組中心及四組可見邊緣均通過。輸出 target/effects44d.png。下一階段為 4.4E。

### Phase 4.4E：動態字型與 Grid、Flex 重新排版
- 在 servo_host.rs 啟用 Servo 原生 dom_fontface_enabled 和 layout_css_font_variations_enabled。網頁可用 FontFace 載入字型並加入 document.fonts，字型量測及排版交由 Servo。未改寫網站 CSS 或 Grid、Flex 演算法。
- tests/phase44e.html 使用既有 valid-001.woff2，檢查 font-variation-settings 計算值、woff2-variations 格式提示、載入狀態、字寬變化和兩種版面的剩餘寬度、間距、靠右及垂直置中。修正前缺少 FontFace 且字型軸設定未生效。修正後 953 × 751、573 × 801、1153 × 671 均通過。測試字型只驗證載入與排版，未比對可變字型各軸實際字形。
- 載入 scripts/dev-env.ps1 後單獨設定 `WISP_TEST_LAYOUT44=1`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。既有 WISP_TEST_LAYOUT43 和 WISP_TEST_IMAGES 回歸測試通過。下一階段為 4.4F，追查動態元件隱藏狀態。

### Phase 4.4F：動態元件與缺值判斷
- Servo de9da00 的 Document.webidl 尚未提供 HTMLAllCollection。實站追蹤顯示元件把 TrustedHTML 物件寫入 hidden。綁定程式以嚴格相等判斷區分缺值與 document.all；兩者同為 undefined 時，缺值誤入物件替代流程。移除臨時追蹤，正式版不改寫 hidden、元件原型或網站的安全檢查。
- visibility.js 僅在缺少 all 的頂層 HTTP、HTTPS 或 data HTML 文件上定義可刪除、不可列舉的 NaN 值，供布林與嚴格缺值判斷使用。已移除原有 YouTube 搜尋結果、迷你側欄的強制顯示、事件監聽、重試計時器及站別排程。交集觀察依 ResizeObserver 與文件載入狀態決定啟動時機。
- 此暫時方案無法模擬 [HTMLAllCollection](https://html.spec.whatwg.org/multipage/common-dom-interfaces.html#the-htmlallcollection-interface)。typeof 為 number、與 null 鬆散比較為假、與自身嚴格比較也為假，不具集合查詢或呼叫能力。依賴這些特性的舊站可能誤判。後續應優先由 Servo 與 SpiderMonkey 原生實作取代。
- 執行 `node tests/guide_icons.cjs` 檢查適用範圍與既有屬性保留。載入 scripts/dev-env.ps1，設定 `WISP_TEST_COMPONENTS44=1` 並執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。tests/phase44f.html 涵蓋自訂元件升級、重新連線、隱藏控制及交集觀察。實站使用 WISP_TEST_TOP=1 搭配 scripts/observer-site.ps1 的 youtube-home 和 youtube 模式，寬版再設 WISP_TEST_WIDE=1。

### Phase 4.4G：採用 Servo 原生交集與尺寸觀察器
- 正式版在 Servo 啟用 dom_intersection_observer_enabled，使用內建 ResizeObserver。取消注入舊的站別尺寸觀察器與 GitHub 首頁強制透明度樣式。先前的交集觀察器移至 tests/observer_fallback.js，僅供測試版設定 WISP_TEST_FALLBACK=1 時比對。正常模式不再為交集檢測注入捲動監聽器、DOM 觀察器或逐幀讀取元素座標的程式。Servo de9da00 尚未完整支援 trackVisibility。
- media_containers.js 在尺寸回呼中只記錄最後一次量測，於下一幀樣式讀取完成後寫入，跳過已斷開或切換觀察軸的項目。離頁取消排程並清空量測。GitHub 首頁在沒有站別樣式下標題可見。改動前兩種交集模式皆有 ResizeObserver 未送達警告，改動後短測未重現。原生交集模式曾在關閉時停滯，本次 15 秒 GitHub 測試可完成關閉，仍需長時間使用觀察。
- 測試方式為執行 node tests/media_containers.cjs 和 node tests/guide_icons.cjs，載入 scripts/dev-env.ps1 後分別設定 WISP_TEST_OBSERVER、WISP_TEST_COMPONENTS44 或 WISP_TEST_CONTAINERS 為 1，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。scripts/observer-site.ps1 預設與 -Observer 現在都採原生交集觀察，-Baseline 仍停用 Wisp 相容腳本與原生交集觀察。
- [鎖定版 Servo Document.webidl](https://github.com/servo/servo/blob/de9da00dea77dee45444a07f1091dc27a291379a/components/script_bindings/webidls/Document.webidl) 未提供 HTMLAllCollection。4.4F 的限制仍適用，追蹤 [Servo #7396](https://github.com/servo/servo/issues/7396)。保留延遲載入的動畫相容腳本，因鎖定版原生 Animation 尚缺少播放、暫停及取消等方法。

### Phase 4.5A：SVG 視窗比例與對齊
- 透過 [servo-net 本機修補](vendor/servo-net/WISP.md) 在圖片快取點陣化時依 viewBox 與 preserveAspectRatio 重算縮放及位移。保留 meet、slice、none 和對齊設定，不修改 DOM、網站 CSS 或排版框。無有效 viewBox 或根元素帶 transform 屬性時沿用原行為。
- 載入 scripts/dev-env.ps1，設定 WISP_TEST_ASPECT45=1 並執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。tests/phase45a.html 比對八組排版框與著色範圍。修正前五組範圍不符，修正後八組皆通過。WISP_TEST_EFFECTS44 遮罩與漸層回歸通過。
- 實站測試設定 WISP_TEST_TOP=1、WISP_TEST_WIDE=1、WISP_TEST_SEARCH_QUERY=123，執行 `scripts/observer-site.ps1 -Site youtube -Profile release`。1673 × 983 網頁視窗下，認證圖示的 24 × 24 viewBox 在 12 × 24 排版框內維持正圓。[實測截圖](docs/design/phase-4.5a/badge.png)
- 後續依序處理 4.5B CSS 遮罩重複排列與尺寸、4.5C 背景圖定位、4.5D 小尺寸與 DPI、4.5E 跨站視覺回歸與效能。

### Phase 4.5B：CSS 遮罩排列與多邊形裁切
- [Stylo](vendor/stylo/WISP.md) 支援單層內嵌 PNG 的純色背景遮罩，沿用背景平鋪處理尺寸、位置和重複排列。僅接受至多 32768 字元且每軸不超過 512 像素的 base64 PNG。未涵蓋外部圖檔、多層合成或整棵子樹遮罩。
- Google 公開地標頁的可見星等使用 clip-path: polygon() 裁切純色與漸層。原有 Servo 解析座標後略過繪製裁切。由 [servo-layout](vendor/servo-layout/WISP.md) 將幾何資料交給既有圖片快取及 WebRender 裁切鏈，點擊判斷沿用相同座標與填充規則。最多 512 點、參照框每軸 1024 CSS px。未實作 path()。正式程式不檢查網站、類名或星形圖案。
- 載入 scripts/dev-env.ps1，單獨設定 WISP_TEST_MASK45=1 執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。測試平鋪、偏移、部分填色、無遮罩、兩種多邊形填充與中空點擊。實站設定 WISP_TEST_TOP=1、WISP_TEST_WIDE=1，執行 `scripts/observer-site.ps1 -Site ratings -Profile release`。臺北市立動物園搜尋結果同位置截圖見[修正前](docs/design/phase-4.5b/before.png)與[修正後](docs/design/phase-4.5b/after.png)。

### Phase 4.5C：背景圖比例與定位
- 依 [CSS Backgrounds §3.9](https://www.w3.org/TR/css-backgrounds-3/#background-size)，在 servo-layout 先完成兩軸平鋪尺寸計算，再解析定位。單軸 round 且另一軸為 auto 時依圖片原始比例換算。雙軸 round 各自排滿，保留明確指定的另一軸尺寸。
- 載入 scripts/dev-env.ps1，單獨設定 WISP_TEST_SPRITE45=1 執行 `cargo test --release --locked --offline --bin wisp render_scroll_resize -- --ignored --nocapture`。tests/phase45c.html 使用 PNG 圖集與非正方形 SVG，涵蓋負偏移、百分比、裁切和縮放。原有案例 6 個取樣點偏差，修正並加入 SVG 後共 14 組、29 點通過。PNG 對照見[修正前](docs/design/phase-4.5c/before.png)與[修正後](docs/design/phase-4.5c/after.png)。跨站回歸留待 4.5E。

### Phase 4.5D：小型 SVG 與 DPI
- servo-layout 將 CSS 尺寸乘上裝置縮放後取最接近的整數像素，正尺寸最少 1 px。套用於 img、內嵌 SVG、背景和邊框圖的向量光柵化。保留 CSS 尺寸、點擊區與原有圖片快取。
- 載入 scripts/dev-env.ps1，單獨設定 WISP_TEST_DPI45=1 執行 `cargo test --release --offline --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。tests/phase45d.html 在同一個 Servo 視圖切換 100%、125%、150%、200%，確認 devicePixelRatio 和三種 SVG 的中心色界。修正前 12 組均混色，修正後全數通過。125% 時 7.85 CSS px 對應 9.8125 裝置像素，原先取 9，現在取 10。交界兩側由 #b92369、#4623dc 恢復為 #ff0000、#0000ff。

### Phase 4.5E：跨站視覺回歸與效能基準
- 執行 `./scripts/regression-45e.ps1`。每頁啟動獨立 Release 測試程序，預設純 Servo 相容模式，無腳本捲動。測試記錄在 target/*-compat-release.json、同名 PNG 及 *-before-release-trace.log。僅測試工具辨識網站。
- 本次視窗內頁 1673 × 983，每頁各一次。FCP 與 load 由當前文件的效能時鐘計算，未含程式啟動或前一頁重新導向。延遲為探針啟動後前約 8 秒內，50 ms 計時器最晚觸發的偏差。RSS 是啟動約 15 秒、診斷與截圖前的程序工作集，未量測 GPU 專用記憶體。

| 頁面與截圖 | FCP (ms) | load (ms) | 最大延遲 (ms) | RSS (MiB) | 視覺檢查 |
|---|---:|---:|---:|---:|---|
| [GitHub](docs/design/phase-4.5e/github-compat-release.png) | 676 | 1757 | 336 | 1228.86 | 表單同列、下方網格可見 |
| [YouTube 搜尋 123](docs/design/phase-4.5e/youtube-compat-release.png) | 1087 | 1913 | 484 | 679.79 | 圓形認證、3 張可見縮圖已解碼 |
| [YouTube 首頁](docs/design/phase-4.5e/youtube-home-compat-release.png) | 1094 | 1694 | 487 | 558.98 | 側欄圖示與文字均可見 |
| [Google 臺北市立動物園](docs/design/phase-4.5e/ratings-compat-release.png) | 320 | 1420 | 172 | 453.50 | 4.6 星含部分填色，[左上圖示](docs/design/phase-4.5e/ratings-corner.png)仍疑似裁切 |

- 待追蹤 GitHub 首頁動畫與影片的工作集、YouTube 計時器延遲及 Google 圖示的裁切來源。單次採樣不足以判斷洩漏或改版前後的效能差異。

### Phase 4.6A：記憶體分布與分頁生命週期
- 在新的 PowerShell 工作階段載入 `. .\scripts\dev-env.ps1`，設定 `$env:WISP_TEST_MEMORY46='1'`，執行 `cargo test --release --locked --offline --bin wisp render_scroll_resize -- --ignored --nocapture`。改用 `$env:WISP_TEST_MEMORY46='startup'` 與 `$env:WISP_TEST_SITE='github'` 可檢查 4.5E 的單頁啟動情境。這些量測僅在測試程序中執行。
- 同一程序在空白頁外另開 GitHub，第一輪先導向空白頁再關閉，第二輪直接關閉。兩輪都回到原始分頁且僅剩一個活躍 WebView。以下為 1673 × 983 的單次實驗，單位 MiB。兩輪在第 15 秒皆為 HeadParsed，未完成載入。

| 樣本 | RSS | 私有提交 | JS 含 DOM | 圖片快取 | WebRender | 控制代碼 | 執行緒 |
|---|---:|---:|---:|---:|---:|---:|---:|
| 空白頁 | 205.5 | 355.7 | 6.0 | <0.01 | <0.01 | 1944 | 100 |
| 第一輪 5 秒 | 548.5 | 685.5 | 124.3 | 17.8 | 41.9 | 2464 | 147 |
| 第一輪 15 秒 | 548.9 | 685.4 | 125.8 | 17.8 | 41.9 | 2463 | 146 |
| 導向空白頁後 3 秒 | 550.4 | 679.4 | 138.4 | 17.8 | 41.9 | 2468 | 147 |
| 第一輪關閉後 5 秒 | 336.0 | 436.7 | 6.0 | <0.01 | <0.01 | 2365 | 132 |
| 第二輪 5 秒 | 580.0 | 718.0 | 124.1 | 17.8 | 41.9 | 2379 | 133 |
| 第二輪 15 秒 | 580.1 | 717.7 | 125.6 | 17.8 | 41.9 | 2333 | 126 |
| 第二輪關閉後 5 秒 | 365.1 | 459.3 | 6.0 | <0.01 | <0.01 | 2306 | 123 |
| 第二輪關閉後 17 秒 | 365.1 | 460.2 | 6.0 | <0.01 | <0.01 | 2304 | 123 |

- Windows 程序計數先於 Servo 記憶體報告。報告依路徑分組，DOM 包含在 JS、繪製清單包含在 WebRender，不能相加推算 RSS。未涵蓋所有原生配置和 GPU 記憶體。關頁後已追蹤的三組數值回落，但私有提交仍高出基準 104.5 MiB，來源未定。兩輪不足以判定持續洩漏。

#### 4.6A 單頁啟動對照
- 固定 1673 × 983 重測。GitHub 載入完成，第 15 秒有兩個影片元素 readyState=4，其中一個播放至 11 秒。RSS 1380.7 MiB，私有提交 1679.9 MiB。關閉後保留一張空白頁，5 秒為 772.2 / 933.6 MiB，17 秒為 677.4 / 815.8 MiB。JS 由 165.2 降至 6.0 MiB，WebRender 由 89.1 降至不足 0.01 MiB。影片活動與高用量同時出現，仍需同頁控制變因實驗才能分離影音成本。
- 測試使用 SDK，出現 GStreamer 外部掃描器、giolibproxy.dll 與 gstpython.dll 載入警告。影片仍有播放進度。這些警告與 Release 同目錄部署的外掛須分別驗證。

### Phase 4.6A-1：影音解碼、緩衝池與關頁對照
- 執行 `.\scripts\media-memory.ps1`，以兩個獨立 Release 測試程序載入同一公開首頁。control 在測試委派中取消所有 Video 類別的請求，play 保留原始請求。正式版沒有攔截。使用 `-ReportOnly` 可離線核對 target/media46-{control,play}.{log,gst}。依 GstPlay 名稱與緩衝池位址核對建立及最終釋放次數，包含位址重用。
- GitHub 首頁各一次，兩組皆載入完成，視口 1673 × 983。第 15 秒對照組兩個影片都未載入，播放組兩個皆 readyState 4，其中一個播放至 14 秒。下表每格為工作集 / 私有提交，單位 MiB。

| 樣本 | 取消影片 | 正常播放 | 差額 |
|---|---:|---:|---:|
| 開啟 15 秒 | 607.4 / 733.9 | 1155.9 / 1534.9 | 548.5 / 801.0 |
| 關閉後約 5 秒 | 408.0 / 509.3 | 590.6 / 814.8 | 182.6 / 305.5 |
| 關閉後約 17 秒 | 407.8 / 509.0 | 522.6 / 714.2 | 114.8 / 205.2 |

- 兩組各釋放 2/2 個播放器。播放組釋放 9/9 個可追蹤緩衝池，對照組未建立池。3840 × 2070 的轉換池設定每幀 31,795,200 bytes，不能從設定推算總駐留量。關頁後兩組的 JS、WebRender 和圖片快取報告相同。此次差異涵蓋頁面對影片狀態的反應及整條播放管線，無法單獨歸因於解碼器。4.6A-2 追查仍有差異的原生配置與快取，保留既有播放器生命週期。

### Phase 4.6A-2：Windows 原生配置與快取回收
- 執行 `.\scripts\media-memory.ps1 -Repeat`，用 `-Repeat -ReportOnly` 離線核對 target/native46-{control,play}.{log,gst}。兩組各以同一程序開關 GitHub 三輪，單輪開啟 15 秒。第一輪直接啟動，後兩輪保留空白分頁。關頁後均只剩一張空白頁，視口 1673 × 983。下列均為 MiB。

| 工作集 | 取消影片 | 正常播放第一組 | 正常播放重測 |
|---|---:|---:|---:|
| 第一輪關閉後 5 秒 | 351.8 | 666.7 | 602.9 |
| 第二輪關閉後 5 秒 | 376.9 | 737.0 | 619.2 |
| 第三輪關閉後 5 秒 | 381.1 | 723.9 | 672.0 |
| 第三輪關閉後 17 秒 | 380.8 | 620.9 | 564.0 |

- 兩次播放各釋放 6/6 個播放器、27/27 個緩衝池。最後的 HTTP 快取各約 18.2、21.0 MiB，對照組約 15.3 MiB。VirtualQuery 統計的已提交私有區域中，單段至少 4 MiB 的區域合計各為 487.8、428.6 MiB，對照組 259.2 MiB。這是虛擬記憶體區域大小，不能直接換算工作集或判斷配置擁有者。三輪不足以排除緩慢洩漏。
- 重測在全部採樣完成後，額外使用 [HeapOptimizeResources](https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsetinformation) 測試低碎片堆積回收。耗時 8.532 ms，工作集由 564.0 降至 545.5 MiB，私有提交由 753.9 降至 732.6 MiB。大區域仍為 428.6 MiB。保留測試用途，正式版不強制回收、不清除 HTTP 快取。後續需用原生配置堆疊區分圖形、媒體與配置器保留量。

### Phase 4.6A-3：隔離相容腳本與 Observer 成本
- 測試版基準組停用四個相容腳本，仍保留原生 IntersectionObserver 和 ResizeObserver。只有 fallback 組改用舊版 IntersectionObserver 腳本。observer-site.ps1 的 -Native（舊名 -Observer）與預設組均為原生，對照時使用 -Fallback。舊版 -Baseline 亦會關閉原生 IntersectionObserver，歷史數據不宜直接比較。
- 執行 `.\scripts\script-cost.ps1`，每組獨立程序。full 啟用四個腳本，svg、containers、animations、visibility 各只停用同名功能。baseline 和 fallback 如上。可用 -Site 指定其他 4.5E 測試頁。第二、三輪執行 `.\scripts\script-cost.ps1 -Modes full,baseline -StartRound 2 -Rounds 2`，偶數輪逆序。加 -ReportOnly 可讀取既有紀錄。約 15 秒取 RSS，截圖後再取 Servo 圖片快取。Content 檢查代表性內容，無法涵蓋整頁像素差異。
- YouTube 首頁 1673 × 983，[11 組結果](docs/design/phase-4.6a-3/results.csv)。[首輪側欄截圖](docs/design/phase-4.6a-3/guide.png) 由左至右為 animations、baseline、containers、fallback、full、svg、visibility。單獨停用 visibility.js 及三輪 baseline 的側欄均缺圖，首列圖示容器為 display:none，SVG 由 24 × 24 縮為 0 × 0，仍有 path 節點。保留現行相容處理，document.all 的 NaN 模擬仍有限制。
- full 三輪的 load 為 8348、1803、1715 ms，最大計時器延遲為 6223、475、454 ms。baseline 分別為 1841、1702、1745 ms 及 543、483、466 ms。首次長延遲未重現。基準組畫面不等價，仍有接近半秒的計時器延遲。單腳本組各一次，尚不能歸因或判定應移除某個腳本。

### Phase 4.6A-4：實機 GPU 與影音管線
- 以 `.\scripts\media-memory.ps1 -Gpu` 比對播放與取消影片兩組。使用 `-Gpu -ReportOnly` 讀取 target/gpu46-* 本機紀錄。GPU 型號取自視窗建立後的當前 OpenGL 上下文。依 PID 過濾 Windows GPU 計數器，以 LUID 對應裝置。取樣只保留非零整數百分比，可能漏掉短暫活動。GStreamer 讀取解碼輸出及 appsink 實際協商格式。
- 記憶體區域比對採配置基址、區域起點、大小及保護屬性。符合四個條件仍可能是位址重用，不能藉此認定配置擁有者。若有 Windows 系統追蹤權限，可選用 `.\scripts\media-memory.ps1 -Gpu -Modes play -TraceAllocations` 產生系統範圍的 VirtualAllocation ETL，依同名 .pid 篩選，再配對該次編譯的 PDB 分析。ETL 與原始紀錄僅供本機分析。

- 本機 GitHub 兩組視口 1673 × 983。主視窗為 NVIDIA GeForce RTX 4060，OpenGL 3.2.0 NVIDIA 596.49。播放組有 11 個非零 VideoDecode 樣本，最高 7%，對照組無非零樣本。d3d11av1dec 輸出 3840 × 2070 NV12，d3d12h265dec 輸出 2560 × 1726 NV12，兩個 appsink 收到 3840 × 2070 和 2561 × 1726 BGRA。此結果未證實零複製或所有編碼皆由硬體解碼。
- 播放組和對照組在第 15 秒的 RSS 分別為 1215.8 和 563.7 MiB，關頁後第 17 秒為 519.6 和 350.4 MiB。播放組釋放 2/2 播放器與 9/9 緩衝池。關頁後單段至少 4 MiB 的私有提交中，PAGE_READWRITE | PAGE_WRITECOMBINE 分別占 280.4 和 132.7 MiB，普通 PAGE_READWRITE 為 164.7 和 105.0 MiB。此分類不能直接換算 RSS。WPR 回報 0x80070005，實際配置呼叫堆疊仍待確認。先前測試另有一次視窗最小化和一次釋放後逾時，皆未納入。

### Phase 4.6A-5：Windows 影音執行庫與外掛部署
- [GstPlay 原始碼](vendor/gstplay/WISP.md) 更新至 1.28.10，保留 Wisp 的 AV1、佇列與停止流程調整。其餘 Windows MSVC 核心和外掛仍為 1.28.9，尚未涵蓋 [1.28.10 安全更新](https://gstreamer.freedesktop.org/releases/1.28/)。待[官方 Windows 套件](https://gstreamer.freedesktop.org/download/)提供新版後，用獨立 SDK 重測再切換。
- 在專案根目錄執行 `. .\scripts\dev-env.ps1` 會依 [外掛清單](scripts/gst-plugins.txt) 部署到 target/release，可加 `-RuntimeDir "$PWD\target\gst46-stage"` 隔離測試。舊版多餘的 gst*.dll 移至 target/plugins-backup-*。外掛從 271 個降至 81 個，128.27 → 21.27 MiB。保留 bin 下動態依賴，不計入上述數字。自訂 GST_PLUGIN_PATH 仍可額外載入外掛。
- Windows MSVC 執行檔嵌入 UTF-8 manifest，解決本機中文路徑組合掃描命令失敗。清空開發環境 PATH、使用全新登錄快取啟動 `target\release\wisp.exe about:blank`，外部掃描器正常，8 秒工作集 194.89 MiB，單次結果不推算節省量。
- `cargo test --release --locked --bin wisp --no-run` 後將輸出的測試 exe 複製到隔離目錄並命名 media-test.exe。執行 `python scripts/media-test.py --runtime-test target/gst46-stage/media-test.exe --format mp4`，再換成 webm。合成影片使用開發 SDK，播放子程序僅使用部署的執行庫與系統 PATH。1080p H.264/AAC 與 VP8/Vorbis 各五輪，釋放 10/10 播放器。未涵蓋所有串流、字幕或 WebRTC 情境。

### Phase 4.6A-6：縮短影音影格來源緩衝區持有時間
- [servo-media-player](vendor/servo-media-player/WISP.md) 的 Raw 影格在取得獨立像素後即釋放自身對來源的引用。Texture 和 OESTexture 保留來源至最後一份複本釋放。Windows 仍需將 BGRA 複製到 Vec，未實作 GPU 零複製。三項生命週期單元測試通過。
- 依 4.6A-5 的隔離測試流程，MP4 加上 `--trace-pools`。可用 `python scripts/media_pools.py target/media-test/mp4-blank-play.log` 重讀。追蹤同一 appsink0 開始處理下一幀到上一幀指標回到 BGRA 池的間隔，僅統計能配對的紀錄。這不是端到端顯示延遲。
- 本機 1080p H.264/AAC，舊版中位數 1.785 ms（200 筆），新版兩次均為 0.017 ms（200、201 筆）。每次五個播放器均釋放，BGRA 配置事件皆為 10 次，每個緩衝區 8,294,400 bytes。播放 RSS 舊版 493.41 MiB、新版 567.24 和 494.05 MiB，未證實整體記憶體或幀率改善。另有一次舊版在五個播放器釋放後退出逾時，未列入比較。

### Phase 4.6A-7：Windows D3D11 與 WGL 紋理共享可行性
- [Servo de9da00 的 GStreamer 後端](https://github.com/servo/servo/blob/de9da00dea77dee45444a07f1091dc27a291379a/components/media/backends/gstreamer/render.rs) 在 Windows 選用 RenderDummy，無 GL sink。[播放器介面](vendor/servo-media-player/context.rs) 僅能表示 EGL、GLX 或 Unknown。單獨開啟 media_glvideo_enabled 無法提供 WGL 影格。正式版仍沿用 4.6A-6 的 BGRA 路徑。
- Windows MSVC 在專案根目錄執行 `. .\scripts\dev-env.ps1` 後執行 `python scripts/video-interop.py`。腳本使用 SDK 產生本機紅藍 H.264 測片，啟用 video-interop-test，為部署外掛預建獨立快取。未預建時曾在空白頁完成載入後回報找不到 d3d11testsrc。測試需要支援 [WGL_NV_DX_interop2](https://registry.khronos.org/OpenGL/extensions/NV/WGL_NV_DX_interop2.txt) 的驅動與 D3D11 H.264 硬解。
- [測試](tests/video_interop.c) 在既有 surfman 上下文取用 GStreamer 的 D3D11 紋理。合成 NV12 與 1920 × 1080 H.264 硬解 NV12 均經 d3d11convert 轉成 64 × 64 BGRA，直接註冊到 WGL。測試只在鎖定期間讀回像素驗色，解除鎖定並取消註冊後才釋放 sample。RTX 4060、驅動 596.49、OpenGL 3.2 上四張各 4096/4096 像素通過。硬解紅、藍 RGBA 分別為 (255,0,0,255)、(1,0,255,255)。
- 以上驗證單張紋理可共享。尚未接入 Servo 的 WebRender 外部圖片生命週期，未量測連續播放效能。正式整合前須驗證不同顯示卡的配對、播放執行緒到繪製執行緒的同步、關頁及裝置遺失時的回收與 BGRA 回退。D3D12、其他驅動和影片格式仍待測試。

### Phase 4.6A-8：連續影格與 Servo 外部圖片介面
- 使用 4.6A-7 的 `python scripts/video-interop.py`。測試將交替紅藍畫面編成一條 1080p H.264 串流。[測試接頭](src/engine/video_interop.rs) 使用獨立的 Servo WebRenderExternalImageHandlers 和 Media ID，直接呼叫 WebRender 的 lock / unlock，並在現有 surfman 上下文檢驗每幀縮放後的 64 × 64 像素。未替換正在顯示網頁的 Painter，也未啟用正式版 HTML video GPU 路徑。
- appsink 與跨執行緒通道各限一幀。接收端在鎖定前發布影格。繪製執行緒保留 sample 至解除 WGL 鎖定及取消註冊。匯入及釋放時使用 GStreamer 裝置鎖與解碼器同步。銷毀處理器時清除未解鎖紋理、移除 ID，斷開通道、停止管線並等待取樣執行緒結束。
- 早期拼接測片曾發生程序崩潰，改連續編碼後仍曾逾時。加入裝置同步後，在 RTX 4060 連續六輪完成，每輪含軟解 BGRA、硬解強制 BGRA 上傳、硬解直接共享各 32 幀，另在第 5 幀持鎖銷毀處理器。共 606 幀通過。測試使用不限速的合成短片，未量測真實網頁的效能、長時間穩定性或裝置遺失。驅動若在清理時拒絕解鎖，測試程序會中止，避免回收仍被使用的資源。
- 正式串接前仍需驗證 Servo 自有 Painter 的外部圖片註冊、重繪、頁面跳轉和關頁，以及裝置失效時的安全回退。保留預設 BGRA 路徑。

### Phase 4.6A-9：HTML5 影音與實際 Painter 串接（隔離實驗）
- [建置與測試方式](vendor/video49/WISP.md)。使用 `scripts/servo-video.py` 將四個套件的變更套用至 target/video49，沿用原有 Servo 版本、單一 surfman 上下文及實際網頁 Painter。實驗執行檔是視窗測試程式，日常使用的 target/release/wisp.exe 維持 4.6A-6 播放路徑。
- HTML 媒體影格以外部圖片 ID 發布最新 D3D11 BGRA sample，WebRender 鎖定時保留引用，最後一次解鎖後解除註冊。變更尺寸或重設播放器時撤銷舊 ID。匯入失敗時依實際列距上傳 BGRA。此驗證僅涵蓋最後一段紋理傳遞，未證實解碼至顯示全程零複製。
- RTX 4060 本機 HTTP 頁面，1080p、30 fps，逐組驗證影片像素、背景暫停、恢復、休眠及四次播放中關頁。下表為各一輪成功紀錄，鎖定次數包含重繪，不能視為影片幀數。強制上傳初測曾有一次畫面取樣 0/12，重跑通過。後續改為分別記錄兩張截圖的視口，增加紅色頂邊方向驗證。實驗建置將上游 servo-script 視為本機套件，仍有 50 項未使用程式碼等警告。

| 路徑 | 原生鎖定 / 全部鎖定 | 播放 RSS（MiB） | 第四次關頁 RSS（MiB） |
| --- | ---: | ---: | ---: |
| MP4 共享 | 265 / 265 | 462.87 | 514.05 |
| WebM 共享 | 253 / 253 | 411.00 | 351.83 |
| MP4 強制上傳 | 0 / 264 | 421.46 | 445.83 |
| MP4 第 13 次匯入起模擬失敗 | 12 / 265 | 420.88 | 444.97 |

- 四組共 20 個播放器完成釋放，1,047 次鎖定皆配對解鎖。MP4 共享組連續關頁的 RSS 為 476.45、494.59、508.62、514.05 MiB。未證實記憶體節省，需追蹤長時間回收、GPU 驅動快取和裝置遺失。測試未涵蓋公開串流網站及實際硬體斷線。

### Phase 4.6A-10：關頁回收與失效保護（原始碼及離線驗證）
- **交付方式**：依使用者要求，達到可日用程度前暫停編譯及打包新的 Windows 執行檔。此階段只重用 4.6A-9 既有測試程式作基準。後續優先使用既有紀錄、離線測試及不產生執行檔的檢查。
- 4.6A-9 既有版本的 1080p MP4 對照，開啟外掛緩衝池追蹤。共享組第 1～4 次關頁 RSS 為 410.19、434.34、435.07、455.09 MiB，強制上傳組為 432.64、452.54、449.65、456.84 MiB。兩組分別完成 255、256 次配對解鎖，各 5 個播放器釋放。每組可追蹤池建立與釋放各 30 個，峰值為 5。每次播放器釋放時仍有 1 個池，下一次開播前及測試結束後皆為 0。當前資料無法判定 RSS 增長來源，也不能排除其他原生資源未回收。
- 實驗程式加入 D3D11 移除狀態檢查。已失效的裝置不再匯入或映射。若僅 WGL 匯入失敗，該串流後續沿用 BGRA 上傳，重設或更換尺寸後重試。仍未實作真正裝置移除後的解碼器重建。
- 擴充測試支援 1～100 次開關頁、最後關頁後 5、15、30 秒取樣及單次匯入失敗模擬。詳見 [實驗說明](vendor/video49/WISP.md)。離線測試涵蓋記憶體序列、回退事件及緩衝池位址重用。新增 Rust 與 C 行為尚未實機驗證。

GPU 緩衝池 RSS 歸因、長時間播放及裝置移除復原延至後期。日用驗收前以原始碼、離線測試和 cargo check 為主，不產出新版 wisp.exe。

### Phase 4.6B：圖片縮放與鋸齒
- 網站圖示以預乘透明度等比縮放，置中補透明邊。Servo 替換元素中的 SVG 在自動取樣且兩軸均為 1～24 裝置像素時，以雙倍解析度光柵化。單張紋理最多 48 × 48，像素風格、點陣原圖與 CSS 排版尺寸維持原狀。需實測細線清晰度及紋理成本。
- 測試報告 `layout.imageScale` 取前 64 張圖片中的可見候選，記錄固有尺寸、裝置尺寸、載入狀態及 CSS 取樣。SVG 來源以副檔名或資料 URI 推估，不能單憑尺寸判定破圖。

### Phase 4.6C：表單焦點與輸入
- 輸入法狀態同時記錄 WebView 和控制項 ID。只對焦點所在頁面轉送輸入法事件與定位候選字窗。保留 Windows 組字結束後的焦點。待重測連續驗證碼、中文組字、分割頁面、網址列及視窗切換。

### Phase 4.6D：跨站載入與相容性
- 容器查詢按祖先節點分批處理。連續縮放觸發限流時合併更新，停止後補寫最後尺寸，離頁取消計時器並清除參照。離線測試 `node tests/container_settle.cjs`。實站載入、CPU 與版面仍待對照。

### Phase 5：網路層 `adblock-rust` 攔截與相容性強化
- 已接入 adblock 0.13.7（MPL-2.0）網路規則。執行 `.\scripts\update-easylist.ps1` 後重啟以載入 %LOCALAPPDATA%\Wisp\easylist.txt。下載通過大小、標頭、規則數檢查後才替換，保留 easylist.previous。兩份均不可用時放行。清單由 [The EasyList authors](https://easylist.to/pages/licence.html) 提供，獨立下載，不隨程式散布。
- 設定中心保留總開關，允許個別主機至程式結束。僅處理有關聯 Servo WebView 的 HTTP(S) 子資源，優先採用請求來源，缺少時用頁面網址。未做外觀過濾或原生視圖攔截。可用 WISP_USER_AGENT 指定桌面 UA，WISP_USER_SCRIPT 指定可信的本機腳本絕對路徑（最多 1 MiB，適用所有 Servo 頁面）。預設不覆寫 UA 或載入自訂腳本。
- **目標：** 載入 EasyList 規則庫於請求發出前阻擋廣告與追蹤腳本；提供主流桌面瀏覽器 User-Agent 偽裝與可選 UserScript 注入機制以確保大型網站相容性。
- **驗收標準：** 瀏覽新聞與影音網站時自動過濾廣告請求，記憶體與載入速度明顯優化。
- **Brave 開源引擎整合計畫：** 採用 [Brave adblock-rust](https://github.com/brave/adblock-rust)，在實作時確認版本、授權、規則格式與 Servo 請求攔截 API，將相容的版本鎖定於專案依賴。
- 將規則解析和匹配封裝於網路攔截模組，依請求網址、來源網域、資源類型及第三方關係判斷，支援規則例外。Servo 繼續負責一般網頁渲染，DRM 網域仍由既有路由規劃處理。
- 規劃可更新的過濾清單、使用者開關與網站例外，更新失敗時保留上一次可用規則。外觀過濾與系統 WebView 的攔截能力另行評估，依實際 API 支援情況實作並標示限制。
- 以本地測試規則驗證阻擋、例外與請求分類，再比較啟用前後的跨站相容性、載入時間及記憶體用量。避免承諾所有網站的廣告皆能被攔截。

### Phase 6：混合 DRM 網域路由器（`wry` 按需掛載與卸載）
- 已接入 Windows wry 0.58.2。設定中心可關閉自動切換，開啟時僅接受清單主機及其子網域的標準 HTTPS 連線，不接受帳密網址。網址列、新分頁及前景主文件 GET 可進入原生模式。子框架和 POST 不跨引擎重送。原生視圖拒絕彈窗，跨站登入與重新導向仍需實測。
- 原生控制器只由前景頁持有，離站回呼先拒絕導覽，再由事件迴圈核對掛載序號並釋放控制器。切頁或關頁也釋放，切回時依網址重載，播放可能中斷。保留隱藏的 Servo 返回視圖。兩引擎不共用 Cookie 或上一頁紀錄。原生初始化失敗時本次工作階段回退 Servo。
- 待驗收項目包括實際授權播放、登入、縮放、返回導航、彈窗、釋放後 WebView2 行程及 RSS。Rust 釋放控制器無法保證作業系統同步結束所有共用行程。
- **目標：** 實作 `engine/router.rs` 與 `engine/drm_host.rs`，內建預設 DRM 網域清單（`netflix.com`、`disneyplus.com`、`primevideo.com`、`open.spotify.com`、`tv.apple.com` 等，並支援使用者於 UI 手動切換）。導航進入 DRM 網域時無縫切換為 `TabEngineBackend::NativeDrm` 並將 `wry` 子視圖對齊內容區；一旦離開 DRM 網域或關閉分頁，立即 `drop` 該 `wry::WebView` 實例並切回 Servo。
- **驗收標準：** 可正常登入並播放 Netflix / Disney+ 串流影片，關閉該分頁後系統工作管理員中的相關 WebView 子行程立即終止回收。

---

### Phase 7：日常使用功能

#### 7A 下載管理（已實作，待實機驗收）
- Servo 頁面右鍵選擇下載連結或圖片。主選單及 Ctrl+J 開啟 egui 下載管理，可查看進度、取消及複製完成路徑。最多同時四筆，本次工作階段保留最近 50 筆。關閉面板或切換分頁不取消下載。
- Phase 11D 起由頁面本身的導覽請求下載，沿用登入狀態，串流寫入系統下載資料夾中的暫存檔。重名加序號，不自動開檔，並寫入網際網路來源標記。只有 DRM 視圖仍使用獨立連線。細節見 [11D 紀錄](docs/phase-11d.md)。

#### 7B 登入狀態保存與網站資料清除（已實作，待實機驗收）
- Windows 一般分頁共用 `%LOCALAPPDATA%\Wisp\Servo`，同一資料夾只允許一個 Wisp 執行個體寫入。Servo 管理 localStorage 等網站資料。sessionStorage 與工作階段 Cookie 不跨啟動保留。HTTP 驗證快取僅留記憶體。
- 正常關閉及手動清除 Cookie 時，使用 Windows DPAPI 保護目前帳戶下的持久 Cookie，透過暫存檔替換 `cookies.v1.dpapi`。只保留未過期項目。此保護只涵蓋 Cookie 檔。異常中止可能遺失上次保存後的登入或登出變更。
- 設定中心的「網站資料」可搜尋 Servo 回報的網站，確認後逐站或全部清除 Cookie、localStorage 與 sessionStorage。已開啟的頁面仍可寫回。清除範圍不含 IndexedDB、DRM WebView、歷史及書籤。
- 後期以 `profile_roundtrip_7b` 在獨立暫存資料夾分三次啟動測試，檢查 Cookie 期限、HttpOnly、保存及刪除。另需驗證實站登入、Web Storage 清除與異常中止。此階段只做型別檢查。

#### 7C 密碼管理與系統認證儲存
- Windows 版從「設定中心 → 密碼管理」手動新增、取代、複製或刪除目前網站的帳密。限載入完成的單一 Servo HTTPS 頁面，依標準化來源分隔，每個來源一組帳密。分割視圖、DRM、HTTP 和含帳密的網址均不開放。失焦或關閉面板時清除編輯狀態。
- 使用 Windows 認證管理員，通用認證以 `Wisp:v1:` 加來源為索引，保存於目前 Windows 帳戶。清除網站資料與清除帳密為兩個獨立操作。未實作表單自動擷取、自動填入或跨裝置同步。
- 複製密碼會寫入系統剪貼簿並要求 Windows 排除歷程與雲端同步。其他程式仍可能讀取。Wisp 於 30 秒後或正常關閉時核對剪貼簿序號，只有內容未變才嘗試清除。程式異常終止時無法保證清除。
- 待使用測試帳戶驗收保存後重啟、覆寫、刪除、失焦、不同子網域和連接埠隔離、最小化逾時及後續複製內容保留。

#### 7D 穩定性及日用驗收（離線檢查通過，實機驗收待執行）
- 容器查詢分開限制節點遍歷與樣式讀取，避免葉節點耗掉樣式額度。離線測試在零模擬成本下恢復每幀 32 次讀取，70 層巢狀案例分三幀完成。這項數字是排程上限，不能用來推算實際網站載入時間。
- 背景 DRM 分頁不接受休眠計時及捲動快照。忽略隱藏返回頁的關閉與選單事件，並跳過已關閉分頁的過期操作。視窗關閉、退出及關閉最後分頁共用下載確認流程，允許留在 Wisp 繼續下載。
- 已執行 `node tests/guide_icons.cjs`、`node tests/media_containers.cjs`、`node tests/container_settle.cjs`、`python -B -m unittest discover -s scripts -p test_media_pools.py` 及 `cargo check --release --locked --offline --tests --bin wisp`。Rust 測試僅做型別檢查。暫不產出新版 wisp.exe。

| 待實機驗收項目 | 通過條件 |
|---|---|
| 分頁與穩定性 | 10 頁休眠後只留下前景頁，還原捲動位置。重複關閉、還原、調整 DPI 及切換排列，無崩潰或關錯分頁。 |
| 網頁與影音 | 在一般網站驗證圖示、表單、中文組字、連續驗證碼及影音同步。相同視口、相同快取條件下比較載入時間及廣告攔截開關。 |
| DRM | 登入播放、離站及切頁。變更休眠時間後網址正確，離站釋放控制器，另記錄 WebView2 行程及記憶體。 |
| 下載 | 執行本機停滯回應測試，檢查取消、續留及退出的檔案清理。同名檔案不得覆寫。 |
| 網站與認證資料 | 以獨立測試資料執行 7B 三次啟動及 7C 認證案例，驗證網站隔離、過期、刪除及剪貼簿逾時。 |
| 資源 | 同版程式量測單頁、十頁、休眠及重複開關影音後的 RSS 與背景 CPU。保留關頁後 5、15、30 秒樣本，追查持續成長。 |

### Phase 8：跨網站相容性與效能強化

#### 8A SVG 更新與載入成本（離線對照通過）
- 4.6A-3 的既有實站紀錄未能重現首輪長延遲，且停用部分腳本會缺圖。保留相容處理，先減少可重現的重複工作。
- `src/engine/svg_color.js` 在同一幀合併重複的子樹掃描與主題更新。每幀最多從佇列取出 32 個掃描根節點，樣式讀取階段共用同一節點的計算樣式，寫入後不跨幀保留。隱藏與離頁時釋放待辦參照，恢復可見時重新比對。完整文件或單一大型子樹的查詢仍可能超過 2 ms 軟預算。
- `node tests/svg_batches.cjs` 模擬一個 SVG 和 24 條路徑。初次讀取計算樣式由 49 次減至 25 次，連續 12 次類別變更由 12 次子樹掃描減至 1 次，兩次主題與可見性通知合併為 1 次全頁掃描。另檢查作者填色、繼承、移除節點、背景暫停與恢復。此為模擬 DOM 呼叫次數，實際首屏時間、像素與 RSS 尚待驗收。
- 同步通過 `guide_icons.cjs`、`media_containers.cjs`、`container_settle.cjs` 與 Rust 型別檢查。延續暫不產出新版 wisp.exe 的要求。

#### 8B HTTP 快取與首屏等待（實站數據待測）
- Servo 在讀取前排除不使用快取的請求。一般 GET 由新到舊逐筆匹配，Range 保留候選清單。reload 仍可更新快取，保留條件驗證與成功寫入後的失效處理。
- 桌面測試沿用 `scripts/observer-site.ps1` 的 JSON。測試專用 `httpCache` 涵蓋啟動至取樣的整個程序，命中率為直接採用快取的次數除以查找次數，無查找時為 null。包含等待傳輸中的命中，另列略過、網路請求與成功 304 驗證。查找和等待為各請求累計微秒，可重疊。
- `earlyNetwork` 優先採用首次內容繪製，其次首次繪製，缺少時明示 DOMContentLoaded 或 load。統計 Resource Timing 緩衝區內於該時間前開始及完成的項目，可能漏掉仍未回報的請求。TTFB 自 requestStart 至 responseStart，排除不可見時間戳，分列導航及資源 P50、P95。兩組資料均不記錄網址。
- `node tests/network_timing.cjs` 檢查取樣邊界與缺值。未產出新版執行檔，快取行為、實站速度與 RSS 留待桌面驗收。

#### 8C 背景分頁與圖像快取回收
- 一般 Servo 分頁沿用閒置快照與世代檢查。DRM 分頁切換時由主視窗釋放原生控制器，分頁管理器再放開隱藏的 Servo 文件，保留 DRM 網址。切回時只為 Servo 建立 about:blank，原生載入仍經路由器。切走前的隱藏文件與其頁內狀態不會復原。
- 內嵌 SVG 更換版本或移除時，按舊載入 ID 回收所有尺寸、等待圖像鍵的像素及光柵化任務，集中通知 WebRender 刪除圖像。延遲完成的工作檢查任務是否存在，避免累積已淘汰的識別碼。未主動清除仍被頁面使用的其他圖像。
- `tests/phase8c.html` 使用 12 個 SVG、三種尺寸與 180 次更新，最後移除節點。桌面回歸另涵蓋 DRM 切頁與空白文件重建，不連線至影音服務。短時間工作集取樣不足以判定長時間洩漏或 GPU 記憶體回收。

#### 8D 複合 SVG 圖示與外部透明度遮罩
- Servo 圖片解碼支援小型 SVG foreignObject 內單一空白 div 的置中圓錐漸層。限定整數尺寸 1–256、六位十六進位色碼及最多 32 個色標。只在解碼副本產生 PNG，沿用 SVG 裁切與濾鏡，不執行 HTML。
- Stylo 保留 HTTP(S) 遮罩宣告。空白元素的行內單張圖示透過匿名 CORS 讀取，重用 4.5B 的 PNG 遮罩排列。各軸上限 512 像素，資料網址最多 32768 字元。暫時清空樣式後可重用成果，過期回應不可覆蓋新網址。未涵蓋一般子樹遮罩及多層合成。
- 執行 `node tests/icon_masks.cjs` 和 `node tests/svg_batches.cjs`。桌面測試設定 `WISP_TEST_LOGOS=1` 搭配 `WISP_TEST_SITE=github` 或 `ratings` 可擷取對照畫面，站名及捲動選擇器僅用於測試。

#### 8E-1 網頁與外框圓角診斷
- Windows、RTX 4060、視窗比例 100%。網頁和視窗 FBO 的 GL_SAMPLE_BUFFERS、GL_SAMPLES 都是 0。Servo 在同尺寸矩形以 NEAREST 複製，四種測試圖形於網頁比例 100%、125%、150%、200% 的 RGBA 合成前後均無差異。網頁比例變更不代表作業系統 DPI 變更。
- 左上角每像素以 16×16 子樣本估算理想圓弧覆蓋率。100% 時半徑 12 px 的填色、overflow 裁切與圖片有 19/21 個邊界像素呈過渡色，平均絕對誤差 0.014。圓形頭像為 49/57。內容區外框為 9/21，估計誤差 0.166，包含外側描邊及背景影響。glass.rs 的四角使用實色三角形網格，沒有漸變邊緣。
- 載入 scripts/dev-env.ps1，設定 WISP_TEST_CORNERS=1、WISP_TEST_GPU46=1，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。測試頁 tests/phase8e1.html，對照圖輸出至 target/corners-*.png。此測試未涵蓋網站動畫、分數座標或其他複合遮罩。

#### 8E-2 內容區外框局部抗鋸齒
- 在原有 egui 背景網格加入四個 16 段圓弧，各以一個實體像素寬的預乘透明度過渡平滑邊緣。保留 12 點半徑與外側描邊，未新增 FBO、紋理或全畫面 MSAA。
- 沿用 8E-1 測試。RTX 4060、視窗 100% 時左上角過渡像素由 9/21 增為 19/21，平均絕對誤差由 0.166 降為 0.038。四角皆為 19/21，上方兩角誤差 0.038，下方兩角 0.036。四種頁面比例的四個頁內樣本合成前後差異均為 0 像素。回歸測試要求四角誤差低於 0.08。

#### 8E-3 網頁內部圓角與圖片裁切
- GitHub 公開首頁可見 8px 圓角、1px 邊框的 overflow:hidden 容器。YouTube 搜尋頁取樣的 12px 縮圖及 50% 頭像容器沒有邊框。這些是測試結構的依據，尚未定位所有實站鋸齒。
- Servo layout 在 padding box 裁切捲動容器時沿用外緣半徑，造成內緣多裁。display_list/stacking_context.rs 改用既有 offset_radii 按相鄰邊框分軸扣減，最低為零。無邊框維持原值。
- 沿用 8E-1 指令。離線圖片測試在 100% 頁面比例下，8px 圓角配 1px 邊框的內弧平均覆蓋率誤差由 0.250 降至 0.014。16px 圓角配 4px 邊框的 hidden 與 auto 均由 0.584 降至 0.014。無邊框圓形維持 0.014。四種頁面比例皆通過，1px 邊框只量測整數裝置邊寬的 100% 與 200%。後續 8E-4 驗證不同視窗 DPI 與效能。

#### 8E-4 DPI、頁面縮放與合成計時
- 沿用 8E-1 的桌面測試並加設 WISP_TEST_DPI8E=1。測試版以 egui 比例、內容區尺寸及 Servo HiDPI 模擬 100%、125%、150%、200%，再固定介面為 100% 獨立調整 Servo page zoom 至 125%、150%、200%，最後回到 100%。未改 Windows 設定，未涵蓋實體跨螢幕切換。
- RTX 4060 本機八組皆通過。四角平均覆蓋率誤差最高 0.042，頁內四個圖形共 32 組合成前後 RGBA 均相同。以 GL_TIME_ELAPSED 測量靜態頁合成，每組預熱 5 幀後取 40 幀，中位數 0.094–0.172 ms，P95 0.207–0.361 ms。計時不含呈現、讀回與等待查詢，不能推算整頁 FPS。無 GL_ARB_timer_query 時僅檢查像素。

### Phase 9：降低記憶體與持續運算負載
- 以 Wisp 8E-4 自身為準，逐場景挑戰私有常駐記憶體降至 50%，同時追蹤私有提交、共享與專用 GPU 記憶體。維持畫質、動畫、相容性與流暢度。禁止強制清空工作集、全域限幀或停用加速。載入、切頁和捲動 P95 退步 5% 以上須調查。各項均為目標。

#### 9A 固定版本與離線效能基準
- 固定本機 target/phase9/8E-4 的 EXE、執行庫及外掛。已核對 EXE SHA-256，原始二進位檔不入版控。[量測結果](docs/phase-9a.json) 與 [重跑方式](docs/phase-9a.md)。
- 靜態場景未見持續重繪。96 張圖片加動畫時私有工作集約 290 MiB，目標約 145 MiB。單輪不能證實風扇原因或判定回歸，尚未變更正式排程。

#### 9B 重繪、喚醒與動畫排程
- 主、副頁面各自保留更新旗標，同一視窗在收到 RedrawRequested 前只送一次 Servo 畫面重繪請求。保留原有 Wake、輸入與動畫補幀時機。診斷版分別記錄各來源。
- [離線對照](docs/phase-9b.md) 顯示捲動可合併部分請求，圖片混合動畫仍每秒繪製約 60 次。尚未證實省電或降低記憶體。

#### 9C 相容性腳本及 DOM 掃描
- SVG 和容器查詢在每份文件共用一個 MutationObserver。各自保留工作佇列，最後一方離頁時斷開監看。SVG 插入掃描保留優先級較高的樣式重算，容器遍歷移除已走訪的待掃描子樹。
- [離線量測與測試](docs/phase-9c.md) 中原生通知紀錄減少約 50%，未量測記憶體或耗電降幅。無計數腳本時，混合場景兩版均約 60 次繪製每秒，幀間隔 P95 增加 4.7%，後續持續追蹤。

#### 9D 不可見畫面與背景分頁
- 視窗最小化、零尺寸或收到遮蔽通知時，主副頁面共同呼叫 Servo hide。三項條件全部解除才恢復，重新標記兩側待繪。失焦仍可觀看。DRM 的隱藏返回文件不隨還原顯示。保留原有背景媒體與休眠策略。
- [9D 桌面測試](docs/phase-9d.md) 的雙頁動畫在 Windows 最小化後每秒繪製從 62 次降至 0，還原後為 60 次。未改動可見文件內捲出視口的元素或網站動畫時間軸。

#### 9E GPU 合成與 WebRender
- [前景 GPU 分段量測](docs/phase-9e.md) 顯示圖片混合動畫的 Servo 繪製區間中位數約 3 ms，複製約 0.18 ms。略過目標清除未穩定改善整段耗時，實驗及查詢池僅保留在診斷版。
- 捲動 P95 與 9A 歷史值差異超過 5%，同時段與 9B 對照未見相對退步。後續沿用同時段對照。

#### 9F 圖片解碼與快取預算
- 在同一文件的 Servo 圖片快取中，對已取得且符合來源與 CORS 條件的相同靜態圖片重用像素。每份索引限制 32 筆及 256 KiB 編碼資料，像素僅存弱參照。不改解析度或共用 WebRender 鍵。
- [三輪離線對照](docs/phase-9f.md) 的重複圖片私有工作集中位數下降 29.6%，不同靜態圖片上升 4.8%，混合動畫持平。9G 應追查靜態圖片的配置器保留及釋放行為，整體減半仍為目標。

#### 9G GC、配置器與影音回收
- 關閉前景分頁不再排程背景快照或注入影音監聽。最近關閉清單依實際保存網址限制大小。切頁仍沿用既有背景暫停與休眠。
- [關頁與回收對照](docs/phase-9g.md) 顯示 9F 索引開關兩組均有 60 MiB 像素，未重現先前 11.58 MiB 差異，原因未定。GC 空區塊與堆積調整保留在診斷版。新版 1080p WebM 的 4 個播放器與 12 個緩衝池均完成釋放。
- 9H 長時壓力及最終驗收。追蹤關頁後閒置工作集、執行緒與控制代碼是否隨輪次持續增加。

### Phase 10 記憶體優化

#### 10A 依顯示尺寸降低圖片解碼成本（部分完成）
- 9H 長時驗收延後。第一步針對有寬度候選、指定 `loading="lazy"` 與 `sizes="auto"` 的獨立 img，透過共享 DOM 觀察器將尺寸寫成 CSS 像素，交由 Servo 依裝置比例選圖。頁面可見 sizes 屬性變動。放大合併 100 ms 內的變更，縮小保留已選解析度，離頁解除觀察和計時器。
- 離線測試 `tests/phase10a.html` 使用 80 × 40 顯示框。縮圖階段兩組各快取一張，對照 1024 × 512 佔 2 MiB，新版 256 × 128 佔 128 KiB。放大到 600 × 300 會改取大圖。Canvas 與頁面覆寫 sizes 檢查通過。單次 RSS 209.5 → 203.3 MiB，不能推估整體節省比例。
- 載入開發環境後設定 `WISP_TEST_10A=1` 與 `WISP_TEST_9G=index`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。對照組另設 `WISP_TEST_SKIP_SCRIPT=responsive`。
- 尚未涵蓋 picture、單一來源原生縮尺寸解碼及縮放與高 DPI 實機驗收。單一來源仍需保留原始像素讀取能力。

#### 10A-2 單一來源靜態圖縮圖快取（實驗）
- `WISP_RASTER_PREVIEW=1` 開啟，預設關閉。Servo 非同步解碼工作執行緒對已解碼的靜態 RGBA8 PNG、JPEG 產生縮圖。短邊至少 512 px、像素 2 至 32 MiB 且編碼長度不超過像素的八分之一才適用。短邊達 1024 px 時長寬各縮至四分之一，其餘各縮至二分之一。初次仍須完整解碼。
- 保留編碼資料、原始尺寸與 CORS 狀態。排版要求超過縮圖尺寸就還原原圖並更新同一 WebRender 鍵。Canvas 及共享影像取用完整像素。還原結果留至影像釋放，只弱參照文件快取。9G 的 pixels 含已還原像素，preview_sources 另列編碼資料。
- 測試載入開發環境後設 `WISP_TEST_10A=single`、`WISP_TEST_9G=index`，分別以 `WISP_RASTER_PREVIEW=0` 和 `1` 執行上一節指令。測例見 `tests/phase10a2.html`。放大及 Canvas 第一次讀取有同步解碼成本，放大後仍持有縮圖，未與 9F 像素去重併用。啟用前需評估大圖為主的頁面、CSS 變形、高 DPI、不同格式與幀時間。

- 12 張不同的 1024 × 512 PNG 以 128 × 64 顯示，Windows 1× 離線對照。縮圖像素 24 → 6 MiB，RSS 245.5 → 227.1 MiB。放大一張並以 Canvas 讀取另一張後，含還原的像素 24 → 10 MiB，RSS 247.4 → 233.3 MiB。兩組另各保留 140922 bytes 編碼內容。視窗黑白條紋對比皆為 255。僅代表這次測例。

#### 10B 離屏原圖回收（實驗）
- 同時設定 `WISP_RASTER_PREVIEW=1` 與 `WISP_OFFSCREEN_RASTERS=1` 才啟用。以主捲動區的顯示清單記錄需要原圖的自動取樣圖片，依 WebRender 鍵合併多處使用，僅持有弱參照。前後一個視窗高度內還原，全部位置離開兩個視窗高度後用縮圖更新同一鍵並釋放快取原圖。Canvas 持有的快照仍有效。巢狀捲動等非根節點及需要原圖的 CSS 使用保留原圖。
- 開發環境設定 `WISP_TEST_10B=1`、`WISP_TEST_9G=index`，執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`。12 張不同 PNG，首圖在末尾重用。Windows 1×、953 × 751，依序取頁首、4096 px、捲回頁首。三組各一次，所有取樣的黑白條紋對比皆為 255。

| 設定 | 圖片像素 MiB | 程序 RSS MiB |
|---|---|---|
| 預設 | 24 / 24 / 24 | 245.4 / 248.1 / 248.1 |
| 僅 10A-2 | 30 / 30 / 30 | 251.9 / 253.9 / 254.1 |
| 10A-2 與 10B | 12 / 18 / 12 | 233.3 / 241.5 / 237.8 |

- 目前只涵蓋 10A-2 可縮圖且需要原圖的主捲動區垂直位置。仍須評估快速捲動的同步解碼延遲、超長頁面走訪成本、實站與高 DPI。尚未預設開啟。

#### 10C WebRender 紋理圖集與記憶體量測（實驗）
- [Servo paint 修補](vendor/servo-paint/WISP.md) 在明確要求記憶體報告時讀取渲染器統計。`wr-gpu` 合計圖集、獨立紋理、圖塊、渲染目標、深度、頂點與上傳資源的邏輯配置量，不能與 RSS 相加。繪製迴圈不額外取樣。
- `WISP_COMPACT_ATLAS=1` 僅將兩種字型圖集邊長由 2048 改成 1024，預設關閉。另曾測試同時縮小線性圖片圖集，混合場景圖集減少 8 MiB，上傳資源卻多 14 MiB，未保留這項設定。
- 開發環境設 `WISP_TEST_9A=mixed`、`WISP_TEST_10C=1`、`$env:WISP_USER_SCRIPT=(Resolve-Path tests/phase10c.js).Path`。分別設 `WISP_COMPACT_ATLAS=0` 和 `1` 執行 `cargo test --release --locked --bin wisp render_scroll_resize -- --ignored --nocapture`，第二輪反轉順序。Windows 953 × 751、1×，96 張圖、動畫與中英文，暖機 3 秒，量測 8 秒。

| 預設 → 小字型圖集 | 第一輪 | 第二輪 |
|---|---|---|
| 圖集 MiB | 48 → 36 | 48 → 36 |
| wr-gpu MiB | 93.375 → 87.375 | 99.375 → 87.375 |
| RSS MiB | 424.1 → 372.5 | 373.2 → 374.4 |
| 頁面幀間隔 p95 ms | 22.85 → 22.69 | 22.55 → 22.47 |

- 不加文字的靜態和混合場景圖集大小持平。無文字捲動場景上傳資源 16 → 35 MiB，需追查波動。整體 RSS 未見穩定降幅，尚未涵蓋長時間與高 DPI 使用。

#### 10D Windows 配置器對照（完成）
- [測試結果與重現步驟](docs/phase-10d.md)。保留 Windows System 預設。`allocator-mimalloc` 僅用於實驗，未開啟 CRT 全域替換。mimalloc 預設與立即回收兩組的關頁閒置 RSS 都高於配對的系統配置器，混合動畫未見明顯優勢。

#### 10E SpiderMonkey 堆積成長對照（實驗）
- 啟動時設定 `WISP_GC_GROWTH=balanced` 可將低頻成長參數 150 調至 135，高頻大小堆積成長範圍由 150–300 調至 135–200。未設定時維持 Servo 預設。禁止依站點切換，不強制 GC。沿用 Servo de9da00 的增量、分區及壓縮 GC 預設值，該版 script_runtime.rs 指出增量 GC 的前置屏障尚未完整實作。
- Windows 系統配置器，953 × 751，獨立測試程序以預設、balanced、balanced、預設順序執行 [測例](tests/phase10e.html)。每幀建立 16000 個物件，循環保留最近 32 批。300 幀後記錄保留量，清除引用等 4 秒，再關頁等 2 秒。單點取樣，非峰值。

| 指標 | 預設兩次 | balanced 兩次 |
|---|---|---|
| 保留物件時 JS 分類 MiB | 125.64 / 125.64 | 88.03 / 88.03 |
| 保留物件時 RSS MiB | 315.9 / 316.3 | 282.5 / 282.3 |
| 閒置 RSS MiB | 317.4 / 318.3 | 283.8 / 283.7 |
| 關頁 RSS MiB | 211.4 / 214.5 | 212.3 / 214.1 |
| 幀間隔 p95 ms | 23.66 / 22.92 | 23.38 / 23.45 |

- 四次均無超過 50 ms 的幀間隔。清除引用後 JS 分類仍約 125.5 與 87.9 MiB，關頁後均約 6.05 MiB。收益出現在配置期，沒有觀察到閒置主動回收。另測 9A mixed 一輪，兩版皆 8 秒繪製 480 次，JS 分類約 57 MiB。RSS 370.1 → 363.8 MiB 同時有上傳資源波動，不能歸因於 GC。未驗證長期實站、耗電與風扇，保留選用設定。
- 重現時載入開發環境，設 `WISP_TEST_10E=1`，分別設 `WISP_GC_GROWTH=default` 及 `balanced`，執行 `cargo test --locked --release --bin wisp render_scroll_resize -- --ignored --nocapture`。混合場景移除 `WISP_TEST_10E`，改設 `WISP_TEST_9A=mixed` 及 `WISP_TEST_10C=1`。

#### 10F GStreamer 輸入緩衝與播放回收
- [本地後端變更與測試](vendor/servo-media-gstreamer/WISP.md)。可定位的影音來源依原有 4 KiB 分段，容量不超過 64 KiB 且預留空間符合限制時共用輸入資料。大型配置沿用每段獨立複製。未調整播放佇列、解碼、音訊或 GL 所有權。另測關閉 last-sample，三個播放器的 BGRA 配置仍為 6 次，已撤回該實驗。
- 依 9G 重跑 scripts/media-test.py，1080p 30 fps 合成影片，分別以 webm 和 mp4 執行 --cycles 2 --trace-pools。WebM 播放 RSS 545.48 → 555.89 MiB，3 秒 CPU 時間 1109 → 1078 ms。新版 MP4 播放 510.88 MiB，CPU 125 ms。兩者背景暫停後 CPU 各為 0、31 ms。不能由短測認定 RSS 或風扇改善。
- MP4 第二次關頁較第一次多 15.77 MiB，再以 --cycles 3 --settle --trace-pools 重測，關頁 RSS 436.25、439.46、437.50 MiB，閒置 30 秒為 430.59 MiB。新版三次測試共 10 個播放器和 37 個緩衝池完成釋放。尚未驗證長片及長時間直播。

### Phase 11A 日常網站相容性盤點
- 使用 [20 站清單](tests/daily11a.tsv) 和 [首輪紀錄](docs/phase-11a.md) 分開追蹤首屏、捲動與日常任務。網站名稱與網址只用於驗收，不進入正式版的相容性判斷。所有一般網頁使用 Servo。
- Windows 執行 `./scripts/phase11a.ps1` 或 `./scripts/phase11a.ps1 -Site google,github,youtube`。每站啟動獨立 Release 測試行程，不讀取一般 Servo 設定檔。約 8 秒擷取首屏，再取樣 DOM、向下捲動 400 CSS px、等待 600 ms 和記錄工作集。單站上限 35 秒或 3 GiB 工作集。
- 檢查 `target/daily-<id>.json`、同名 PNG 與日誌。測試成功只表示取得樣本，另檢視內容與圖示。驗證頁、登入牆和測試行程失敗分列。未經測試的操作維持待驗，資料遺失、崩潰和登入阻斷優先於局部視覺問題。

#### 11A-2 跨網站 API、腳本啟動與圖示相容性
- 啟用固定版本 Servo 的 `subtlecrypto`。僅在日用測試中注入 [啟動記錄](tests/daily_start.js)，以空輸入 SHA-256 已知結果驗證 API，記錄文件事件、腳本失敗計數與最多五筆例外類型及行列。未傳回例外訊息或頁面內文。取樣時另檢查文件前 180 個元素及其偽元素的遮罩類型。
- Stylo 延伸既有單層純色遮罩，接受內嵌 SVG 的百分比編碼或 base64，限制資料網址長度 32768、XML 節點 1024、長寬各 512 以內，僅處理整數尺寸或 viewBox。沿用背景平鋪及定位。執行 `WISP_TEST_MASK45=1` 的 render_scroll_resize 測試可驗證透明格與交替填色。
- 實站驗收及已知限制見 [11A 測試紀錄](docs/phase-11a.md)。本階段不使用網站專屬補丁。

#### 11A-3 腳本啟動、遮罩精度與圖片批次排版
- 開啟 Servo 的 dom_serviceworker_enabled，讓安全環境取得 CacheStorage。此設定同時開啟 Service Worker，尚未驗證背景生命週期。此版 Cache 僅有 keys，故在缺少 match 和 put 時補上空結果查詢，不保存 Response。IndexedDB 維持關閉。
- 外部遮罩用排版單位比較尺寸，避免小數座標相減讓正方形判斷失準。響應式圖片在同次變更中去重，先讀完寬度再更新 sizes。
- 執行 node tests/daily11a3.cjs、10A 圖片回歸及 scripts/phase11a.ps1 -Site discord,wiki,shopping。詳見 [實測紀錄](docs/phase-11a.md)。

### Phase 11B 分頁休眠與工作成果保護
- 透過通用頁面守衛腳本 `src/engine/tab_guard.js` 搭配 `media_policy.rs`、`tab_manager.rs` 檢查背景分頁狀態：可辨識的未提交表單（`input`/`textarea`/`select`/`[contenteditable]`）、中文 IME 組字、選取檔案與進行中上傳（`fetch`/`XMLHttpRequest` 寫入請求）、正在播放或切至背景前播放中的媒體、`beforeunload` 監聽器及焦點位於 `iframe` 內的分頁均禁止自動休眠並延後重查。若頁面檢查失敗、缺守衛或載入未完成，採保守策略維持不休眠。
- SQLite（WAL + `synchronous=FULL`）新增持久 `session_tabs` 表與 `session_clean` 旗標，於單一交易內原子更新分頁順序、工作空間、釘選、資料夾、網址與捲動位置。僅保存不含帳密、長度上限 4096 位元組的 `http`/`https` 網址，不保存表單內文、Cookie 或網頁記憶體暫存。正常退出時清空工作階段並標記乾淨關閉；異常結束重啟後顯示「上次未正常關閉」復原對話框，明確區分可恢復項目與無法保證恢復項目，且在尚未選擇復原或略過前遭遇二次崩潰仍保留原始工作階段。復原時僅載入前景分頁，其餘背景分頁先以休眠狀態建立並在點選時還原捲動位置。
- 離線驗證通過 `node tests/tab_guard.cjs`（7 組情境）、既有 JS 單元測試及 Rust 單元測試 14/14（含 `crash_recovery_lifecycle_and_url_filtering`）。桌面整合測試執行 `cargo test --release --locked --offline --bin wisp phase11b_hibernation_and_recovery -- --ignored --nocapture`（4 個獨立子程序階段，8.51 秒通過）：驗證一般分頁休眠與捲動還原（420 px）、未提交表單與中文 IME 事件分流保護、受阻上傳完成後自動休眠、媒體保護，以及兩次連續崩潰後復原（5 分頁僅 1 活躍 WebView，RSS 204.45 MiB）與乾淨重啟無復原提示。

### Phase 11C 登入與輸入
- `src/engine/prompts.rs` 保存網頁要求（對話框、下拉選單、HTTP 驗證），`src/ui/prompts.rs` 繪製面板。每頁最多 4 筆，背景頁的要求等使用者返回。未回覆即釋放時一律採取消或不變更，關閉程式前必須清空，避免腳本執行緒停在對話框。
- `src/engine/clipboard.rs` 連接系統剪貼簿，只回應畫面上的頁面。測試使用記憶體剪貼簿，不得讀寫使用者的內容。
- 分頁記錄開啟者。登入視窗關閉後返回開啟者，雙方仍有 opener 連結時不休眠。跨來源 closed 在此版 Servo 固定為 false，不可作為判斷依據。
- Service Worker 因 IndexedDB 關閉而無法註冊，已對主文件隱藏。CacheStorage 只有名稱，暫不擴充。
- 執行 `cargo test --release --locked --offline --bin wisp phase11c -- --ignored --nocapture --test-threads=1`。結果與限制見 [11C 紀錄](docs/phase-11c.md)。

### Phase 11C-1 圖示、字型與記憶體優化
- [字型修補](vendor/servo-fonts/WISP.md) 讓 Microsoft JhengHei 等英文名稱能對應系統列出的中文名稱，修正全形標點顯示為方框。漢字備用字型依網頁語言與 Windows 地區選擇。
- [版面修補](vendor/servo-layout/WISP.md) 將單層 mask-image 網址擴充到任意形狀、尺寸、平鋪與跨來源圖片。載入中或失敗時不顯示色塊。亮度遮罩、多層遮罩及子元素遮罩仍未支援。
- 啟用 Windows 區段堆積，介面中文字型改為檔案映射。[隱藏分頁](vendor/servo-constellation/WISP.md) 10 秒後回收一次 JavaScript 記憶體，與可見網頁共用執行緒時略過。HTTP 快取內容上限為 64 MiB。
- 量測方式為執行 `footprint::footprint` 桌面測試，以 WISP_FP 指定網站。測試期間須避免鍵鼠操作，並在相同螢幕狀態下比較。

### Phase 11D 上傳與下載
- [servo-net 修補](vendor/servo-net/WISP.md) 接手附件與無法顯示的導覽回應，原頁面停留不動。`src/engine/files.js` 處理 a[download]、blob: 與 data:，並送出拖放事件。`src/engine/files.rs` 開啟系統選檔對話框。
- 拖放只把檔案交給游標下的頁面。Servo 不把放下視為使用者操作，Wisp 以一個由 files.js 攔下的按鍵事件觸發選檔，不得改為直接傳遞路徑給頁面。
- 測試以 WISP_TEST_DOWNLOADS 指定暫存資料夾，不得寫入使用者的下載資料夾。結果與限制見 [11D 紀錄](docs/phase-11d.md)。

### Phase 12 安全性與隱私
- `src/browser/permissions.rs` 依來源保存位置、通知與剪貼簿的選擇，詢問沿用 11C 的網頁要求面板。背景頁一律拒絕。讀取剪貼簿不得記住「允許」，因為無法分辨提出要求的框架。
- [servo-net 修補](vendor/servo-net/WISP.md) 將憑證例外限定於單一主機，HSTS 網站不提供例外。[錯誤頁](vendor/servo-default-resources/WISP.md) 改為中文。`tests/tls` 為公開的測試憑證，不得用於其他用途。
- 無痕視窗為獨立程序，資料夾位於 `%LOCALAPPDATA%\Wisp\Private`，關閉時移除。新增任何會寫入磁碟的功能時，須先檢查 `private::on()`。
- 多程序以 `multiprocess` 功能保留為實驗，預設關閉。Servo 在 Windows 沒有沙箱。
- 執行 `cargo test --release --locked --offline --bin wisp phase12 -- --ignored --nocapture`。結果與限制見 [Phase 12 紀錄](docs/phase-12.md)。

### Phase 13 影音與 DRM
- `src/engine/film.rs` 處理網頁全螢幕、游標與保持螢幕開啟。全螢幕期間不繪製工具列，任何需要介面的動作都會先還原視窗。提示由 Wisp 繪製，不得移除，避免網頁假冒瀏覽器畫面。
- [腳本核心](vendor/servo-script/WISP.md) 與 [播放後端](vendor/servo-media-gstreamer/WISP.md) 修正播完後無法重播，並讓直接開啟的 HLS 與 DASH 清單立即回報不支援。
- 執行 `cargo test --release --locked --offline --bin wisp phase13 -- --ignored --nocapture`。結果與限制見 [Phase 13 紀錄](docs/phase-13.md)。

### Phase 14 功能補齊與資源驗收
- `src/engine/pdf.rs` 以內建頁面取代 PDF 回應，`wisp-pdf:` 位址帶有隨機代碼，其他網頁不得取用。使用過 PDF 後必須經由 `pdf::leave` 結束程序，否則 Windows 會記錄當機。
- `src/engine/print.rs` 在獨立執行緒開啟列印對話框，列印期間以遮罩隱藏重新排版的畫面。測試只能輸出到檔案。
- `src/engine/logins.rs` 在使用者按下填入前不得提供任何資料給網頁，且只適用於完全相同的來源。
- [servo-net 修補](vendor/servo-net/WISP.md) 讀完壓縮回應的結尾，避免伺服器關閉連線。升級 Servo 時必須保留並重跑 phase14_network。
- 結果與限制見 [Phase 14 紀錄](docs/phase-14.md)。長時間測試以約半小時為上限。

### 網頁顯示與字型
- 使用者將目標改為先達到日常可用：先修正網頁顯示，再處理分段串流，之後才是 Phase 15 與 16。Live Sync 排在最後，實作前先確認計畫。
- 結果與限制見 [網頁顯示紀錄](docs/display.md)。修改版面、字型或表單後必須重跑 display_and_fonts，並以 Chrome 截圖對照。
- `vendor/servo-net/host_limit.rs` 限制沒有 HTTP/2 的主機同時最多 6 個請求。升級 Servo 時必須保留，否則部分網站會封鎖使用者的位址。
- `vendor/servo-fonts/user_fonts.rs` 套用使用者選擇的字型，不得取代圖示字型。

### 分段串流
- [資料管理](vendor/servo-media-player/WISP.md) 為自行實作，不使用 GStreamer 的 mse 程式庫。[播放後端](vendor/servo-media-gstreamer/WISP.md) 只負責解碼。
- 不得恢復 Direct3D 12 解碼器的優先順序，除非確認起播互鎖已修正。升級 GStreamer 時必須在公開影片上反覆切換畫質。
- 修改影音後必須重跑 streaming 與 phase13 測試。結果與限制見 [分段串流紀錄](docs/streaming.md)。

### 介面與設定頁
- 版面採用方案 A，淺色主題只取方案 C 的顏色。設定頁只能列出已存在的功能。
- 結果與注意事項見 [介面紀錄](docs/interface.md)。修改介面後必須重跑 settings_page 與 render_scroll_resize。

### 使用者與加密備份
- 每位使用者一個資料夾與一個程序，第一位沿用原來的位置。不需要註冊，也沒有伺服器。
- 備份是單一加密檔案，是否包含網站密碼由使用者在匯出時決定。備份密碼不得儲存。
- 格式、限制與測試見 [使用者與備份](docs/users.md)。修改資料庫或設定的儲存位置後必須重跑 users_and_backups。

### 日常功能
- 其他程式只能透過具名管道交付 http 與 https 網址，不得接受其他指令。
- 只有使用者按下按鈕時才能登記為瀏覽器。不得寫入 Windows 的使用者選擇。
- 分頁靜音由 `vendor/servo-media-player/sound.rs` 處理，不得改動網頁自己的 `muted`。升級 Servo 時必須保留。
- 行為、限制與測試見 [日常功能](docs/daily-features.md)。

### Phase 15 安裝與更新
- 安裝程式在 `setup/`，由 `scripts/release.ps1` 產生。每個版本一個資料夾，更新時不得改動正在執行的版本。
- 更新必須通過 `assets/update-key.pub` 的簽章驗證。私鑰不得放入專案。
- 行為、發行步驟與限制見 [Phase 15 紀錄](docs/phase-15.md)。修改安裝、啟動或更新後必須重跑 `tests/install.py`。

### Phase 16 日常使用驗收
- 固定網站清單在 `tests/phase16.tsv`，以 `scripts/phase16.py` 執行。升級 Servo 或發行新版本前必須重跑。
- 網頁腳本的中斷、`contenteditable` 編輯與 shadow root 樣式位於 `vendor/`，升級 Servo 時必須保留，見各資料夾的 `WISP.md`。
- 桌面測試以 `scripts/desktop_tests.py` 執行。視窗的內容區必須在視窗底部結束（`src/engine/frame.rs`），否則整個畫面會被縮放而模糊。
- 結果、失敗情境與尚未支援的能力見 [Phase 16 紀錄](docs/phase-16.md)。

### 目前進度與後續路線

以下狀態整理至 2026-12-23。已實作表示程式碼已接入，實際網站結果與尚未驗證的情境分開記錄。每次執行一個階段，完成後回報並等待確認。

| 項目 | 目前狀態 |
|---|---|
| 介面、頁籤、一般網頁及廣告攔截 | 已實作。一般網站使用 Servo，跨網站顯示仍需回歸驗證 |
| 下載、登入保存與密碼管理 | 已實作。登入附件與網站主動下載見 11D，密碼填入見 Phase 14。實站驗收待手動確認 |
| DRM 路由 | 已實作按需建立與釋放控制器。實際授權播放、跨站登入及釋放後系統程序仍待驗證 |
| Phase 9–10 資源優化 | 多項實驗與部分修改已完成。9H 已完成 25 分鐘、150 輪，資源沒有累積。整體記憶體減半目標尚未達成 |
| Phase 11A 至 11A-3 | 20 站首輪盤點與通用修正已完成。Discord 偶發空白與 PChome 載入緩慢已於 Phase 14 修正，維基百科仍有局部圖示異常 |
| Phase 11B 分頁休眠與工作成果保護 | 已實作並通過離線與多程序桌面驗收（未提交輸入、中文 IME、上傳、媒體保護與多次崩潰復原） |
| Phase 11C 登入與輸入 | 已實作並通過本機登入流程與輸入驗收。真實帳號、實體輸入法及跨程式複製貼上待手動確認 |
| Phase 11D 上傳與下載 | 已實作並通過本機驗收。真實網站與從檔案總管拖曳待手動確認 |
| Phase 12 安全性與隱私 | 已實作並通過本機驗收。多程序評估後維持關閉。實際通知與定位待手動確認 |
| Phase 13 影音與 DRM | 全螢幕、快轉、重播、同步與硬體解碼已通過本機驗收。DRM 網站待使用者帳號驗證 |
| 分段串流 | 已實作並通過本機測試。YouTube、Twitch、Bilibili、Vimeo 與 Dailymotion 未登入時可播放。登入後的內容待手動確認 |
| 網頁顯示與字型 | 已修正並通過本機測試與首頁對照，可更換字型。內頁與登入後的畫面待手動確認 |
| Phase 14 功能補齊與資源驗收 | PDF、列印、密碼填入、連線修正與壓力測試已通過本機驗收。實體印表機與真實網站登入待手動確認 |
| 新介面與設定頁 | 已實作並通過本機測試。外觀待使用者確認 |
| 日常功能（接續分頁、預設瀏覽器、書籤與歷史管理、下載暫停、分頁靜音、多組帳密） | 已實作並通過本機測試。Windows 預設瀏覽器的選擇待手動確認 |
| 使用者與加密備份 | 已實作並通過本機測試。檔案對話框與換電腦還原待手動確認 |
| 影音、圖示與登入修正 | 已實作並通過本機測試。影片改為可在背景繼續播放。Spotify 登入後播放與真實帳號的密碼填入待使用者確認。見 [紀錄](docs/playback-fixes.md) |
| Phase 15 安裝與更新 | 已實作並通過本機測試。尚未公開發行，另一台電腦的安裝與 GitHub 更新待確認 |
| Phase 16 日常使用驗收 | 桌面與安裝測試通過，網站清單只剩 Bilibili 待確認。長時間瀏覽時記憶體仍會增加，真實帳號與實體輸入法待確認，見 [紀錄](docs/phase-16.md) |

後續順序：以使用者自己的雲端資料夾同步，最後是 Live Sync。不建立 Wisp 伺服器帳號。

#### 網頁顯示待手動確認
- 以日常使用的網站確認內頁與登入後的畫面，並在設定中更換字型。

#### Phase 11C 待手動確認
- 以真實帳號驗證 Google、Microsoft 與第三方授權登入，並用微軟注音及跨程式複製貼上確認輸入。

#### Phase 11D 待手動確認
- 在雲端硬碟與信箱下載附件，並從檔案總管拖曳檔案上傳。

#### Phase 12 待手動確認
- 允許一個網站的通知與位置，確認 Windows 通知可點選返回，位置正確。更新維護機制併入 Phase 15。

#### Phase 13 待手動確認
- 以自己的帳號驗證 DRM 白名單網站的登入、授權播放、全螢幕、跨引擎導覽與控制器釋放。不得將一般網站導向原生引擎。

#### 分段串流待手動確認
- 以自己的帳號在常用串流網站播放、切換畫質與全螢幕。直接開啟的 HLS 清單維持不支援，由網站自己的播放器處理。

#### Phase 14 待手動確認
- 以實體印表機列印網頁與 PDF，並在常用網站確認密碼的儲存與填入。

#### Phase 15 待手動確認
- 在另一台沒有開發工具的電腦安裝，發行後確認可從 GitHub Release 更新。公開發行前決定專案的授權條款。

#### Phase 16 待手動確認
- 以真實帳號與實體輸入法在常用網站使用數天，將失敗的情境加入固定網站清單。

## 6. 工程禁令與品質守則
1. **嚴禁本末倒置：** `wry` 僅允許存在於 `src/engine/drm_host.rs` 中，且嚴禁在未命中 DRM 網域時預先初始化任何 `wry` 實例。
2. **零額外 UI 合成層：** `egui_glow` 工具列必須直接渲染至視窗預設 Framebuffer，禁止為工具列建立離屏 WebView。
3. **保護編譯快取：** 首次編譯 `libservo`（含 `mozjs` 與 GStreamer 綁定）耗時較長，開發過程中嚴禁隨意執行 `cargo clean`。
