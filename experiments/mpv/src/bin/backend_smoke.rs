//! G0 contract smoke test using a local HLS replay and null audio/video output.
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
    if backend.load(Source { url: String::new() }).is_ok() || backend.set_volume(f32::NAN).is_ok() {
        return Err("invalid player inputs were accepted".into());
    }
    backend.load(Source {
        url: "http://127.0.0.1:8765/index.m3u8".into(),
    })?;
    if backend
        .load(Source {
            url: "http://127.0.0.1:8765/index.m3u8".into(),
        })
        .is_ok()
    {
        return Err("overlapping source loads were accepted".into());
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ready = false;
    let mut switched = false;
    let mut playing = false;
    let mut pause_requested = false;
    let mut track_count = 0;
    while Instant::now() < deadline {
        while let Some(event) = backend.poll_event() {
            match event {
                PlaybackEvent::Ready if !ready => {
                    if !switched {
                        switched = true;
                        backend.load(Source {
                            url: "http://127.0.0.1:8765/index.m3u8".into(),
                        })?;
                        continue;
                    }
                    ready = true;
                    let tracks = backend.qualities()?;
                    track_count = tracks.len();
                    let first = tracks.first().ok_or("no video track was exposed")?;
                    if backend.select_quality(Some("not-a-track")).is_ok() {
                        return Err("invalid video track was accepted".into());
                    }
                    backend.select_quality(Some(&first.id))?;
                    backend.select_quality(None)?;
                    backend.set_volume(0.0)?;
                    backend.play()?;
                }
                PlaybackEvent::Playing if ready => playing = true,
                PlaybackEvent::Paused if pause_requested => {
                    println!(
                        "libmpv contract: source replaced, {track_count} video track(s), muted playback advanced, pause observed"
                    );
                    return Ok(());
                }
                PlaybackEvent::Ended | PlaybackEvent::Error(_) => {
                    return Err("playback ended or failed before validation".into());
                }
                _ => (),
            }
        }
        if playing
            && !pause_requested
            && backend
                .diagnostics()
                .position_seconds
                .is_some_and(|p| p >= 2.0)
        {
            pause_requested = true;
            backend.pause()?;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("libmpv contract smoke test timed out".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("libmpv contract: {error}");
        std::process::exit(1);
    }
}
