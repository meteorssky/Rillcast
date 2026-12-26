//! Compare two fixed local HLS sources through the experimental backend.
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
        url: "http://127.0.0.1:8765/low/index.m3u8".into(),
    })?;
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut stage = 0;
    let mut ready = false;
    let mut baseline = None;
    while Instant::now() < deadline {
        while let Some(event) = backend.poll_event() {
            match event {
                PlaybackEvent::Ready => {
                    ready = true;
                    baseline = None;
                    backend.set_volume(0.0)?;
                    backend.play()?;
                }
                PlaybackEvent::Ended | PlaybackEvent::Error(_) => {
                    return Err("source ended or failed before validation".into());
                }
                _ => (),
            }
        }
        let position = backend.diagnostics().position_seconds;
        if ready && baseline.is_none() {
            baseline = position;
        }
        if ready
            && position
                .zip(baseline)
                .is_some_and(|(p, b)| p >= 1.0 && p >= b + 0.5)
        {
            let expected = if stage == 0 { (320, 180) } else { (640, 360) };
            if backend.video_dimensions() == Some(expected) {
                if stage == 1 {
                    println!(
                        "libmpv: played local 320x180 source, switched to 640x360 and advanced"
                    );
                    return Ok(());
                }
                backend.load(Source {
                    url: "http://127.0.0.1:8765/high/index.m3u8".into(),
                })?;
                stage = 1;
                ready = false;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("source switch or expected dimensions timed out".into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("libmpv switch: {error}");
        std::process::exit(1);
    }
}
