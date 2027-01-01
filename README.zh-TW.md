# Rillcast

[English](README.md) | **繁體中文**

Rillcast 是以 Rust 開發的輕量 Windows 桌面播放器，用來觀看 Twitch 與 YouTube 直播。直播畫面、聊天室和追蹤頻道都在同一個視窗，不必另外開著瀏覽器分頁。

> **目前狀態：** 早期開發階段，以個人使用為主。日常觀看可用，但仍有不完善的地方，之後的版本也可能不相容。

## 功能

| | Twitch | YouTube |
|---|---|---|
| 觀看直播 | ✅ | ✅ 以影片 ID 加入 |
| 聊天室（唯讀） | ✅ | – |
| 追蹤頻道與開台狀態 | ✅ 需登入 | – |
| VOD 播放與下載 | ✅ | – |
| 開台通知 | ✅ | ✅ 限自行加入的頻道 |
| 忠誠點數 | ⚠️ 需要[網頁權杖](#選用網頁權杖) | – |

廣告會照平台提供的內容播放，不封鎖也不跳過。頻道發起 raid 時，Rillcast 不會自動跟過去。

## 快速開始

需要 Windows 10 或 11（x64），以及 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)（Windows 11 已內建）。

1. 從 [Releases](https://github.com/meteorssky/Rillcast/releases) 下載 `Rillcast-v…-windows-x64.zip`。
2. 解壓縮整個資料夾，雙擊 `Rillcast.exe`，不需要安裝。
3. 在左側欄最上方選擇 **Twitch**，輸入頻道名稱，也就是網址最後一段（`twitch.tv/<名稱>`）。YouTube 請輸入直播的影片 ID（`youtube.com/watch?v=<ID>`）。
4. 按「**加入**」，再點選頻道。找不到時，請切換「**已開播**」與「**未開播**」分頁。

觀看直播和閱讀 Twitch 聊天室都不需要登入。

執行檔沒有程式碼簽章，第一次開啟時 Windows SmartScreen 可能會警告。請只從上面的頁面下載，也可以用一併公布的 `.sha256` 核對檔案。

## 從原始碼建置

**1. 安裝必要工具**

- [Rust](https://rustup.rs/) stable，以及安裝時要求的 Visual Studio C++ Build Tools
- [Node.js](https://nodejs.org/) LTS，只用來下載播放元件 hls.js
- [Git](https://git-scm.com/)

**2. 取得程式碼並執行**

```powershell
git clone https://github.com/meteorssky/Rillcast.git
cd Rillcast
npm ci --ignore-scripts --prefix experiments/webview
cargo run --release -p rillcast-app -- --mvp
```

第一次建置需要幾分鐘。最後一行請在專案根目錄執行，而且不要省略 `--mvp`，否則開啟的會是播放測試工具，不是 App。

**3. 打包（選用）**

安裝 [Python](https://www.python.org/) 3.10 以上版本後，可以產生和發佈頁相同的可攜版：

```powershell
python scripts/package_release.py dist
```

## 登入 Twitch

登入後會列出你追蹤的頻道中正在開台的頻道。

1. 按「**帳號登入**」，再按「**登入 Twitch**」。
2. 瀏覽器會開啟 Twitch。確認代碼與 Rillcast 顯示的相同，再按授權。
3. 回到 Rillcast，幾秒內就會自動完成登入。

Rillcast 使用 Twitch 官方的裝置授權登入，不會接觸你的密碼，也只要求讀取追蹤頻道的權限。

### 選用：網頁權杖

忠誠點數、Twitch 官方的通知鈴鐺設定和訂閱者播放權益，無法透過官方登入取得。需要時，請在同一頁展開「**進階（選用）：網頁權杖**」，依步驟操作。

請把這個權杖當成密碼保管，取得它的人可以用你的身分操作 Twitch。即使提供了權杖，Twitch 仍可能拒絕由 Rillcast 領取忠誠點數。

## 日常操作

| 想做的事 | 操作 |
|---|---|
| 把側欄收成開台頻道的頭像 | `Ctrl+B` |
| 隱藏或顯示聊天室 | `Ctrl+Shift+C` |
| 觀看或下載過去的實況 | 播放器上方的「**VOD**」 |
| 喜歡的頻道開台時自動切換過去 | 頻道旁的 ☆ |
| 開關單一頻道的通知 | 頻道旁的鈴鐺；在 Twitch 追蹤的頻道可能改依 Twitch 的設定 |
| 查看延遲、掉幀與編碼 | 「**診斷 HUD**」 |

## 資料存放位置

| 資料 | 一般模式 | 可攜模式 |
|---|---|---|
| 設定、日誌、下載的 VOD | `%APPDATA%\Rillcast` | 執行檔旁的 `data\` |
| 登入權杖 | Windows 認證管理員 | Windows 認證管理員 |

權杖不會寫進設定檔，所以把可攜版資料夾複製到別台電腦，不會連登入狀態一起帶走。Rillcast 沒有自己的伺服器，直接與 Twitch 和 YouTube 連線。

## 疑難排解

| 狀況 | 請檢查 |
|---|---|
| 視窗有開，但無法播放 | 找不到 `hls.min.js`。請解壓縮整個 zip；從原始碼執行時，請先跑 `npm ci` 指令並從專案根目錄啟動。 |
| 出現 usage 錯誤或測試視窗 | 從原始碼執行時請加上 `-- --mvp`；發佈版的執行檔旁要有 `portable.txt`。 |
| Twitch 頻道一直顯示離線或無法載入 | 可能是 Twitch 有變動，請查看資料目錄的 `logs\rillcast.log`。 |
| YouTube 直播無法載入 | 請輸入正在直播的影片 ID，不是頻道名稱或帳號代稱。 |
| 登入後沒有追蹤頻道 | 只會列出正在開台的頻道。請按 ↻，或等下一次檢查（預設 60 秒）。 |

## 已知限制

- 聊天室只支援 Twitch，而且只能閱讀，也不支援第三方表情（BTTV、FFZ、7TV）。
- 部分設定目前還沒有作用：預設畫質、廣告銜接策略和回退版本。畫質請用播放器上方的選單調整。
- 廣告前後的音畫同步仍在量測與改善。
- Twitch 與 YouTube 的播放有一部分依賴未公開的介面，可能隨時變動。

## 運作方式

```text
┌──────────────────────── rillcast-app ────────────────────────┐
│  UI + hls.js (WebView2)  ◄──IPC──►  App state (event loop)   │
│          ▲                                  │                │
│          │ http://127.0.0.1                 ▼                │
│   Local HLS proxy  ◄──stream URL──  Twitch / YouTube workers │
└──────────┼──────────────────────────────────┼────────────────┘
           ▼                                  ▼
      Video CDN                         Platform APIs, chat
```

影響整體架構的三個決定：

- **狀態只由一處修改。** 只有事件迴圈會更動 App 狀態；網路工作在其他執行緒進行，再把結果送回。已經離開的頻道，遲到的結果會直接丟棄。
- **串流網址不進入頁面。** 播放器只看得到本機代理的不透明位址，代理也只連線到固定清單內的上游主機。
- **保持輕量。** 使用 Windows 的 WebView2、一般執行緒和 WinHTTP，沒有 Electron、Tauri 或非同步執行環境。

| 路徑 | 職責 |
|---|---|
| `app` | 桌面視窗、介面、播放狀態、本機代理 |
| `core` | 共用模型與介面、HTTP、憑證儲存 |
| `twitch`、`youtube` | 平台整合 |
| `hls-loader` | 畫質與編碼選擇 |
| `emotes` | 聊天表情展開 |
| `xtask`、`scripts`、`experiments` | 開發與量測工具 |

## 開發

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
node --test experiments/webview/g0-player.test.cjs experiments/webview/g0-rebuild.test.cjs
```

自動化測試使用模擬的網路回應，不需要帳號。`app/ui` 的檔案會編譯進執行檔，修改後必須重新建置。

**如果要散布自己的分支版本，** 請到 [Twitch 開發者後台](https://dev.twitch.tv/console/apps)註冊自己的應用程式，Client Type 選 **Public**，再替換 `twitch/src/account.rs` 的 `CLIENT_ID`。Twitch 要求每個應用程式使用自己的 ID。

回報問題時，請附上 Windows 版本、重現步驟和相關日誌。請勿貼出權杖、Cookie 或串流網址。

## 授權

[Apache License 2.0](LICENSE)。Rillcast 是獨立專案，與 Twitch、YouTube 沒有關係。
