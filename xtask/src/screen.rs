//! Bounded primary-monitor ROI capture for G0. Timestamps require calibration.
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};

#[derive(Clone)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=256).contains(&self.width)
            || !(1..=256).contains(&self.height)
            || self.x.checked_add(self.width).is_none()
            || self.y.checked_add(self.height).is_none()
        {
            return Err("region dimensions must be 1..=256 and coordinates must not overflow");
        }
        Ok(())
    }
}

struct Capture {
    region: Region,
    raw: BufWriter<std::fs::File>,
    metadata: BufWriter<std::fs::File>,
    scratch: Vec<u8>,
    count: u64,
    clock: crate::qpc::QpcClock,
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (PathBuf, Region);
    type Error = Box<dyn std::error::Error + Send + Sync>;
    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        let (path, region) = ctx.flags;
        let metadata_path = path.with_extension("frames.csv");
        if path == metadata_path {
            return Err("frame and metadata paths must differ".into());
        }
        let raw = BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?,
        );
        let mut metadata = BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(metadata_path)?,
        );
        writeln!(
            metadata,
            "frame,timestamp_100ns,width,height,observed_qpc_100ns"
        )?;
        Ok(Self {
            region,
            raw,
            metadata,
            scratch: Vec::new(),
            count: 0,
            clock: crate::qpc::QpcClock::new()?,
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let observed = self.clock.now_100ns()?;
        let r = &self.region;
        let end_x = r.x + r.width;
        let end_y = r.y + r.height;
        if end_x > frame.width() || end_y > frame.height() {
            return Err("capture region exceeds monitor frame".into());
        }
        let timestamp = frame.timestamp()?.Duration;
        let buffer = frame.buffer_crop(r.x, r.y, end_x, end_y)?;
        let data = buffer.as_nopadding_buffer(&mut self.scratch);
        self.raw.write_all(data)?;
        writeln!(
            self.metadata,
            "{},{timestamp},{},{},{observed}",
            self.count, r.width, r.height
        )?;
        if self.count == 0 {
            eprintln!("G0_SCREEN_READY");
        }
        self.count += 1;
        Ok(())
    }
}

pub fn capture(
    path: &Path,
    seconds: u64,
    region: Region,
) -> Result<(), Box<dyn std::error::Error>> {
    region.validate().map_err(io::Error::other)?;
    let monitor = Monitor::primary()?;
    let settings = Settings::new(
        monitor,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        (path.to_path_buf(), region),
    );
    let control =
        Capture::start_free_threaded(settings).map_err(|e| io::Error::other(e.to_string()))?;
    let callback = control.callback();
    std::thread::sleep(Duration::from_secs(seconds));
    control
        .stop()
        .map_err(|e| io::Error::other(e.to_string()))?;
    let mut state = callback.lock();
    state.raw.flush()?;
    state.metadata.flush()?;
    if state.count == 0 {
        return Err("no screen frames captured".into());
    }
    println!(
        "Captured {} region frames; timestamps saved alongside raw RGBA.",
        state.count
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_rejects_zero_oversize_and_overflow() {
        assert!(
            Region {
                x: 0,
                y: 0,
                width: 16,
                height: 16
            }
            .validate()
            .is_ok()
        );
        assert!(
            Region {
                x: 0,
                y: 0,
                width: 0,
                height: 16
            }
            .validate()
            .is_err()
        );
        assert!(
            Region {
                x: 0,
                y: 0,
                width: 257,
                height: 16
            }
            .validate()
            .is_err()
        );
        assert!(
            Region {
                x: u32::MAX,
                y: 0,
                width: 1,
                height: 1
            }
            .validate()
            .is_err()
        );
    }
}
