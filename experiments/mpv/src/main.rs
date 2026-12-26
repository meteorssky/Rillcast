//! Isolated G0 custom-protocol experiment. Not a playback backend.
use libmpv2::{Mpv, events::Event, protocol::Protocol};
use std::ffi::c_char;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::mem::ManuallyDrop;
use std::panic::RefUnwindSafe;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Counts {
    opened: AtomicUsize,
    read: AtomicUsize,
    closed: AtomicUsize,
    state_dropped: AtomicUsize,
}
struct State {
    data: Vec<u8>,
    counts: Arc<Counts>,
}
impl Drop for State {
    fn drop(&mut self) {
        self.counts.state_dropped.fetch_add(1, Ordering::SeqCst);
    }
}
struct Stream {
    cursor: Cursor<Vec<u8>>,
    counts: Arc<Counts>,
}

struct ProtocolHost<T: Sized + RefUnwindSafe + 'static, U: RefUnwindSafe + 'static> {
    // Drop order is critical: client handle first, then main mpv context
    // (which destroys the core and stops callbacks), then protocol state.
    client: ManuallyDrop<Mpv>,
    mpv: ManuallyDrop<Box<Mpv>>,
    protocol: ManuallyDrop<Protocol<'static, T, U>>,
}

impl<T: Sized + RefUnwindSafe + 'static, U: RefUnwindSafe + 'static> Drop for ProtocolHost<T, U> {
    fn drop(&mut self) {
        // SAFETY: fields are dropped in reverse dependency order and never accessed again.
        unsafe {
            ManuallyDrop::drop(&mut self.client);
            ManuallyDrop::drop(&mut self.mpv);
            ManuallyDrop::drop(&mut self.protocol);
        }
    }
}

fn make_wav() -> Vec<u8> {
    let samples: u32 = 4_800;
    let bytes = samples * 2;
    let mut result = Vec::new();
    result.extend_from_slice(b"RIFF");
    result.extend_from_slice(&(36 + bytes).to_le_bytes());
    result.extend_from_slice(b"WAVEfmt ");
    result.extend_from_slice(&16_u32.to_le_bytes());
    result.extend_from_slice(&1_u16.to_le_bytes());
    result.extend_from_slice(&1_u16.to_le_bytes());
    result.extend_from_slice(&48_000_u32.to_le_bytes());
    result.extend_from_slice(&96_000_u32.to_le_bytes());
    result.extend_from_slice(&2_u16.to_le_bytes());
    result.extend_from_slice(&16_u16.to_le_bytes());
    result.extend_from_slice(b"data");
    result.extend_from_slice(&bytes.to_le_bytes());
    result.resize(44 + bytes as usize, 0);
    result
}
fn open(state: &mut State, _uri: &str) -> Stream {
    state.counts.opened.fetch_add(1, Ordering::SeqCst);
    Stream {
        cursor: Cursor::new(state.data.clone()),
        counts: state.counts.clone(),
    }
}
fn read(stream: &mut Stream, destination: &mut [c_char]) -> i64 {
    let mut bytes = vec![0_u8; destination.len()];
    match stream.cursor.read(&mut bytes) {
        Ok(n) => {
            for (target, byte) in destination.iter_mut().zip(bytes).take(n) {
                *target = byte as c_char;
            }
            stream.counts.read.fetch_add(n, Ordering::SeqCst);
            n as i64
        }
        Err(_) => -1,
    }
}
fn seek(stream: &mut Stream, offset: i64) -> i64 {
    let Ok(offset) = u64::try_from(offset) else {
        return -1;
    };
    stream
        .cursor
        .seek(SeekFrom::Start(offset))
        .ok()
        .and_then(|p| i64::try_from(p).ok())
        .unwrap_or(-1)
}
fn size(stream: &mut Stream) -> i64 {
    i64::try_from(stream.cursor.get_ref().len()).unwrap_or(-1)
}
// The libmpv2 callback API owns the boxed stream.
#[allow(clippy::boxed_local)]
fn close(stream: Box<Stream>) {
    stream.counts.closed.fetch_add(1, Ordering::SeqCst);
}

