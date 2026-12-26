//! Unified MVP application window, event loop, and background workers.

#[cfg(windows)]
use crate::{app_state, auth, notifications, proxy, settings, vod, watchdog};

pub fn resolve_mvp_base_dir(
    portable: bool,
    exe_dir: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    if portable && let Some(dir) = exe_dir {
        return Ok(dir.join("data"));
    }
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is unavailable")?;
    Ok(std::path::PathBuf::from(appdata).join("Rillcast"))
}

pub fn is_same_local_origin(url: &str, base_url: &str) -> bool {
    let base = base_url.trim_end_matches('/');
    if url == base {
        return true;
    }
    let Some(rest) = url.strip_prefix(base) else {
        return false;
    };
    rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

#[cfg(windows)]
fn poll_and_maybe_claim_points(
    resolver: &rillcast_twitch::api::TwitchResolver<rillcast_core::http::WinHttpTransport>,
    channel_login: &str,
    auto_claim: bool,
) -> (
    Option<rillcast_twitch::api::ChannelPointsStatus>,
    Option<u64>,
) {
    let Ok(mut status) = resolver.fetch_channel_points(channel_login) else {
        return (None, None);
    };
    let mut claimed_amount = None;
    if auto_claim && let Some(claim_id) = status.available_claim_id.clone() {
        match resolver.claim_channel_points(&status.channel_id, &claim_id) {
            Ok(new_balance) => {
                let diff = new_balance.saturating_sub(status.balance);
                status.balance = new_balance;
                status.available_claim_id = None;
                status.claim_error = None;
                claimed_amount = (diff > 0).then_some(diff);
            }
            Err(err) => {
                status.claim_error = Some(err.to_string());
            }
        }
    }
    (Some(status), claimed_amount)
}

#[cfg(windows)]
fn eval_ui<T: serde::Serialize>(webview: &wry::WebView, method: &str, payload: &T) {
    if let Ok(json) = serde_json::to_string(payload) {
        let _ = webview.evaluate_script(&format!(
            "window.__RILLCAST_UI__ && window.__RILLCAST_UI__.{method}({json});"
        ));
    }
}

/// Deletes `platform`'s login cookies from the WebView2 profile shared by all windows, so that
/// reopening the login window does not silently restore the session. Returns the number deleted.
#[cfg(windows)]
fn clear_login_cookies(
    webview: &wry::WebView,
    platform: rillcast_core::platform::Platform,
) -> Result<usize, String> {
    let find = || -> Result<Vec<_>, String> {
        let mut cookies = webview.cookies().map_err(|e| e.to_string())?;
        cookies.retain(|c| {
            c.domain()
                .is_some_and(|d| auth::is_login_cookie_domain(platform, d))
        });
        Ok(cookies)
    };
    let cookies = find()?;
    let total = cookies.len();
    for mut cookie in cookies {
        webview.delete_cookie(&cookie).map_err(|e| e.to_string())?;
        // WebView2 matches the domain exactly, but `Cookie::domain` hides one leading dot, so the
        // call above only removes host-only cookies. Two dots make it pass ".example.com".
        if let Some(domain) = cookie.domain().map(|d| format!("..{d}")) {
            cookie.set_domain(domain);
            webview.delete_cookie(&cookie).map_err(|e| e.to_string())?;
        }
    }
    // Deletion is asynchronous, so allow it up to a second before reporting leftovers.
    for _ in 0..20 {
        if find()?.is_empty() {
            return Ok(total);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    match find()?.len() {
        0 => Ok(total),
        left => Err(format!("{left} of {total} login cookies remain")),
    }
}

#[cfg(windows)]
pub fn run_mvp(
    portable: bool,
    exe_dir: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    use app_state::{AppState, UiCommand};
    use rillcast_core::credentials::{CredentialStore, WindowsCredentialStore};
    use rillcast_core::platform::{
        ChannelId, ChatConnection, ChatEvent, Platform, PlatformStream, StreamResolver,
        StreamStatus,
    };
    use rillcast_hls_loader::CodecPreference;
    use rillcast_twitch::api::TwitchResolver;
    use rillcast_twitch::irc::TwitchIrcClient;
    use rillcast_youtube::YouTubeResolver;
    use std::collections::HashMap;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };
    use tao::{
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        window::WindowBuilder,
    };
    use wry::{WebContext, WebViewBuilder};

    #[derive(Debug)]
    enum MvpEvent {
        UiIpc(String),
        CheckLoginCookies(Platform),
        PollLiveStatus,
        LiveUpdates(Vec<rillcast_core::platform::ChannelState>),
        VodsLoaded {
            channel: String,
            result: Result<Vec<rillcast_twitch::api::TwitchVodInfo>, String>,
        },
        VodDownloadProgress(vod::VodDownloadProgress),
        VodDownloadFinished {
            vod_id: String,
            result: Result<String, String>,
        },
        ChannelPointsUpdated {
            seq: u64,
            status: Option<rillcast_twitch::api::ChannelPointsStatus>,
            claimed_amount: Option<u64>,
        },
        PollLog {
            level: &'static str,
            message: String,
        },
        /// Official Twitch notification settings (`login -> bell on`) for polled channels.
        OfficialNotify(std::collections::HashMap<String, bool>),
        StreamResolved {
            seq: u64,
            stream: PlatformStream,
        },
        StreamFailed {
            seq: u64,
            channel: ChannelId,
            offline: bool,
            reason: String,
        },
        ChatEvents {
            seq: u64,
            events: Vec<ChatEvent>,
        },
        ChannelProfileLoaded {
            seq: u64,
            result: Result<rillcast_twitch::api::TwitchChannelProfile, String>,
        },
    }

    fn spawn_channel_activation(
        active: ChannelId,
        generation: &Arc<AtomicU64>,
        proxy: &tao::event_loop::EventLoopProxy<MvpEvent>,
        state: &app_state::AppState,
        credentials: &dyn CredentialStore,
    ) {
        let seq = generation.fetch_add(1, Ordering::SeqCst) + 1;
        let gen_ref = Arc::clone(generation);
        let worker_proxy = proxy.clone();
        let remote_cfg = state.remote_config.clone();
        let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
        let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
        let yt_cookie = credentials.get(auth::KEY_YOUTUBE_COOKIE).ok().flatten();
        let auto_claim = state.preferences.auto_claim_channel_points;
        std::thread::spawn(move || {
            let mut stream_offline = false;
            let resolved = match active.platform {
                Platform::Twitch => {
                    let resolver = TwitchResolver::new(remote_cfg.twitch.clone())
                        .with_tokens(oauth.clone(), integrity.clone());
                    if oauth.is_some() {
                        let (status, claimed_amount) =
                            poll_and_maybe_claim_points(&resolver, &active.id, auto_claim);
                        let _ = worker_proxy.send_event(MvpEvent::ChannelPointsUpdated {
                            seq,
                            status,
                            claimed_amount,
                        });
                    } else {
                        let _ = worker_proxy.send_event(MvpEvent::ChannelPointsUpdated {
                            seq,
                            status: None,
                            claimed_amount: None,
                        });
                    }
                    resolver.resolve_stream(&active.id)
                }
                Platform::YouTube => YouTubeResolver::new(remote_cfg.youtube.clone())
                    .with_cookie(yt_cookie)
                    .resolve_stream(&active.id),
            };
            match resolved {
                Ok(stream) => {
                    let _ = worker_proxy.send_event(MvpEvent::StreamResolved { seq, stream });
                }
                Err(err) => {
                    let offline = matches!(err, rillcast_core::platform::PlatformError::Offline);
                    stream_offline = offline;
                    let _ = worker_proxy.send_event(MvpEvent::StreamFailed {
                        seq,
                        channel: active.clone(),
                        offline,
                        reason: err.to_string(),
                    });
                }
            }
            if stream_offline {
                // Offline channels get no chat connection and no retry loop; show profile instead.
                if active.platform == Platform::Twitch {
                    let result = TwitchResolver::new(remote_cfg.twitch.clone())
                        .with_tokens(oauth.clone(), integrity.clone())
                        .fetch_channel_profile(&active.id)
                        .map_err(|e| e.to_string());
                    let _ = worker_proxy.send_event(MvpEvent::ChannelProfileLoaded { seq, result });
                }
                return;
            }
            if active.platform == Platform::Twitch {
                let mut backoff = rillcast_core::reconnect::BackoffPolicy::default();
                while gen_ref.load(Ordering::SeqCst) == seq {
                    let mut irc = TwitchIrcClient::new(remote_cfg.twitch.clone());
                    if irc.connect_live(&active.id).is_ok() {
                        backoff.reset();
                        while gen_ref.load(Ordering::SeqCst) == seq {
                            match irc.read_live_frame() {
                                Ok(true) => {
                                    if let Ok(events) = irc.poll_events()
                                        && !events.is_empty()
                                    {
                                        let _ = worker_proxy
                                            .send_event(MvpEvent::ChatEvents { seq, events });
                                    }
                                }
                                _ => break,
                            }
                        }
                    }
                    if gen_ref.load(Ordering::SeqCst) != seq || backoff.attempts() >= 5 {
                        break;
                    }
                    std::thread::sleep(backoff.next_delay());
                }
            }
        });
    }

    /// Stops chat and playback for the active channel after it went offline and loads its
    /// profile. Bumping `generation` makes the chat thread exit and drops stale results.
    fn disconnect_for_offline(
        active: &ChannelId,
        generation: &Arc<AtomicU64>,
        webview: &wry::WebView,
        proxy: &tao::event_loop::EventLoopProxy<MvpEvent>,
        state: &app_state::AppState,
        credentials: &dyn CredentialStore,
    ) {
        let seq = generation.fetch_add(1, Ordering::SeqCst) + 1;
        state.logger.log(
            "INFO",
            &format!(
                "{} went offline: chat disconnected and playback stopped (seq {seq})",
                active.id
            ),
        );
        let _ = webview.evaluate_script(
            "window.__RILLCAST_UI__ && window.__RILLCAST_UI__.stopPlayback && window.__RILLCAST_UI__.stopPlayback();",
        );
        if active.platform == Platform::Twitch {
            let remote_cfg = state.remote_config.twitch.clone();
            let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
            let login = active.id.clone();
            let worker_proxy = proxy.clone();
            std::thread::spawn(move || {
                let result = TwitchResolver::new(remote_cfg)
                    .with_tokens(oauth, None)
                    .fetch_channel_profile(&login)
                    .map_err(|e| e.to_string());
                let _ = worker_proxy.send_event(MvpEvent::ChannelProfileLoaded { seq, result });
            });
        }
    }

    fn active_status(state: &app_state::AppState) -> Option<(ChannelId, StreamStatus)> {
        let active = state.active_channel.clone()?;
        let status = state
            .channels
            .iter()
            .find(|c| c.channel == active)
            .map(|c| c.status)?;
        Some((active, status))
    }

    struct LoginSession {
        platform: Platform,
        window: tao::window::Window,
        webview: wry::WebView,
    }

    let base_dir = resolve_mvp_base_dir(portable, exe_dir)?;
    if portable {
        std::fs::create_dir_all(&base_dir)?;
    }
    let existing = settings::read(&base_dir.join("settings.json"))?;
    let allow_hevc = existing
        .as_ref()
        .and_then(|s| s.pointer("/capabilities/hevc/supported"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let codec_pref = if allow_hevc {
        CodecPreference::AllowHevc
    } else {
        CodecPreference::ForceAvcFallback
    };

    let settings_path = base_dir.join("settings.json");
    let mut state = AppState::new(base_dir.join("logs").join("rillcast.log"), codec_pref);
    state.settings_path = settings_path.display().to_string();
    if let Ok(prefs) = settings::load_preferences(&settings_path) {
        state.apply_preferences(prefs);
    }
    state.logger.log("INFO", "starting Rillcast MVP window");
    state.environment = crate::env::detect();
    state.logger.log("INFO", &state.environment.summary());
    let credentials = WindowsCredentialStore::default();
    state.sync_auth_status(&credentials);
    // Earlier versions stored a Twitch cookie header that nothing reads.
    if let Err(err) = auth::delete_credential(&credentials, auth::KEY_TWITCH_COOKIE) {
        state.logger.log("WARN", &err.to_string());
    }
    let generation = Arc::new(AtomicU64::new(0));
    let poll_secs = Arc::new(AtomicU64::new(state.preferences.poll_interval_secs));
    let poll_in_flight = Arc::new(AtomicBool::new(false));
    // Counts polls: every 10th poll refreshes the official setting of all followed channels,
    // other polls only those that are live (the ones that can trigger a notification).
    let poll_counter = Arc::new(AtomicU64::new(0));
    // Set after a failed lookup so a persistent failure is logged once, not every poll.
    let notify_lookup_failed = Arc::new(AtomicBool::new(false));

    let html = include_str!("../ui/index.html")
        .replace(
            "<style id=\"rillcast-styles\"></style>",
            &format!("<style>{}</style>", include_str!("../ui/styles.css")),
        )
        .replace(
            "<script id=\"rillcast-app-script\"></script>",
            &format!("<script>{}</script>", include_str!("../ui/app.js")),
        );
    let proxy_server = proxy::LocalHlsProxy::start(html)?;
    let proxy_base_url = proxy_server.base_url();
    let mvp_url = format!("{proxy_base_url}/");

    let event_loop = EventLoopBuilder::<MvpEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let ipc_proxy = proxy.clone();
    let nav_base = proxy_base_url.clone();
    let ipc_base = proxy_base_url;
    let window = WindowBuilder::new()
        .with_title("Rillcast")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .with_visible(true)
        .build(&event_loop)?;
    let mut web_context = if portable {
        let wv_dir = base_dir.join("webview2");
        std::fs::create_dir_all(&wv_dir)?;
        Some(WebContext::new(Some(wv_dir)))
    } else {
        None
    };
    let builder = match web_context.as_mut() {
        Some(ctx) => WebViewBuilder::new_with_web_context(ctx),
        None => WebViewBuilder::new(),
    };
    let webview = builder
        .with_url(&mvp_url)
        .with_navigation_handler(move |url| is_same_local_origin(&url, &nav_base))
        .with_ipc_handler(move |req| {
            let origin_uri = req.uri().to_string();
            if is_same_local_origin(&origin_uri, &ipc_base) {
                let _ = ipc_proxy.send_event(MvpEvent::UiIpc(req.body().clone()));
            }
        })
        .build(&window)?;

    eval_ui(&webview, "applySnapshot", &state.snapshot());

    let mut login_session: Option<LoginSession> = None;
    let mut playback_watchdog = watchdog::PlaybackWatchdog::default();
    let mut vod_downloads: HashMap<String, Arc<AtomicBool>> = HashMap::new();
    let downloads_dir = base_dir.join("downloads");
    let shutting_down = Arc::new(AtomicBool::new(false));

    let poll_proxy = proxy.clone();
    let poll_secs_bg = Arc::clone(&poll_secs);
    let poll_shutdown = Arc::clone(&shutting_down);
    std::thread::spawn(move || {
        for _ in 0..3 {
            if poll_shutdown.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        while !poll_shutdown.load(Ordering::Acquire) {
            if poll_proxy.send_event(MvpEvent::PollLiveStatus).is_err() {
                break;
            }
            let secs = poll_secs_bg.load(Ordering::Relaxed).clamp(15, 600);
            for _ in 0..secs {
                if poll_shutdown.load(Ordering::Acquire) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    });

    event_loop.run(move |event, elwt, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(MvpEvent::UiIpc(body)) => {
                let Ok(cmd) = serde_json::from_str::<UiCommand>(&body) else {
                    return;
                };
                if let UiCommand::LoginPlatform { platform } = cmd {
                    login_session = None;
                    let (title, login_url) = match platform {
                        Platform::Twitch => ("登入 Twitch - Rillcast", auth::TWITCH_LOGIN_URL),
                        Platform::YouTube => ("登入 YouTube - Rillcast", auth::YOUTUBE_LOGIN_URL),
                    };
                    match WindowBuilder::new()
                        .with_title(title)
                        .with_inner_size(tao::dpi::LogicalSize::new(840.0, 720.0))
                        .with_visible(true)
                        .build(elwt)
                    {
                        Ok(login_win) => {
                            let login_proxy = proxy.clone();
                            let login_builder = match web_context.as_mut() {
                                Some(ctx) => WebViewBuilder::new_with_web_context(ctx),
                                None => WebViewBuilder::new(),
                            };
                            match login_builder
                                .with_url(login_url)
                                .with_on_page_load_handler(move |ev, _url| {
                                    if matches!(ev, wry::PageLoadEvent::Finished) {
                                        let _ = login_proxy
                                            .send_event(MvpEvent::CheckLoginCookies(platform));
                                    }
                                })
                                .build(&login_win)
                            {
                                Ok(login_wv) => {
                                    login_session = Some(LoginSession {
                                        platform,
                                        window: login_win,
                                        webview: login_wv,
                                    });
                                    state
                                        .logger
                                        .log("INFO", &format!("opened login window for {platform:?}"));
                                }
                                Err(err) => {
                                    state
                                        .logger
                                        .log("WARN", &format!("failed to create login webview: {err}"));
                                }
                            }
                        }
                        Err(err) => {
                            state
                                .logger
                                .log("WARN", &format!("failed to create login window: {err}"));
                        }
                    }
                    return;
                }

                match &cmd {
                    UiCommand::Ready => {
                        eval_ui(&webview, "applySnapshot", &state.snapshot());
                        if state.twitch_logged_in {
                            let _ = proxy.send_event(MvpEvent::PollLiveStatus);
                        }
                        return;
                    }
                    UiCommand::PlaybackAnomaly { reason } => {
                        let Some(active) = state.active_channel.clone() else {
                            state.logger.log(
                                "INFO",
                                &format!("playback anomaly ignored: no active channel (reason: {reason})"),
                            );
                            return;
                        };
                        let status = state
                            .channels
                            .iter()
                            .find(|c| c.channel == active)
                            .map(|c| c.status);
                        if status == Some(StreamStatus::Offline) {
                            state.logger.log(
                                "INFO",
                                &format!(
                                    "playback anomaly ignored for {}: channel marked offline (reason: {reason})",
                                    active.id
                                ),
                            );
                            return;
                        }
                        let now = std::time::Instant::now();
                        match playback_watchdog.request_restart(now) {
                            watchdog::RestartDecision::Allow {
                                attempt_in_window,
                                max_in_window,
                            } => {
                                let (allowed, throttled) = playback_watchdog.totals();
                                state.logger.log(
                                    "WARN",
                                    &format!(
                                        "playback watchdog restarting {} (reason: {}; status: {status:?}; attempt {attempt_in_window}/{max_in_window} in 5m; lifetime allowed={allowed} throttled={throttled})",
                                        active.id, reason
                                    ),
                                );
                                spawn_channel_activation(
                                    active,
                                    &generation,
                                    &proxy,
                                    &state,
                                    &credentials,
                                );
                            }
                            watchdog::RestartDecision::Throttled { wait_secs, reason: kind } => {
                                if let Some(suppressed) = playback_watchdog.take_throttle_log(now) {
                                    let (allowed, throttled) = playback_watchdog.totals();
                                    let level = if kind == "window_cap" { "WARN" } else { "INFO" };
                                    state.logger.log(
                                        level,
                                        &format!(
                                            "playback watchdog throttled restart for {} ({kind}, retry after {wait_secs}s; anomaly: {reason}; status: {status:?}; lifetime allowed={allowed} throttled={throttled}; {suppressed} similar lines suppressed)",
                                            active.id
                                        ),
                                    );
                                }
                            }
                        }
                        return;
                    }
                    UiCommand::FetchVods { channel } => {
                        let channel_clean = channel.trim().to_string();
                        let remote_cfg = state.remote_config.twitch.clone();
                        let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
                        let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
                        let worker_proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let res = TwitchResolver::new(remote_cfg)
                                .with_tokens(oauth, integrity)
                                .fetch_channel_vods(&channel_clean)
                                .map_err(|e| e.to_string());
                            let _ = worker_proxy.send_event(MvpEvent::VodsLoaded {
                                channel: channel_clean,
                                result: res,
                            });
                        });
                        return;
                    }
                    UiCommand::PlayVod { vod_id } => {
                        let vod_id_clean = vod_id.trim().to_string();
                        let seq = generation.fetch_add(1, Ordering::SeqCst) + 1;
                        let remote_cfg = state.remote_config.twitch.clone();
                        let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
                        let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
                        let worker_proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let res = TwitchResolver::new(remote_cfg)
                                .with_tokens(oauth, integrity)
                                .resolve_vod(&vod_id_clean);
                            match res {
                                Ok(stream) => {
                                    let _ = worker_proxy
                                        .send_event(MvpEvent::StreamResolved { seq, stream });
                                }
                                Err(err) => {
                                    let _ = worker_proxy.send_event(MvpEvent::StreamFailed {
                                        seq,
                                        channel: ChannelId::new(
                                            Platform::Twitch,
                                            format!("vod:{vod_id_clean}"),
                                        ),
                                        offline: false,
                                        reason: err.to_string(),
                                    });
                                }
                            }
                        });
                        return;
                    }
                    UiCommand::DownloadVod { vod_id, title } => {
                        let vod_id_clean = vod_id.trim().to_string();
                        if vod_downloads.contains_key(&vod_id_clean) {
                            return;
                        }
                        let cancel_flag = Arc::new(AtomicBool::new(false));
                        vod_downloads.insert(vod_id_clean.clone(), Arc::clone(&cancel_flag));
                        let vod_title = title.clone();
                        let remote_cfg = state.remote_config.twitch.clone();
                        let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
                        let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
                        let pref_quality = state.preferred_quality.clone();
                        let dl_dir = downloads_dir.clone();
                        let worker_proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let resolver = TwitchResolver::new(remote_cfg)
                                .with_tokens(oauth, integrity);
                            let res = vod::download_vod(
                                &resolver,
                                &vod_id_clean,
                                &vod_title,
                                pref_quality.as_deref(),
                                &dl_dir,
                                &cancel_flag,
                                |progress| {
                                    let _ = worker_proxy
                                        .send_event(MvpEvent::VodDownloadProgress(progress));
                                },
                            )
                            .map(|p| p.display().to_string())
                            .map_err(|e| e.to_string());
                            let _ = worker_proxy.send_event(MvpEvent::VodDownloadFinished {
                                vod_id: vod_id_clean,
                                result: res,
                            });
                        });
                        return;
                    }
                    UiCommand::CancelVodDownload { vod_id } => {
                        if let Some(flag) = vod_downloads.get(vod_id.trim()) {
                            flag.store(true, Ordering::Relaxed);
                        }
                        return;
                    }
                    UiCommand::ClaimChannelPoints {
                        channel_id,
                        claim_id,
                    } => {
                        let ch_id = channel_id.clone();
                        let cl_id = claim_id.clone();
                        let active_login = state
                            .active_channel
                            .as_ref()
                            .filter(|c| c.platform == Platform::Twitch)
                            .map(|c| c.id.clone())
                            .unwrap_or_default();
                        let remote_cfg = state.remote_config.twitch.clone();
                        let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
                        let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
                        let seq = generation.load(Ordering::SeqCst);
                        let worker_proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let resolver = TwitchResolver::new(remote_cfg)
                                .with_tokens(oauth, integrity);
                            match resolver.claim_channel_points(&ch_id, &cl_id) {
                                Ok(new_balance) => {
                                    let status = resolver
                                        .fetch_channel_points(&active_login)
                                        .map(|mut s| {
                                            s.balance = new_balance;
                                            s.available_claim_id = None;
                                            s.claim_error = None;
                                            s
                                        })
                                        .unwrap_or(rillcast_twitch::api::ChannelPointsStatus {
                                            channel_id: ch_id,
                                            channel_login: active_login,
                                            balance: new_balance,
                                            available_claim_id: None,
                                            watch_streak: None,
                                            claim_error: None,
                                        });
                                    let _ = worker_proxy.send_event(MvpEvent::ChannelPointsUpdated {
                                        seq,
                                        status: Some(status),
                                        claimed_amount: None,
                                    });
                                }
                                Err(err) => {
                                    let err_msg = err.to_string();
                                    let status = match resolver.fetch_channel_points(&active_login)
                                    {
                                        Ok(mut s) => {
                                            s.claim_error = Some(err_msg.clone());
                                            s
                                        }
                                        Err(_) => rillcast_twitch::api::ChannelPointsStatus {
                                            channel_id: ch_id,
                                            channel_login: active_login,
                                            balance: 0,
                                            available_claim_id: Some(cl_id),
                                            watch_streak: None,
                                            claim_error: Some(err_msg.clone()),
                                        },
                                    };
                                    let _ = worker_proxy.send_event(MvpEvent::ChannelPointsUpdated {
                                        seq,
                                        status: Some(status),
                                        claimed_amount: None,
                                    });
                                }
                            }
                        });
                        return;
                    }
                    UiCommand::RefreshFollowed => {
                        let _ = proxy.send_event(MvpEvent::PollLiveStatus);
                        return;
                    }
                    _ => {}
                }

                let prev_active = state.active_channel.clone();
                let prev_prefs = state.preferences.clone();
                let prev_twitch_auth = state.twitch_logged_in;
                let logout = match &cmd {
                    UiCommand::LogoutPlatform { platform } => Some(*platform),
                    UiCommand::ClearTwitchToken => Some(Platform::Twitch),
                    _ => None,
                };
                if let Err(err) = state.handle_command(cmd, &credentials) {
                    state.logger.log("WARN", &err);
                }
                if let Some(platform) = logout {
                    // An open login window could capture the old session again.
                    if login_session
                        .as_ref()
                        .is_some_and(|s| s.platform == platform)
                    {
                        login_session = None;
                    }
                    match clear_login_cookies(&webview, platform) {
                        Ok(count) => state.logger.log(
                            "INFO",
                            &format!("cleared {count} {platform:?} login cookies from WebView2"),
                        ),
                        Err(err) => state.logger.log(
                            "WARN",
                            &format!("failed to clear {platform:?} login cookies: {err}"),
                        ),
                    }
                }
                if !prev_twitch_auth && state.twitch_logged_in {
                    let _ = proxy.send_event(MvpEvent::PollLiveStatus);
                }
                if state.preferences != prev_prefs {
                    poll_secs.store(state.preferences.poll_interval_secs, Ordering::Relaxed);
                    if let Err(err) = settings::save_preferences(&settings_path, &state.preferences)
                    {
                        state
                            .logger
                            .log("WARN", &format!("failed to save preferences: {err}"));
                    }
                }
                if state.active_channel != prev_active
                    && let Some(active) = state.active_channel.clone()
                {
                    let cleared = playback_watchdog.reset();
                    state.logger.log(
                        "INFO",
                        &format!(
                            "channel activated: {} (watchdog history cleared: {cleared})",
                            active.id
                        ),
                    );
                    spawn_channel_activation(active, &generation, &proxy, &state, &credentials);
                }
                eval_ui(&webview, "applySnapshot", &state.snapshot());
            }
            Event::UserEvent(MvpEvent::StreamResolved { seq, stream })
                if seq == generation.load(Ordering::SeqCst) =>
            {
                if let Some(ch) = state
                    .channels
                    .iter_mut()
                    .find(|c| c.channel == stream.channel)
                {
                    ch.status = if stream.is_live {
                        StreamStatus::Live
                    } else {
                        StreamStatus::Offline
                    };
                }
                state.logger.log(
                    "INFO",
                    &format!(
                        "stream resolved for {} (live: {}, variants: {})",
                        stream.channel.id,
                        stream.is_live,
                        stream.variants.len()
                    ),
                );
                if let Some(proxied_url) = proxy_server.register_source(stream.master_source.url) {
                    if let (Ok(url_json), Ok(vars_json)) = (
                        serde_json::to_string(&proxied_url),
                        serde_json::to_string(&stream.variants),
                    ) {
                        let _ = webview.evaluate_script(&format!(
                            "window.__RILLCAST_UI__ && window.__RILLCAST_UI__.loadStream({url_json}, {vars_json});"
                        ));
                    }
                } else {
                    state
                        .logger
                        .log("WARN", "rejected stream URL outside allowed CDN hosts");
                }
                eval_ui(&webview, "applySnapshot", &state.snapshot());
            }
            Event::UserEvent(MvpEvent::StreamFailed {
                seq,
                channel,
                offline,
                reason,
            }) if seq == generation.load(Ordering::SeqCst) => {
                if let Some(ch) = state.channels.iter_mut().find(|c| c.channel == channel) {
                    ch.status = if offline {
                        StreamStatus::Offline
                    } else {
                        StreamStatus::Unknown
                    };
                }
                state.logger.log("WARN", &reason);
                eval_ui(&webview, "applySnapshot", &state.snapshot());
            }
            Event::UserEvent(MvpEvent::ChannelProfileLoaded { seq, result })
                if seq == generation.load(Ordering::SeqCst) =>
            {
                match result {
                    Ok(profile) => {
                        state.logger.log(
                            "INFO",
                            &format!("loaded offline profile for {}", profile.login),
                        );
                        eval_ui(&webview, "applyChannelProfile", &profile);
                    }
                    Err(err) => {
                        state
                            .logger
                            .log("WARN", &format!("failed to load channel profile: {err}"));
                    }
                }
            }
            Event::UserEvent(MvpEvent::ChannelProfileLoaded { seq, .. }) => {
                state.logger.log(
                    "INFO",
                    &format!(
                        "ignored stale channel profile (seq {seq}, current {})",
                        generation.load(Ordering::SeqCst)
                    ),
                );
            }
            Event::UserEvent(MvpEvent::StreamResolved { seq, stream }) => {
                state.logger.log(
                    "INFO",
                    &format!(
                        "ignored stale stream result for {} (seq {seq}, current {})",
                        stream.channel.id,
                        generation.load(Ordering::SeqCst)
                    ),
                );
            }
            Event::UserEvent(MvpEvent::StreamFailed {
                seq,
                channel,
                reason,
                ..
            }) => {
                state.logger.log(
                    "INFO",
                    &format!(
                        "ignored stale stream failure for {} (seq {seq}, current {}): {reason}",
                        channel.id,
                        generation.load(Ordering::SeqCst)
                    ),
                );
            }
            Event::UserEvent(MvpEvent::ChatEvents { seq, events })
                if seq == generation.load(Ordering::SeqCst) =>
            {
                let before = active_status(&state);
                for ev in events {
                    let normalized = state.apply_chat_event(ev);
                    eval_ui(&webview, "appendChatEvent", &normalized);
                }
                if let Some((active, StreamStatus::Live)) = before
                    && active_status(&state)
                        .is_some_and(|(a, st)| a == active && st == StreamStatus::Offline)
                {
                    disconnect_for_offline(
                        &active,
                        &generation,
                        &webview,
                        &proxy,
                        &state,
                        &credentials,
                    );
                    eval_ui(&webview, "applySnapshot", &state.snapshot());
                }
            }
            Event::UserEvent(MvpEvent::CheckLoginCookies(platform)) => {
                let mut captured = false;
                if let Some(session) = login_session.as_ref()
                    && session.platform == platform
                    && let Ok(cookies) = session.webview.cookies_for_url(match platform {
                        Platform::Twitch => auth::TWITCH_COOKIE_URL,
                        Platform::YouTube => auth::YOUTUBE_COOKIE_URL,
                    })
                {
                    let pairs: Vec<(String, String)> = cookies
                        .into_iter()
                        .map(|c| (c.name().to_string(), c.value().to_string()))
                        .collect();
                    match platform {
                        Platform::Twitch => {
                            if let Some(extracted) = auth::extract_twitch_auth(&pairs) {
                                if let Err(err) = auth::save_twitch_auth(&credentials, &extracted) {
                                    state.logger.log("WARN", &err.to_string());
                                } else {
                                    state.twitch_logged_in = true;
                                    state
                                        .logger
                                        .log("INFO", "captured Twitch auth token");
                                    captured = true;
                                }
                            }
                        }
                        Platform::YouTube => {
                            if let Some(cookie) = auth::extract_youtube_cookie(&pairs) {
                                if let Err(err) = auth::save_youtube_cookie(&credentials, &cookie) {
                                    state.logger.log("WARN", &err.to_string());
                                } else {
                                    state.youtube_logged_in = true;
                                    state.logger.log("INFO", "captured YouTube session cookies");
                                    captured = true;
                                }
                            }
                        }
                    }
                }
                if captured {
                    login_session = None;
                    let _ = proxy.send_event(MvpEvent::PollLiveStatus);
                    eval_ui(&webview, "applySnapshot", &state.snapshot());
                }
            }
            Event::UserEvent(MvpEvent::PollLiveStatus) => {
                if (state.channels.is_empty() && !state.twitch_logged_in)
                    || poll_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                        .is_err()
                {
                    return;
                }
                let seq = generation.load(Ordering::SeqCst);
                let poll_flag = Arc::clone(&poll_in_flight);
                let poll_n = poll_counter.fetch_add(1, Ordering::Relaxed);
                let lookup_failed = Arc::clone(&notify_lookup_failed);
                let channels: Vec<ChannelId> =
                    state.channels.iter().map(|c| c.channel.clone()).collect();
                let remote_cfg = state.remote_config.clone();
                let oauth = credentials.get(auth::KEY_TWITCH_OAUTH).ok().flatten();
                let integrity = credentials.get(auth::KEY_TWITCH_INTEGRITY).ok().flatten();
                let yt_cookie = credentials.get(auth::KEY_YOUTUBE_COOKIE).ok().flatten();
                let active_twitch = state
                    .active_channel
                    .as_ref()
                    .filter(|c| c.platform == Platform::Twitch)
                    .map(|c| c.id.clone());
                let auto_claim = state.preferences.auto_claim_channel_points;
                let worker_proxy = proxy.clone();
                std::thread::spawn(move || {
                    struct ResetFlag(Arc<AtomicBool>);
                    impl Drop for ResetFlag {
                        fn drop(&mut self) {
                            self.0.store(false, Ordering::Release);
                        }
                    }
                    let _reset = ResetFlag(poll_flag);

                    let mut updates = Vec::new();
                    let twitch_resolver = TwitchResolver::new(remote_cfg.twitch.clone())
                        .with_tokens(oauth.clone(), integrity.clone());
                    if oauth.is_some()
                        && let Some(ref active_login) = active_twitch
                    {
                        let (status, claimed_amount) =
                            poll_and_maybe_claim_points(&twitch_resolver, active_login, auto_claim);
                        if status.is_some() {
                            let _ = worker_proxy.send_event(MvpEvent::ChannelPointsUpdated {
                                seq,
                                status,
                                claimed_amount,
                            });
                        }
                    }
                    if oauth.is_some() {
                        match twitch_resolver.fetch_followed_live() {
                            Ok(followed_live) => updates.extend(followed_live),
                            Err(err) => {
                                let _ = worker_proxy.send_event(MvpEvent::PollLog {
                                    level: "WARN",
                                    message: format!("followed live poll failed: {err}"),
                                });
                            }
                        }
                    }
                    let yt_resolver =
                        YouTubeResolver::new(remote_cfg.youtube.clone()).with_cookie(yt_cookie);
                    for ch in channels {
                        if updates.iter().any(|u| u.channel == ch) {
                            continue;
                        }
                        let res = match ch.platform {
                            Platform::Twitch => twitch_resolver.channel_state(&ch.id),
                            Platform::YouTube => yt_resolver.channel_state(&ch.id),
                        };
                        match res {
                            Ok(st) => updates.push(st),
                            Err(err) => {
                                let _ = worker_proxy.send_event(MvpEvent::PollLog {
                                    level: "WARN",
                                    message: format!("channel poll failed for {}: {err}", ch.id),
                                });
                            }
                        }
                    }
                    if oauth.is_some() {
                        let refresh_all = poll_n.is_multiple_of(10);
                        let logins: Vec<String> = updates
                            .iter()
                            .filter(|u| {
                                u.channel.platform == Platform::Twitch
                                    && (refresh_all || u.status == StreamStatus::Live)
                            })
                            .map(|u| u.channel.id.clone())
                            .collect();
                        if !logins.is_empty() {
                            match twitch_resolver.fetch_notification_settings(&logins) {
                                Ok(settings) => {
                                    lookup_failed.store(false, Ordering::Relaxed);
                                    // Sent before LiveUpdates so the decision sees fresh data.
                                    let _ = worker_proxy.send_event(MvpEvent::OfficialNotify(settings));
                                }
                                Err(err) => {
                                    if !lookup_failed.swap(true, Ordering::Relaxed) {
                                        let _ = worker_proxy.send_event(MvpEvent::PollLog {
                                            level: "WARN",
                                            message: format!(
                                                "official Twitch notification settings lookup failed (using local bells): {err}"
                                            ),
                                        });
                                    }
                                }
                            }
                        }
                    }
                    if !updates.is_empty() {
                        let _ = worker_proxy.send_event(MvpEvent::LiveUpdates(updates));
                    }
                });
            }
            Event::UserEvent(MvpEvent::PollLog { level, message }) => {
                state.logger.log(level, &message);
            }
            Event::UserEvent(MvpEvent::OfficialNotify(settings)) => {
                let before = state.official_notify.clone();
                state.apply_official_notify(settings);
                if state.official_notify != before {
                    eval_ui(&webview, "applySnapshot", &state.snapshot());
                }
            }
            Event::UserEvent(MvpEvent::LiveUpdates(updates)) => {
                let before = active_status(&state);
                let outcome = state.process_channel_updates(updates);
                if let Some((active, StreamStatus::Live)) = before
                    && active_status(&state)
                        .is_some_and(|(a, st)| a == active && st == StreamStatus::Offline)
                {
                    disconnect_for_offline(
                        &active,
                        &generation,
                        &webview,
                        &proxy,
                        &state,
                        &credentials,
                    );
                }
                for alert in outcome.notifications {
                    let title_text = format!("{} 開台了！", alert.display_name);
                    let body_text = if alert.title.is_empty() {
                        format!("{:?} 直播中", alert.channel.platform)
                    } else {
                        alert.title.clone()
                    };
                    if state.preferences.windows_toast_enabled {
                        notifications::send_windows_toast(&title_text, &body_text);
                    }
                    if state.preferences.in_app_toast_enabled {
                        eval_ui(&webview, "pushLiveNotification", &alert);
                    }
                }
                if let Some(target) = outcome.auto_switch_to
                    && state
                        .handle_command(
                            UiCommand::SelectChannel {
                                platform: target.platform,
                                id: target.id.clone(),
                            },
                            &credentials,
                        )
                        .is_ok()
                {
                    state.logger.log(
                        "INFO",
                        &format!("auto-switched to default live channel: {}", target.id),
                    );
                    let cleared = playback_watchdog.reset();
                    state.logger.log(
                        "INFO",
                        &format!("watchdog history cleared by auto-switch: {cleared}"),
                    );
                    spawn_channel_activation(target, &generation, &proxy, &state, &credentials);
                }
                eval_ui(&webview, "applySnapshot", &state.snapshot());
            }
            Event::UserEvent(MvpEvent::VodsLoaded { channel, result }) => {
                let payload = match result {
                    Ok(vods) => serde_json::json!({ "channel": channel, "vods": vods }),
                    Err(err) => serde_json::json!({ "channel": channel, "error": err, "vods": [] }),
                };
                eval_ui(&webview, "applyVods", &payload);
            }
            Event::UserEvent(MvpEvent::VodDownloadProgress(progress)) => {
                eval_ui(&webview, "updateVodDownload", &progress);
            }
            Event::UserEvent(MvpEvent::VodDownloadFinished { vod_id, result }) => {
                vod_downloads.remove(&vod_id);
                let payload = match result {
                    Ok(path) => serde_json::json!({
                        "vod_id": vod_id,
                        "status": "completed",
                        "output_path": path,
                    }),
                    Err(err) => serde_json::json!({
                        "vod_id": vod_id,
                        "status": "error",
                        "error": err,
                    }),
                };
                eval_ui(&webview, "updateVodDownload", &payload);
            }
            Event::UserEvent(MvpEvent::ChannelPointsUpdated {
                seq,
                status,
                claimed_amount,
            }) if seq == generation.load(Ordering::SeqCst) => {
                let payload = serde_json::json!({
                    "status": status,
                    "claimed_amount": claimed_amount,
                });
                eval_ui(&webview, "updateChannelPoints", &payload);
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if login_session
                    .as_ref()
                    .is_some_and(|s| s.window.id() == window_id)
                {
                    login_session = None;
                } else if window_id == window.id() {
                    shutting_down.store(true, Ordering::Release);
                    generation.fetch_add(1, Ordering::SeqCst);
                    for flag in vod_downloads.values() {
                        flag.store(true, Ordering::Release);
                    }
                    login_session = None;
                    let _ = webview.evaluate_script(
                        "window.__RILLCAST_UI__ && window.__RILLCAST_UI__.shutdown && window.__RILLCAST_UI__.shutdown();",
                    );
                    proxy_server.shutdown();
                    state
                        .logger
                        .log("INFO", "shutting down Rillcast and closing connections");
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::LoopDestroyed => {
                shutting_down.store(true, Ordering::Release);
                generation.fetch_add(1, Ordering::SeqCst);
                for flag in vod_downloads.values() {
                    flag.store(true, Ordering::Release);
                }
                proxy_server.shutdown();
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{is_same_local_origin, resolve_mvp_base_dir};

    #[test]
    fn portable_base_dir_uses_exe_data_subdir() {
        let exe_dir = std::path::Path::new("D:\\Portable\\Rillcast");
        let portable_dir = resolve_mvp_base_dir(true, Some(exe_dir)).unwrap();
        assert_eq!(portable_dir, exe_dir.join("data"));
    }

    #[test]
    fn local_origin_check_rejects_spoofed_hosts() {
        let base = "http://127.0.0.1:8765";
        assert!(is_same_local_origin("http://127.0.0.1:8765/", base));
        assert!(is_same_local_origin("http://127.0.0.1:8765", base));
        assert!(!is_same_local_origin(
            "http://127.0.0.1:8765.evil.com/",
            base
        ));
        assert!(!is_same_local_origin(
            "http://127.0.0.1:8765@evil.com/",
            base
        ));
    }

    /// Uses a real, hidden WebView2 with a temporary profile; it does not access the network.
    #[cfg(windows)]
    #[test]
    fn logout_removes_only_that_platforms_webview_cookies() {
        use super::clear_login_cookies;
        use rillcast_core::platform::Platform;
        use tao::platform::windows::EventLoopBuilderExtWindows;

        let dir = std::env::temp_dir().join(format!("rillcast-cookies-{}", std::process::id()));
        {
            let event_loop = tao::event_loop::EventLoopBuilder::<()>::with_user_event()
                .with_any_thread(true)
                .build();
            let window = tao::window::WindowBuilder::new()
                .with_visible(false)
                .build(&event_loop)
                .expect("window");
            let mut context = wry::WebContext::new(Some(dir.clone()));
            let webview = wry::WebViewBuilder::new_with_web_context(&mut context)
                .with_html("")
                .build(&window)
                .expect("webview");
            // Two dots create a domain cookie; see `clear_login_cookies`.
            for (name, domain) in [
                ("auth-token", "..twitch.tv"),
                ("host-only", "www.twitch.tv"),
                ("SAPISID", "..youtube.com"),
                ("SID", "..google.com"),
            ] {
                let cookie = wry::cookie::Cookie::build((name, "value"))
                    .domain(domain)
                    .path("/")
                    .secure(true)
                    .build();
                webview.set_cookie(&cookie).expect("set cookie");
            }
            let names = || {
                let mut names: Vec<_> = webview
                    .cookies()
                    .expect("read cookies")
                    .iter()
                    .map(|c| c.name().to_string())
                    .collect();
                names.sort();
                names
            };
            assert_eq!(names(), ["SAPISID", "SID", "auth-token", "host-only"]);
            let sent = webview.cookies_for_url("https://sub.twitch.tv/").unwrap();
            assert_eq!(sent.len(), 1, "auth-token is a domain cookie");

            assert_eq!(clear_login_cookies(&webview, Platform::Twitch), Ok(2));
            assert_eq!(names(), ["SAPISID", "SID"]);
            assert_eq!(clear_login_cookies(&webview, Platform::YouTube), Ok(2));
            assert!(names().is_empty());
        }
        // The browser process releases the profile shortly after the webview is dropped.
        for _ in 0..200 {
            if std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
