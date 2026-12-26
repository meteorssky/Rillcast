//! Muted, local live-playlist progress check for G0; no capture devices.
use libmpv2::Mpv;
use rillcast_core::{PlaybackBackend, PlaybackEvent, Source};
use rillcast_mpv_experiment::MpvBackend;
use std::time::{Duration, Instant};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let player = Mpv::with_initializer(|init| {
        init.set_option("config", "no")?;
        init.set_option("ytdl", "no")?;
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")?;
        Ok(())
    })?;
    let mut backend = MpvBackend::new(player)?;
    backend.load(Source {
        url: "http://127.0.0.1:8765/index.m3u8".into(),
    })?;
    let deadline = Instant::now() + Duration::from_secs(35);
    let mut playing = false;
    let mut baseline: Option<(f64, Instant)> = None;
    let mut last_position = None;
    let mut last_dimensions = None;
    while Instant::now() < deadline {
        while let Some(event) = backend.poll_event() {
            match event {
                PlaybackEvent::Ready => {
                    backend.set_volume(0.0)?;
                    backend.play()?;
                }
                PlaybackEvent::Playing => playing = true,
                PlaybackEvent::Ended | PlaybackEvent::Error(_) => {
                    return Err("playback ended or failed before validation".into());
                }
                _ => (),
            }
        }
        if playing && let Some(position) = backend.diagnostics().position_seconds {
            last_position = Some(position);
            last_dimensions = backend.video_dimensions();
            let (start, since) = *baseline.get_or_insert((position, Instant::now()));
            if position >= start + 12.0
                && since.elapsed() >= Duration::from_secs(10)
                && last_dimensions == Some((640, 360))
            {
                println!(
                    "libmpv live: local playlist advanced over 12 seconds with 640x360 video parameters"
                );
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!(
        "live progress: playing={playing}, baseline={:?}, last={last_position:?}, dimensions={last_dimensions:?}",
        baseline.map(|(position, _)| position)
    );
    Err("live playback did not advance sufficiently before timeout".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("libmpv live: {error}");
        std::process::exit(1);
    }
}