struct RunReport {
    version: String,
    counts: Arc<Counts>,
    opened: usize,
    read_bytes: usize,
    closed: usize,
}

fn run_once() -> Result<RunReport, Box<dyn std::error::Error>> {
    let counts = Arc::new(Counts::default());
    let mpv = Box::new(Mpv::with_initializer(|init| {
        init.set_option("config", "no")?;
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")?;
        init.set_option("ytdl", "no")?;
        Ok(())
    })?);
    let version: String = mpv.get_property("mpv-version")?;
    let client = mpv.create_client(None)?;
    // SAFETY: `mpv` is boxed so its address stays stable, callbacks never call libmpv,
    // and `ProtocolHost::drop` drops `client` and `mpv` before freeing `protocol`.
    let mpv_ref: &'static Mpv = unsafe { &*(&*mpv as *const Mpv) };
    let protocol = unsafe {
        Protocol::new(
            mpv_ref,
            "rilltest".into(),
            State {
                data: make_wav(),
                counts: counts.clone(),
            },
            open,
            close,
            read,
            Some(seek),
            Some(size),
        )
    };
    let host = ProtocolHost {
        client: ManuallyDrop::new(client),
        mpv: ManuallyDrop::new(mpv),
        protocol: ManuallyDrop::new(protocol),
    };
    host.protocol.register()?;
    host.mpv
        .command("loadfile", &["rilltest://calibration.wav", "replace"])?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut loaded = false;
    let mut finished = false;
    while Instant::now() < deadline {
        match host.client.wait_event(0.1) {
            Some(Ok(Event::FileLoaded)) => loaded = true,
            Some(Ok(Event::EndFile(reason))) => {
                finished = reason == libmpv2::mpv_end_file_reason::Eof;
                break;
            }
            Some(Err(error)) => return Err(error.into()),
            _ => (),
        }
    }
    host.mpv.command("stop", &[])?;
    let close_deadline = Instant::now() + Duration::from_secs(2);
    while counts.closed.load(Ordering::SeqCst) == 0 && Instant::now() < close_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let opened = counts.opened.load(Ordering::SeqCst);
    let read_bytes = counts.read.load(Ordering::SeqCst);
    let closed = counts.closed.load(Ordering::SeqCst);
    if !loaded || !finished || opened == 0 || read_bytes < 44 || closed != opened {
        return Err("custom protocol did not load, read, and close cleanly".into());
    }
    if counts.state_dropped.load(Ordering::SeqCst) != 0 {
        return Err("protocol state was dropped before mpv context shutdown".into());
    }
    drop(host);
    if counts.state_dropped.load(Ordering::SeqCst) != 1 {
        return Err("protocol state was not freed after mpv context shutdown".into());
    }
    Ok(RunReport {
        version,
        counts,
        opened,
        read_bytes,
        closed,
    })
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let report = run_once()?;
    let dropped = report.counts.state_dropped.load(Ordering::SeqCst);
    println!(
        "mpv={}; custom protocol: loaded=true, eof=true, opens={}, bytes_read={}, closes={}, state_dropped={dropped}",
        report.version, report.opened, report.read_bytes, report.closed
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("libmpv experiment failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wave_header_and_protocol_reads_are_consistent() {
        let data = make_wav();
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(&data[8..12], b"WAVE");
        let counts = Arc::new(Counts::default());
        let mut state = State {
            data: data.clone(),
            counts: counts.clone(),
        };
        let mut stream = open(&mut state, "rilltest://calibration.wav");
        let mut buffer = [0 as c_char; 4];
        assert_eq!(read(&mut stream, &mut buffer), 4);
        assert_eq!(buffer.map(|b| b as u8), *b"RIFF");
        assert_eq!(seek(&mut stream, -1), -1);
        assert_eq!(seek(&mut stream, 0), 0);
        assert_eq!(size(&mut stream), data.len() as i64);
        close(Box::new(stream));
        assert_eq!(counts.closed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn protocol_host_frees_state_only_after_mpv_shutdown() {
        for _ in 0..2 {
            let report = run_once().expect("custom protocol run failed");
            assert_eq!(report.opened, report.closed);
            assert_eq!(report.counts.state_dropped.load(Ordering::SeqCst), 1);
        }
    }
}
