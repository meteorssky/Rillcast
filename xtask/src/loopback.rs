//! Experimental WASAPI loopback capture. It does not synchronize screen video.
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

pub fn capture(path: &Path, seconds: u64) -> Result<(), Box<dyn std::error::Error>> {
    eprintln!("Initialising WASAPI COM apartment...");
    wasapi::initialize_mta().ok()?;
    eprintln!("Opening the default render endpoint...");
    let clock = crate::qpc::QpcClock::new()?;
    let device = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
    eprintln!("Creating the loopback audio client...");
    let mut client = device.get_iaudioclient()?;
    let format = WaveFormat::new(32, 32, SampleType::Float, 48_000, 2, None);
    let (period, _) = client.get_device_period()?;
    eprintln!("Configuring the loopback stream...");
    client.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: period,
        },
        None,
    )?;
    let capture = client.get_audiocaptureclient()?;
    let metadata_path = path.with_extension("packets.csv");
    if path == metadata_path {
        return Err("audio and metadata paths must differ".into());
    }
    let mut raw = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
    let mut metadata = BufWriter::new(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&metadata_path)?,
    );
    writeln!(
        metadata,
        "frame_offset,frames,device_position,timestamp_100ns,discontinuity,silent,timestamp_error,observed_qpc_100ns"
    )?;
    eprintln!("Starting loopback capture...");
    client.start_stream()?;
    eprintln!("Loopback capture started.");
    eprintln!("G0_AUDIO_READY");
    let end = Instant::now() + Duration::from_secs(seconds);
    let mut total_frames = 0_u64;
    let mut data = Vec::new();
    while Instant::now() < end {
        while let Some(frames) = capture.get_next_packet_size()? {
            if frames == 0 {
                break;
            }
            let length = (frames as usize).checked_mul(8).ok_or("packet too large")?;
            data.resize(length, 0);
            let (read, info) = capture.read_from_device(&mut data)?;
            if read == 0 {
                break;
            }
            let observed = clock.now_100ns()?;
            raw.write_all(&data[..read as usize * 8])?;
            writeln!(
                metadata,
                "{total_frames},{read},{},{},{},{},{},{observed}",
                info.index,
                info.timestamp,
                info.flags.data_discontinuity,
                info.flags.silent,
                info.flags.timestamp_error
            )?;
            total_frames += u64::from(read);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    client.stop_stream()?;
    raw.flush()?;
    metadata.flush()?;
    if total_frames == 0 {
        return Err("no audio packets captured; device may be idle or unavailable".into());
    }
    println!("Captured {total_frames} stereo frames; packet metadata written alongside audio.");
    Ok(())
}

/// Run device initialization and recording in a child so a stalled Windows
/// audio service cannot leave the command waiting indefinitely.
pub fn run_worker(path: &Path, seconds: u64) -> Result<(), Box<dyn std::error::Error>> {
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("loopback-worker")
        .arg(path)
        .arg(seconds.to_string())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(seconds + 10);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err("loopback worker failed".into())
            };
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err("loopback worker timed out; inspect any partial files".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
