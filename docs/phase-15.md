# Phase 15 安裝與更新

2026-12-23，Windows 11、Wisp Release。

## 使用方式

`WispSetup-<版本>.exe` 是單一檔案，約 63 MB，包含瀏覽器、GStreamer 外掛、Visual C++ 執行階段與授權文件，不需要先安裝其他軟體。

| 項目 | 行為 |
|---|---|
| 安裝位置 | `%LOCALAPPDATA%\Programs\Wisp`，只裝給目前的使用者，不需要系統管理員權限 |
| 自動更新 | 啟動 20 秒後及之後每 12 小時檢查一次，在背景下載並安裝，下次啟動時使用。可在設定中關閉或立即檢查 |
| 回復舊版 | 新版本第一次啟動就失敗時，自動改用前一版，並記住不再安裝那個版本 |
| 移除 | 從 Windows 的應用程式清單移除，可選擇是否一併刪除書籤、密碼等個人資料 |
| 廣告規則 | 一般執行時會自行下載 EasyList，之後每 4 天更新。先前不會自動下載，沒有規則檔就不會攔截廣告 |

直接執行 `wisp.exe`（不是由安裝程式安裝）時不會自動更新。

## 檔案配置

    Wisp\Wisp.exe               啟動目前的版本，捷徑與預設瀏覽器都指向它
    Wisp\state.txt              目前、前一個與故障的版本
    Wisp\versions\0.1.0\        一個完整的版本
    Wisp\versions\0.1.0\ok      這個版本曾正常執行

更新時不會改動正在執行的版本。捷徑指向的程式位置不變，更新後不需要重新設定。

## 更新的安全性

- 更新說明以 Ed25519 簽章，公鑰在 `assets/update-key.pub`。簽章不符、檔案大小或 SHA-256 不符都不會安裝。
- 私鑰位於 `%USERPROFILE%\.wisp-release\update.key`，不在專案內，也不得提交。**遺失後，已安裝的 Wisp 無法再收到更新**，必須另外備份。
- 安裝程式沒有 Windows 程式碼簽章，下載後首次執行會出現 SmartScreen 警告。程式碼簽章憑證需另外購買。

## 發行

    .\scripts\release.ps1 -Key $HOME\.wisp-release\update.key

1. 修改 `Cargo.toml` 的版本，版本必須比前一版大。
2. 執行上面的指令，結果在 `target\dist`。
3. 將 `WispSetup-<版本>.exe`、`update.json` 與 `update.sig` 三個檔案上傳到同一個 GitHub Release。

已安裝的 Wisp 從最新的 GitHub Release 取得更新。

## 測試

    cargo test --release --offline --lib        （在 setup 資料夾）
    python tests/install.py <第一版> <第二版> <無法啟動的第三版> <影片檔>

- `tests/install.py` 以三個測試版本驗證安裝、啟動、播放影片、更新、簽章被修改、回復舊版與移除。
- 測試只使用自己的資料夾與登錄機碼，不會動到真正的安裝與資料。

2026-12-23 以目前的程式重新產生三個測試版本並執行，全部通過。

## 尚未驗證與已知限制

- 未在另一台沒有開發工具的電腦上安裝。測試時移除了開發環境的路徑，只使用安裝的檔案。
- 未從真正的 GitHub Release 更新，測試使用本機伺服器。
- 專案以 [MPL-2.0](../LICENSE) 授權。`vendor/` 與 `assets/` 內另有授權檔案的部分依其原條款。授權只涵蓋程式碼，不包含 Wisp 的名稱與標誌。
- 只支援 64 位元 Windows。
