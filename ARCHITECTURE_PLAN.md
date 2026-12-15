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

### Phase 5：網路層 `adblock-rust` 攔截與相容性強化
- **目標：** 載入 EasyList 規則庫於請求發出前阻擋廣告與追蹤腳本；提供主流桌面瀏覽器 User-Agent 偽裝與可選 UserScript 注入機制以確保大型網站相容性。
- **驗收標準：** 瀏覽新聞與影音網站時自動過濾廣告請求，記憶體與載入速度明顯優化。

### Phase 6：混合 DRM 網域路由器（`wry` 按需掛載與卸載）
- **目標：** 實作 `engine/router.rs` 與 `engine/drm_host.rs`，內建預設 DRM 網域清單（`netflix.com`、`disneyplus.com`、`primevideo.com`、`open.spotify.com`、`tv.apple.com` 等，並支援使用者於 UI 手動切換）。導航進入 DRM 網域時無縫切換為 `TabEngineBackend::NativeDrm` 並將 `wry` 子視圖對齊內容區；一旦離開 DRM 網域或關閉分頁，立即 `drop` 該 `wry::WebView` 實例並切回 Servo。
- **驗收標準：** 可正常登入並播放 Netflix / Disney+ 串流影片，關閉該分頁後系統工作管理員中的相關 WebView 子行程立即終止回收。

---

## 6. 工程禁令與品質守則
1. **嚴禁本末倒置：** `wry` 僅允許存在於 `src/engine/drm_host.rs` 中，且嚴禁在未命中 DRM 網域時預先初始化任何 `wry` 實例。
2. **零額外 UI 合成層：** `egui_glow` 工具列必須直接渲染至視窗預設 Framebuffer，禁止為工具列建立離屏 WebView。
3. **保護編譯快取：** 首次編譯 `libservo`（含 `mozjs` 與 GStreamer 綁定）耗時較長，開發過程中嚴禁隨意執行 `cargo clean`。
