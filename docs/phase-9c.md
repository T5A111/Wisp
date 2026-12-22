# 9C 相容性腳本與 DOM 掃描

使用 9B 和 9C 的 release 診斷程式，沿用 9A mixed 離線場景。網頁區 953 × 751、DPR 1，預熱 3 秒後量測 8 秒。首次舊版視窗未達可見條件，該次作廢並重跑。

| 項目 | 9B | 9C |
|---|---:|---:|
| 加計數腳本的原生通知批次 | 1326 | 664 |
| 加計數腳本的變動紀錄 | 127106 | 63649 |
| 加計數腳本的網頁動畫幀數 | 661 | 662 |
| 移除計數腳本後的視窗繪製次數 | 480 | 480 |
| 移除計數腳本後的 rAF P95 毫秒 | 20.92 | 21.90 |

計數含預熱。兩個消費者仍分別處理同一批紀錄。原生投遞數減少不代表腳本處理時間、RSS 或耗電等比例改善。無計數對照只跑一組，P95 增加 4.7%，接近 5% 調查門檻，後續應多輪交替測試。未使用網站特例或限幀。

依 [9A](phase-9a.md) 取得診斷程式路徑 $diag。在專案根目錄的新 PowerShell 工作階段執行下列命令，僅測試離線資料頁。移除 WISP_USER_SCRIPT 後重跑相同命令量測幀間隔。9A 腳本會主動清除使用者腳本，因此計數時直接執行診斷程式。

```powershell
$env:Path="$PWD\target\release;$env:Path"
$env:WISP_TEST_9A='mixed'
$env:WISP_USER_SCRIPT="$PWD\tests\phase9c.js"
& $diag render_scroll_resize --ignored --nocapture
$env:WISP_USER_SCRIPT=$null
& $diag render_scroll_resize --ignored --nocapture
$env:WISP_TEST_9A=$null
```

已通過 Servo 的 WISP_TEST_CONTAINERS、WISP_TEST_SVG_PAINT、WISP_TEST_MASK45 測試。Node 測試包含 document_changes、media_containers、container_settle、icon_masks 和 svg_batches，執行方式為 node tests/檔名.cjs。
