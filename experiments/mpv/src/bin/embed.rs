//! Hidden-window embedding feasibility experiment; no audio output or capture.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use libmpv2::{Mpv, events::Event};
    use std::time::{Duration, Instant};
    use tao::{
        event::{Event as TaoEvent, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        platform::{run_return::EventLoopExtRunReturn, windows::WindowExtWindows},
        window::WindowBuilder,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GW_CHILD, GetWindow};

    let args: Vec<_> = std::env::args().skip(1).collect();
    let live = match args.as_slice() {
        [] => false,
        [arg] if arg == "--live" => true,
        _ => return Err("usage: embed [--live]".into()),
    };
    let mut event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Rillcast G0 libmpv embedding test")
        .with_visible(false)
        .build(&event_loop)?;
    let hwnd = window.hwnd();
    if hwnd == 0 {
        return Err("failed to create host window".into());
    }
    // SAFETY: hwnd belongs to the live tao window and is used only on this thread.
    let initial_child = unsafe { GetWindow(hwnd as _, GW_CHILD) };
    let mpv = Mpv::with_initializer(|init| {
        init.set_option("config", "no")?;
        init.set_option("ytdl", "no")?;
        init.set_option("ao", "null")?;
        init.set_option("vo", "gpu")?;
        init.set_option("wid", hwnd as i64)?;
        Ok(())
    })?;
    let events = mpv.create_client(None)?;
    // Fixed, local replay source; this experiment does not fetch a live service.
    mpv.command("loadfile", &["http://127.0.0.1:8765/index.m3u8", "replace"])?;
    let deadline = Instant::now() + Duration::from_secs(if live { 35 } else { 20 });
    let mut loaded = false;
    let mut passed = false;
    let mut reason = None;
    let mut live_baseline: Option<(f64, Instant, Option<i64>, Option<i64>)> = None;
    event_loop.run_return(|event, _, control| {
        *control = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
        if let TaoEvent::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            reason = Some("host window closed");
            *control = ControlFlow::Exit;
            return;
        }
        while let Some(event) = events.wait_event(0.0) {
            match event {
                Ok(Event::FileLoaded) => loaded = true,
                Ok(Event::EndFile(_)) => {
                    reason = Some("playback ended before checks passed");
                    *control = ControlFlow::Exit;
                    return;
                }
                Err(_) => {
                    reason = Some("libmpv reported an event error");
                    *control = ControlFlow::Exit;
                    return;
                }
                _ => (),
            }
        }
        let configured = mpv.get_property::<bool>("vo-configured").unwrap_or(false);
        let current_time = mpv.get_property::<f64>("time-pos").unwrap_or(0.0);
        // SAFETY: the tao window is still alive throughout run_return.
        let child = unsafe { GetWindow(hwnd as _, GW_CHILD) };
        let embedded = embedding_observed(
            loaded,
            configured,
            current_time,
            !child.is_null() && child != initial_child,
        );
        if live && embedded && live_baseline.is_none() {
            live_baseline = Some((
                current_time,
                Instant::now(),
                mpv.get_property::<i64>("frame-drop-count").ok(),
                mpv.get_property::<i64>("decoder-frame-drop-count").ok(),
            ));
        }
        let progressed = if live {
            live_baseline.is_some_and(|(start, at, _, _)| {
                sustained_progress(start, current_time, at.elapsed().as_secs_f64())
            })
        } else {
            true
        };
        if embedded && progressed {
            passed = true;
            *control = ControlFlow::Exit;
        } else if Instant::now() >= deadline {
            reason = Some("timed out waiting for video output and child window");
            *control = ControlFlow::Exit;
        }
    });
    if !passed {
        let _ = mpv.command("stop", &[]);
        return Err(reason.unwrap_or("embedding check failed").into());
    }
    let video_output: String = mpv.get_property("current-vo")?;
    if let Some((_, _, start_vo, start_decoder)) = live_baseline {
        let vo = counter_delta(start_vo, mpv.get_property::<i64>("frame-drop-count").ok());
        let decoder = counter_delta(
            start_decoder,
            mpv.get_property::<i64>("decoder-frame-drop-count").ok(),
        );
        println!(
            "libmpv live drops: vo={}, decoder={}",
            vo.map_or_else(|| "unavailable".to_owned(), |v| v.to_string()),
            decoder.map_or_else(|| "unavailable".to_owned(), |v| v.to_string())
        );
    }
    mpv.command("stop", &[])?;
    println!(
        "libmpv embedding: local HLS loaded; video output={video_output}; {} playback advanced; new child window present",
        if live { "sustained" } else { "short" }
    );
    Ok(())
}

#[cfg(any(windows, test))]
fn counter_delta(start: Option<i64>, end: Option<i64>) -> Option<u64> {
    let start = u64::try_from(start?).ok()?;
    u64::try_from(end?).ok()?.checked_sub(start)
}

#[cfg(any(windows, test))]
fn sustained_progress(start: f64, current: f64, elapsed: f64) -> bool {
    start.is_finite()
        && current.is_finite()
        && elapsed.is_finite()
        && current >= start + 12.0
        && elapsed >= 10.0
}

#[cfg(any(windows, test))]
fn embedding_observed(loaded: bool, configured: bool, position: f64, has_new_child: bool) -> bool {
    loaded && configured && position.is_finite() && position >= 2.0 && has_new_child
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This embedding experiment requires Windows.");
}

#[cfg(test)]
mod tests {
    use super::{counter_delta, embedding_observed, sustained_progress};
    #[test]
    fn requires_loaded_configured_advancing_video_and_new_child() {
        assert!(embedding_observed(true, true, 2.0, true));
        assert!(!embedding_observed(false, true, 2.0, true));
        assert!(!embedding_observed(true, false, 2.0, true));
        assert!(!embedding_observed(true, true, 1.9, true));
        assert!(!embedding_observed(true, true, f64::NAN, true));
        assert!(!embedding_observed(true, true, 2.0, false));
    }
    #[test]
    fn live_requires_time_and_position_progress() {
        assert!(sustained_progress(3.0, 15.0, 10.0));
        assert!(!sustained_progress(3.0, 14.9, 10.0));
        assert!(!sustained_progress(3.0, 15.0, 9.9));
        assert!(!sustained_progress(f64::NAN, 15.0, 10.0));
    }
    #[test]
    fn drop_counter_requires_valid_nondecreasing_values() {
        assert_eq!(counter_delta(Some(5), Some(7)), Some(2));
        assert_eq!(counter_delta(Some(5), Some(4)), None);
        assert_eq!(counter_delta(Some(-1), Some(2)), None);
        assert_eq!(counter_delta(None, Some(2)), None);
    }
}
