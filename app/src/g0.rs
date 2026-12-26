//! G0 WebView2 / hls.js verification runner (`--smoke`, `--probe`, etc.).

#[cfg(windows)]
use crate::{hls_backend, settings};

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum G0Mode {
    Normal,
    Smoke,
    LiveSmoke,
    Probe,
    BoundarySmoke,
    BackendSmoke,
    QualitySmoke,
    RebuildSmoke,
    PrewarmSmoke,
}

#[cfg(windows)]
impl G0Mode {
    pub fn from_args(args: &[String]) -> Result<Self, &'static str> {
        match args {
            [] => Ok(Self::Normal),
            [arg] if arg == "--smoke" => Ok(Self::Smoke),
            [arg] if arg == "--live-smoke" => Ok(Self::LiveSmoke),
            [arg] if arg == "--probe" => Ok(Self::Probe),
            [arg] if arg == "--boundary-smoke" => Ok(Self::BoundarySmoke),
            [arg] if arg == "--backend-smoke" => Ok(Self::BackendSmoke),
            [arg] if arg == "--quality-smoke" => Ok(Self::QualitySmoke),
            [arg] if arg == "--rebuild-smoke" => Ok(Self::RebuildSmoke),
            [arg] if arg == "--prewarm-smoke" => Ok(Self::PrewarmSmoke),
            _ => Err(
                "usage: rillcast-app [--mvp | --portable | --smoke | --live-smoke | --probe | --boundary-smoke | --backend-smoke | --quality-smoke | --rebuild-smoke | --prewarm-smoke]",
            ),
        }
    }

    fn is_headless(self) -> bool {
        !matches!(self, Self::Normal)
    }

    fn is_smoke(self) -> bool {
        matches!(self, Self::Smoke | Self::LiveSmoke)
    }

    fn is_backend(self) -> bool {
        matches!(self, Self::BackendSmoke | Self::QualitySmoke)
    }

    fn is_rebuild(self) -> bool {
        matches!(self, Self::RebuildSmoke | Self::PrewarmSmoke)
    }
}

#[cfg(windows)]
struct WryTransport(wry::WebView);

#[cfg(windows)]
impl hls_backend::Transport for WryTransport {
    type Error = wry::Error;
    fn send(&mut self, command: &str) -> Result<(), Self::Error> {
        self.0
            .evaluate_script(&format!("window.rillcastDispatch({command});"))
    }
}

#[cfg(any(windows, test))]
pub fn valid_rebuild_result(value: &serde_json::Value, prewarm: bool) -> bool {
    let number = |name: &str| {
        value
            .get(name)
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite())
    };
    match (
        number("checkpoint"),
        number("resume_baseline"),
        number("resumed"),
        number("pdt_delta_ms"),
        number("elapsed_ms"),
    ) {
        (Some(checkpoint), Some(baseline), Some(resumed), Some(delta), Some(elapsed)) => {
            checkpoint >= 3.0
                && baseline >= 0.0
                && resumed >= checkpoint + 1.0
                && resumed >= baseline + 0.5
                && resumed <= 104.0
                && delta.abs() <= 100.0
                && (0.0..=30_000.0).contains(&elapsed)
                && (!prewarm
                    || matches!(
                        (
                            value
                                .get("presented_baseline")
                                .and_then(serde_json::Value::as_u64),
                            value
                                .get("presented_frames")
                                .and_then(serde_json::Value::as_u64)
                        ),
                        (Some(baseline), Some(frames)) if frames > baseline && frames <= 1_000_000
                    ))
        }
        _ => false,
    }
}

#[cfg(any(windows, test))]
pub fn valid_live_metrics(value: &serde_json::Value) -> bool {
    let number = |name: &str| {
        value
            .get(name)
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite())
    };
    let count = |name: &str| value.get(name).and_then(serde_json::Value::as_u64);
    matches!(
        (
            count("presented_frames"),
            count("dropped_frames"),
            count("updates"),
            number("media_seconds"),
            number("elapsed_ms")
        ),
        (Some(frames), Some(dropped), Some(updates), Some(media), Some(elapsed))
            if (1..=1_000_000).contains(&frames)
                && dropped <= 1_000_000
                && (2..=10_000).contains(&updates)
                && (12.0..=10_000.0).contains(&media)
                && (10_000.0..=30_000.0).contains(&elapsed)
    )
}

