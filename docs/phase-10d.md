# 10D Windows Rust 全域配置器對照

[本地 Servo 配置器](../vendor/servo-allocator/WISP.md) 維持單一全域配置器。預設為 System。功能旗標 `allocator-mimalloc` 同時切換 Rust 配置器與記憶體報告的大小查詢。未替換原生 DLL、SpiderMonkey 或 GStreamer 的獨立配置器。組件報告可能略過外部配置，跨版本以 Windows 程序計數器為準。

## 重現

在專案根目錄的 PowerShell 執行以下命令。只建立測試程式。以各次 Cargo 輸出的測試程式路徑取代範例路徑。

```powershell
. .\scripts\dev-env.ps1
cargo test --locked --release --bin wisp --no-run
cargo test --locked --release --bin wisp --no-run --features allocator-mimalloc
$bins = @{
    SystemExe = '.\target\release\deps\wisp-5cf34385792df9f0.exe'
    MimallocExe = '.\target\release\deps\wisp-a7b783ff71d8f296.exe'
}
.\scripts\phase10d.ps1 @bins -Scenes mixed,lifecycle -Reverse
.\scripts\phase10d.ps1 @bins -Scenes mixed,lifecycle -ImmediatePurge
```

測試各用獨立程序與暫存設定，清除測試程序繼承的 Wisp 和 mimalloc 選項，結束後還原。第二組只有 mimalloc 使用 `MIMALLOC_PURGE_DELAY=0`。兩組都跳過手動堆積整理。混合動畫暖機 3 秒後取樣 8 秒。開關頁測試另開程序，以 953 × 751 視窗載入 96 張圖片，第一輪建立 30 萬個 JS 物件、刪除引用、切到背景再關頁，第二輪直接關頁。關頁後等待 2 秒，第二次關頁量測後再等 4 秒記錄閒置值。每項為單點讀數，無法判斷長期洩漏。

## 結果

每組各跑一次。記憶體單位為 MiB，除私有工作集欄外均為 RSS。兩組圖片皆為 96 張共 60 MiB 解碼像素，動畫每組 480 至 481 次繪製，超過 50 ms 的繪製均為零。

| 組別 | 動畫 | 幀間隔 p95 ms | 圖片 1 | 關頁 1 | 圖片 2 | 閒置 | 閒置私有工作集 |
|---|---:|---:|---:|---:|---:|---:|---:|
| 一、System | 370.6 | 22.73 | 357.5 | 242.3 | 363.8 | 242.9 | 143.27 |
| 一、mimalloc | 432.0 | 23.05 | 395.5 | 388.8 | 409.0 | 398.5 | 295.25 |
| 二、System | 370.7 | 22.80 | 350.0 | 234.3 | 365.5 | 246.8 | 147.21 |
| 二、mimalloc 立即回收 | 378.5 | 22.87 | 368.2 | 259.4 | 379.6 | 261.3 | 163.12 |

維持 System。立即回收縮小了差距，閒置 RSS 仍高出 14.5 MiB。兩組的動畫與關頁指標均無足夠證據支持更換預設配置器。
