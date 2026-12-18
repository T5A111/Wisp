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
- 由既有 Tokio 執行環境發出獨立 HTTP(S) GET，串流寫入系統下載資料夾中的隨機暫存檔。拒絕含帳密的網址、HTTPS 降級重新導向及非 200 回應。檔名取自網址末段並限制字元，重名加序號，不自動開檔。Windows 寫入網際網路來源標記，若磁碟不支援該標記則儲存失敗。
- 目前僅支援使用者明確選取的公開資源，未帶入 Servo Cookie，也未接管 Content-Disposition、登入附件、blob 或 DRM 視圖下載。獨立請求不經 Servo 攔截器。後續以本機伺服器驗收中斷清理、無長度串流、重名、重新導向及取消競態。

#### 後續順序
- 7B 登入狀態保存與網站資料清除。
- 7C 密碼管理與系統認證儲存。
- 7D 穩定性及日用驗收。沿用暫不產出新版 wisp.exe 的要求。

## 6. 工程禁令與品質守則
1. **嚴禁本末倒置：** `wry` 僅允許存在於 `src/engine/drm_host.rs` 中，且嚴禁在未命中 DRM 網域時預先初始化任何 `wry` 實例。
2. **零額外 UI 合成層：** `egui_glow` 工具列必須直接渲染至視窗預設 Framebuffer，禁止為工具列建立離屏 WebView。
3. **保護編譯快取：** 首次編譯 `libservo`（含 `mozjs` 與 GStreamer 綁定）耗時較長，開發過程中嚴禁隨意執行 `cargo clean`。
