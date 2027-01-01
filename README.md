# Rillcast

**English** | [繁體中文](README.zh-TW.md)

Rillcast is a lightweight Windows desktop player for Twitch and YouTube live streams, written in Rust. It puts the stream, chat and the channels you follow in one window, without running a full browser tab.

> **Status:** early development, built for personal use. It works day to day, but expect rough edges and breaking changes. The interface is currently in Traditional Chinese only, so this guide gives the Chinese button labels where you need them.

## What you can do

| | Twitch | YouTube |
|---|---|---|
| Watch live streams | ✅ | ✅ by video ID |
| Live chat (read-only) | ✅ | – |
| Followed channels and live status | ✅ after sign-in | – |
| VOD playback and download | ✅ | – |
| Go-live notifications | ✅ | ✅ for channels you add |
| Channel points | ⚠️ needs a [web token](#optional-web-token) | – |

Rillcast plays ads as the platform delivers them: it does not block or skip them. It never follows a raid to another channel on its own.

## Quick start

You need Windows 10 or 11 (x64) and the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which Windows 11 already includes.

1. Download `Rillcast-v…-windows-x64.zip` from [Releases](https://github.com/meteorssky/Rillcast/releases).
2. Extract the whole folder and double-click `Rillcast.exe`. Nothing is installed.
3. At the top of the left sidebar, choose **Twitch** and type a channel name, the last part of its URL (`twitch.tv/<name>`). For YouTube, use the video ID of the live stream (`youtube.com/watch?v=<id>`).
4. Press **加入** (Add), then click the channel. If you do not see it, switch between the **已開播** (Live) and **未開播** (Offline) tabs.

You do not need an account to watch or to read Twitch chat.

The executable is not code-signed, so Windows SmartScreen may warn you the first time. Download it only from the page above; you can compare the file with the published `.sha256`.

## Build from source

**1. Install the prerequisites**

- [Rust](https://rustup.rs/), stable channel, with the Visual Studio C++ Build Tools it asks for
- [Node.js](https://nodejs.org/) LTS, used only to download the hls.js player library
- [Git](https://git-scm.com/)

**2. Get the code and run it**

```powershell
git clone https://github.com/meteorssky/Rillcast.git
cd Rillcast
npm ci --ignore-scripts --prefix experiments/webview
cargo run --release -p rillcast-app -- --mvp
```

The first build takes a few minutes. Run the last command from the repository root, and do not leave out `--mvp`: without it you get a playback test bench instead of the app.

**3. Package it (optional)**

With [Python](https://www.python.org/) 3.10 or later, this builds the same portable zip as the release page:

```powershell
python scripts/package_release.py dist
```

## Sign in to Twitch

Signing in adds the channels you follow that are live now.

1. Press **帳號登入** (Accounts), then **登入 Twitch** (Sign in to Twitch).
2. Your browser opens Twitch. Check that the code matches the one in Rillcast, then approve.
3. Return to Rillcast. It signs in by itself within a few seconds.

Rillcast uses Twitch's official device sign-in. It never sees your password, and it asks only for permission to read the channels you follow.

### Optional: web token

Channel points, Twitch's own notification bells and subscriber playback benefits are not available through the official sign-in. If you need them, open **進階（選用）：網頁權杖** (Advanced: web token) on the same page and follow the steps.

Treat this token like a password: anyone who has it can act as you on Twitch. Even with a token, Twitch may refuse to let Rillcast claim channel points.

## Everyday use

| To | Do this |
|---|---|
| Collapse the sidebar to avatars of live channels | `Ctrl+B` |
| Hide or show chat | `Ctrl+Shift+C` |
| Watch or download past broadcasts | **VOD** button above the player |
| Switch to a favourite channel whenever it goes live | ☆ next to the channel |
| Turn notifications on or off for a channel | Bell next to the channel; channels you follow on Twitch may use Twitch's setting instead |
| Inspect latency, dropped frames and codec | **診斷 HUD** (Diagnostics) button |

## Where your data lives

| Data | Standard | Portable |
|---|---|---|
| Settings, logs, downloaded VODs | `%APPDATA%\Rillcast` | `data\` next to the executable |
| Sign-in tokens | Windows Credential Manager | Windows Credential Manager |

Tokens are not written to the settings file, so a portable folder does not carry your sign-in to another PC. Rillcast has no server of its own and talks directly to Twitch and YouTube.

## Troubleshooting

| Problem | What to check |
|---|---|
| The window opens but nothing plays | `hls.min.js` was not found. Extract the whole zip; when running from source, run the `npm ci` command and start from the repository root. |
| You see a usage error or a test window | When running from source, start the app with `-- --mvp`. The release needs `portable.txt` next to the executable. |
| A Twitch channel stays offline or fails to load | Twitch may have changed something. Check `logs\rillcast.log` in the data folder. |
| A YouTube stream does not load | Use the video ID of a stream that is live now, not a channel name or handle. |
| No followed channels after sign-in | Only channels that are live appear. Press ↻ or wait for the next check (60 seconds by default). |

## Known limitations

- Chat is read-only and available for Twitch only. Third-party emotes (BTTV, FFZ, 7TV) are not supported.
- Some settings are placeholders with no effect yet: default quality, ad-transition strategy and version rollback. Use the quality menu above the player instead.
- Audio and video sync around ad breaks is still being measured and improved.
- Twitch and YouTube playback relies partly on undocumented interfaces, which can change without notice.

## How it works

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

The decisions that shape the code:

- **One owner for state.** Only the event loop changes app state. Network work runs on separate threads and sends results back; results for a channel you have already left are discarded.
- **Stream URLs stay out of the page.** The player only sees opaque addresses on a local proxy, which accepts a fixed list of upstream hosts.
- **Small footprint.** The app uses the WebView2 already in Windows, plain threads and WinHTTP. There is no Electron, Tauri or async runtime.

| Path | Responsibility |
|---|---|
| `app` | Desktop window, UI, playback state, local proxy |
| `core` | Shared models and interfaces, HTTP, credential storage |
| `twitch`, `youtube` | Platform integrations |
| `hls-loader` | Quality and codec selection |
| `emotes` | Chat emote expansion |
| `xtask`, `scripts`, `experiments` | Development and measurement tools |

## Development

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
node --test experiments/webview/g0-player.test.cjs experiments/webview/g0-rebuild.test.cjs
```

Automated tests use fake network responses, so they need no account. Files in `app/ui` are compiled into the executable; rebuild after changing them.

**If you distribute a fork,** register your own application in the [Twitch developer console](https://dev.twitch.tv/console/apps) with client type **Public**, and replace `CLIENT_ID` in `twitch/src/account.rs`. Twitch expects each application to use its own ID.

When reporting a bug, include your Windows version, the steps to reproduce it and the relevant log lines. Never post tokens, cookies or stream URLs.

## License

[Apache License 2.0](LICENSE). Rillcast is an independent project and is not affiliated with Twitch or YouTube.