#[cfg(windows)]
pub fn run_g0(mode: G0Mode) -> Result<(), Box<dyn std::error::Error>> {
    use rillcast_core::{PlaybackBackend, PlaybackEvent, Source};
    use tao::{
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        window::WindowBuilder,
    };
    use wry::WebViewBuilder;

    #[derive(Debug)]
    enum TestEvent {
        Passed,
        Failed,
        Timeout,
        Capability(String),
        BoundaryPassed,
        BridgeReady,
        BridgeMessage(String),
        RebuildResult(String),
        LiveMetrics(String),
    }

    let settings_path = if matches!(mode, G0Mode::Normal | G0Mode::Probe) {
        let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is unavailable")?;
        Some(
            std::path::PathBuf::from(appdata)
                .join("Rillcast")
                .join("settings.json"),
        )
    } else {
        None
    };
    let existing = match &settings_path {
        Some(path) => settings::read(path)?,
        None => None,
    };
    if mode == G0Mode::Probe && existing.is_some() {
        println!("{}", serde_json::to_string(&existing)?);
        return Ok(());
    }
    let first_run = matches!(mode, G0Mode::Normal | G0Mode::Probe) && existing.is_none();
    let saved = serde_json::to_string(&existing.as_ref().and_then(|s| s.get("capabilities")))?;
    let init_script = format!("window.__RILLCAST_CAPABILITIES__ = {saved};");

    let event_loop = EventLoopBuilder::<TestEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    if mode.is_headless() {
        let timer = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(
                if mode == G0Mode::BoundarySmoke {
                    75
                } else {
                    30
                },
            ));
            let _ = timer.send_event(TestEvent::Timeout);
        });
    }

    let window = WindowBuilder::new()
        .with_title("Rillcast G0 - WebView2 / hls.js")
        .with_visible(!mode.is_headless())
        .build(&event_loop)?;
    let url = match mode {
        G0Mode::LiveSmoke => "http://127.0.0.1:8765/g0-player.html?live-smoke=1",
        G0Mode::Smoke => "http://127.0.0.1:8765/g0-player.html?smoke=1",
        G0Mode::PrewarmSmoke => "http://127.0.0.1:8765/g0-rebuild.html?prewarm=1",
        G0Mode::RebuildSmoke => "http://127.0.0.1:8765/g0-rebuild.html",
        G0Mode::BackendSmoke | G0Mode::QualitySmoke => {
            "http://127.0.0.1:8765/g0-player.html?backend-smoke=1"
        }
        G0Mode::BoundarySmoke => "http://127.0.0.1:8765/g0-player.html?boundary-smoke=1",
        G0Mode::Probe => "http://127.0.0.1:8765/g0-player.html?first-run=1&probe=1",
        G0Mode::Normal if first_run => "http://127.0.0.1:8765/g0-player.html?first-run=1",
        G0Mode::Normal => "http://127.0.0.1:8765/g0-player.html",
    };

    let webview = WebViewBuilder::new()
        .with_url(url)
        .with_initialization_script(&init_script)
        .with_autoplay(mode.is_headless() && mode != G0Mode::Probe)
        .with_navigation_handler(|url| url.starts_with("http://127.0.0.1:8765/"))
        .with_ipc_handler(move |request| {
            let body = request.body();
            let event = match body.as_str() {
                "g0-smoke-pass" if mode.is_smoke() => Some(TestEvent::Passed),
                "g0-smoke-fail" if mode.is_smoke() => Some(TestEvent::Failed),
                _ if mode == G0Mode::LiveSmoke
                    && body.starts_with("g0-live-metrics:")
                    && body.len() <= 1024 =>
                {
                    Some(TestEvent::LiveMetrics(body[16..].to_owned()))
                }
                "g0-boundary-pass" if mode == G0Mode::BoundarySmoke => {
                    Some(TestEvent::BoundaryPassed)
                }
                "g0-boundary-fail" if mode == G0Mode::BoundarySmoke => Some(TestEvent::Failed),
                "g0-rebuild-fail" if mode.is_rebuild() => Some(TestEvent::Failed),
                _ if mode.is_rebuild()
                    && body.starts_with("g0-rebuild-result:")
                    && body.len() <= 1024 =>
                {
                    Some(TestEvent::RebuildResult(body[18..].to_owned()))
                }
                "g0-bridge-ready" if mode.is_backend() => Some(TestEvent::BridgeReady),
                _ if mode.is_backend() && body.starts_with("g0-player:") && body.len() <= 65546 => {
                    Some(TestEvent::BridgeMessage(body[10..].to_owned()))
                }
                _ if first_run && body.starts_with("g0-capabilities:") && body.len() <= 16384 => {
                    Some(TestEvent::Capability(body[16..].to_owned()))
                }
                _ => None,
            };
            if let Some(event) = event {
                let _ = proxy.send_event(event);
            }
        })
        .build(&window)?;

    let mut backend = hls_backend::HlsBackend::new(WryTransport(webview));
    let mut saw_playing = false;
    let mut pause_requested = false;
    let mut quality_target: Option<String> = None;
    let mut live_metrics_received = false;
    let quality_smoke = mode == G0Mode::QualitySmoke;
    let prewarm_smoke = mode == G0Mode::PrewarmSmoke;
    let live_smoke = mode == G0Mode::LiveSmoke;
    let probe = mode == G0Mode::Probe;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(TestEvent::BridgeReady) => {
                let source = Source {
                    url: "http://127.0.0.1:8765/index.m3u8".into(),
                };
                if backend.load(source).is_err() {
                    eprintln!("G0 backend: load command failed");
                    *control_flow = ControlFlow::ExitWithCode(1);
                }
            }
            Event::UserEvent(TestEvent::BridgeMessage(message)) => {
                if backend.receive(&message).is_err() {
                    eprintln!("G0 backend: invalid player message");
                    *control_flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                while let Some(event) = backend.poll_event() {
                    match event {
                        PlaybackEvent::Ready => {
                            if quality_smoke && !backend.qualities().is_ok_and(|q| q.len() >= 2) {
                                eprintln!("G0 backend: at least two quality levels are required");
                                *control_flow = ControlFlow::ExitWithCode(1);
                                return;
                            }
                            if backend.set_volume(0.0).and_then(|()| backend.play()).is_err() {
                                eprintln!("G0 backend: playback command failed");
                                *control_flow = ControlFlow::ExitWithCode(1);
                                return;
                            }
                        }
                        PlaybackEvent::Playing => saw_playing = true,
                        PlaybackEvent::Paused if pause_requested => {
                            if quality_smoke {
                                println!("G0 backend: quality switch confirmed, then pause observed");
                            } else {
                                println!(
                                    "G0 backend: load, muted playback, presented-frame progress and pause observed"
                                );
                            }
                            *control_flow = ControlFlow::Exit;
                            return;
                        }
                        PlaybackEvent::Error(_) | PlaybackEvent::Ended => {
                            eprintln!("G0 backend: playback ended or failed before validation");
                            *control_flow = ControlFlow::ExitWithCode(1);
                            return;
                        }
                        _ => (),
                    }
                }
                let metrics = backend.diagnostics();
                if saw_playing
                    && !pause_requested
                    && metrics.position_seconds.is_some_and(|p| p >= 2.0)
                    && metrics.presented_frames.is_some_and(|n| n > 0)
                {
                    if quality_smoke && quality_target.is_none() {
                        if let Some(active) = backend.active_quality() {
                            let target = backend
                                .qualities()
                                .ok()
                                .and_then(|levels| levels.into_iter().find(|l| l.id != active));
                            if let Some(target) = target {
                                if backend.select_quality(Some(&target.id)).is_err() {
                                    eprintln!("G0 backend: quality command failed");
                                    *control_flow = ControlFlow::ExitWithCode(1);
                                    return;
                                }
                                quality_target = Some(target.id);
                            }
                        }
                    } else if !quality_smoke
                        || quality_target.as_deref() == backend.active_quality()
                    {
                        pause_requested = true;
                        if backend.pause().is_err() {
                            eprintln!("G0 backend: pause command failed");
                            *control_flow = ControlFlow::ExitWithCode(1);
                        }
                    }
                }
            }
            Event::UserEvent(TestEvent::Passed) => {
                if live_smoke && !live_metrics_received {
                    eprintln!("G0 live smoke: missing validated metrics");
                    *control_flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                if live_smoke {
                    println!("G0 live smoke: playlist advanced twice and playback presented frames");
                } else {
                    println!("G0 smoke: playback advanced and video frames presented");
                }
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(TestEvent::LiveMetrics(result)) => {
                match serde_json::from_str::<serde_json::Value>(&result) {
                    Ok(value) if valid_live_metrics(&value) && !live_metrics_received => {
                        live_metrics_received = true;
                        let safe = serde_json::json!({
                            "presented_frames": value["presented_frames"],
                            "dropped_frames": value["dropped_frames"],
                            "updates": value["updates"],
                            "media_seconds": value["media_seconds"],
                            "elapsed_ms": value["elapsed_ms"]
                        });
                        println!("G0 live metrics: {safe}");
                    }
                    _ => {
                        eprintln!("G0 live smoke: invalid metrics");
                        *control_flow = ControlFlow::ExitWithCode(1);
                    }
                }
            }
            Event::UserEvent(TestEvent::BoundaryPassed) => {
                println!(
                    "G0 synthetic boundary smoke: at least 50 continuity changes and 51 date ranges observed"
                );
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(TestEvent::RebuildResult(result)) => {
                match serde_json::from_str::<serde_json::Value>(&result) {
                    Ok(value) if valid_rebuild_result(&value, prewarm_smoke) => {
                        println!(
                            "G0 synthetic {}: {value}",
                            if prewarm_smoke {
                                "prewarm switch"
                            } else {
                                "rebuild"
                            }
                        );
                        *control_flow = ControlFlow::Exit;
                    }
                    _ => {
                        eprintln!("G0 rebuild: invalid result");
                        *control_flow = ControlFlow::ExitWithCode(1);
                    }
                }
            }
            Event::UserEvent(TestEvent::Failed) => {
                eprintln!("G0 test: player reported an error");
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::UserEvent(TestEvent::Capability(result)) => {
                let result = serde_json::from_str::<serde_json::Value>(&result);
                let outcome = match (settings_path.as_deref(), result) {
                    (Some(path), Ok(value)) if value.is_object() => settings::save_new(path, value),
                    _ => Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "invalid capability result",
                    )),
                };
                match outcome {
                    Ok(true) if probe => {
                        println!("Capabilities saved.");
                        *control_flow = ControlFlow::Exit;
                    }
                    Ok(true) => {}
                    Ok(false) => {
                        eprintln!("Settings already exist; capability result was not saved.");
                        if probe {
                            *control_flow = ControlFlow::ExitWithCode(1);
                        }
                    }
                    Err(error) => {
                        eprintln!("Unable to save settings: {error}");
                        if probe {
                            *control_flow = ControlFlow::ExitWithCode(1);
                        }
                    }
                }
            }
            Event::UserEvent(TestEvent::Timeout) => {
                eprintln!("G0 test: timed out");
                *control_flow = ControlFlow::ExitWithCode(1);
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod rebuild_tests {
    use super::{valid_live_metrics, valid_rebuild_result};
    use serde_json::json;

    #[test]
    fn rejects_missing_or_out_of_bounds_results() {
        assert!(valid_rebuild_result(
            &json!({"checkpoint": 3.1, "resume_baseline": 3.5, "resumed": 4.2, "pdt_delta_ms": 5, "elapsed_ms": 1000}),
            false
        ));
        assert!(!valid_rebuild_result(
            &json!({"checkpoint": 3.1, "resume_baseline": 3.5, "resumed": 4.0, "pdt_delta_ms": 5, "elapsed_ms": 1000}),
            false
        ));
        assert!(!valid_rebuild_result(
            &json!({"checkpoint": 3.1, "resume_baseline": 3.5, "resumed": 4.2, "pdt_delta_ms": 101, "elapsed_ms": 1000}),
            false
        ));
        assert!(!valid_rebuild_result(
            &json!({"checkpoint": 3.1, "resume_baseline": 4.0, "resumed": 4.2, "pdt_delta_ms": 5, "elapsed_ms": 1000}),
            false
        ));
        assert!(!valid_rebuild_result(&json!({"checkpoint": 3.1}), false));
        let mut value = json!({"checkpoint": 3.1, "resume_baseline": 3.5, "resumed": 4.2, "pdt_delta_ms": 5, "elapsed_ms": 1000});
        assert!(!valid_rebuild_result(&value, true));
        value["presented_baseline"] = json!(10);
        value["presented_frames"] = json!(10);
        assert!(!valid_rebuild_result(&value, true));
        value["presented_frames"] = json!(11);
        assert!(valid_rebuild_result(&value, true));
    }

    #[test]
    fn live_metrics_require_counts_and_sustained_progress() {
        let mut value = json!({"presented_frames": 10, "dropped_frames": 0, "updates": 2, "media_seconds": 12, "elapsed_ms": 10000});
        assert!(valid_live_metrics(&value));
        value["presented_frames"] = json!(0);
        assert!(!valid_live_metrics(&value));
        value["presented_frames"] = json!(10);
        value["elapsed_ms"] = json!(9999);
        assert!(!valid_live_metrics(&value));
        assert!(!valid_live_metrics(&json!({"updates": 2})));
    }
}
