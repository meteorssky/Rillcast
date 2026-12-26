# Rillcast

以 Rust 開發的 Windows 桌面串流播放器，在單一視窗整合 Twitch 與 YouTube 的取流、播放與聊天。

這是個人自用專案，仍在開發中，不提供穩定性保證。

## 功能

- Twitch：直播與 VOD 播放、聊天室、追隨清單、頻道點數、開台通知
- YouTube：目前只支援取流播放
- 可攜模式：設定與紀錄存放在執行檔旁的 `data/`

## 使用原則

- 廣告照常播放，不跳過、不封鎖。
- 頻道下播後不會自動跟隨 raid。
- 登入權杖存放在 Windows Credential Manager。

## 系統需求

- Windows 10 / 11
- Microsoft Edge WebView2 Runtime
- 建置需要 Rust stable 與 Node.js

## 建置與執行

```powershell
npm ci --ignore-scripts --prefix experiments/webview   # 下載播放所需的 hls.min.js
cargo run --release -p rillcast-app -- --mvp           # 請從專案根目錄執行
```

`--portable` 會以可攜模式啟動。`hls.min.js` 也可以放在執行檔旁，或用環境變數 `RILLCAST_HLS_JS_PATH` 指定；找不到時程式仍會啟動，但無法播放。

## 開發

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
node --test experiments/webview/g0-player.test.cjs experiments/webview/g0-rebuild.test.cjs
python -m unittest discover -s scripts -p 'test_*.py'
```

| 目錄 | 內容 |
|---|---|
| `app` | 桌面程式與前端 UI |
| `core` | 共用模型與介面 |
| `twitch`、`youtube` | 各平台實作 |
| `hls-loader` | 畫質與 codec 選擇 |
| `emotes` | 聊天表情處理 |
| `xtask`、`scripts`、`experiments` | 量測與實驗工具 |

## 聲明

本專案與 Twitch、YouTube、Google 無任何關係，使用的部分介面並非官方公開 API，可能隨時失效。使用前請自行確認符合各平台的服務條款。

實作時參考了 [Streamlink](https://github.com/streamlink/streamlink)（BSD-2-Clause）的行為。播放使用 [hls.js](https://github.com/video-dev/hls.js)（Apache-2.0）。

## 授權

[Apache License 2.0](LICENSE)
