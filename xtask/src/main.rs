#[cfg(windows)]
mod loopback;
#[cfg(windows)]
mod qpc;
#[cfg(windows)]
mod screen;

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

const REVISION: &str = "993f9f1b63bd7a87292e05eda98d461ddc1f62c9";

fn fixture_name(name: &str) -> bool {
    name.ends_with(".m3u8")
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !name.starts_with('.')
}

fn download(name: &str, directory: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if !fixture_name(name) {
        return Err("fixture name must be a plain .m3u8 filename".into());
    }
    fs::create_dir_all(directory)?;
    let url = format!(
        "https://raw.githubusercontent.com/streamlink/streamlink/{REVISION}/tests/resources/hls/{name}"
    );
    let destination = directory.join(name);
    let status = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--output",
        ])
        .arg(&destination)
        .arg(url)
        .status()?;
    if !status.success() {
        let _ = fs::remove_file(destination);
        return Err("fixture download failed".into());
    }
    Ok(())
}

fn resolve(root: &Path, request_path: &str) -> Option<PathBuf> {
    let path = request_path.split('?').next()?.strip_prefix('/')?;
    // Reject encoded paths rather than interpreting ambiguous traversal sequences.
    if path.contains('%') || path.contains('\\') || path.is_empty() {
        return None;
    }
    let relative = Path::new(path);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let resolved = root.join(relative).canonicalize().ok()?;
    resolved.starts_with(root).then_some(resolved)
}

fn handle(mut stream: TcpStream, root: &Path) -> io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut request = [0_u8; 8192];
    let count = stream.read(&mut request)?;
    let first = std::str::from_utf8(&request[..count])
        .ok()
        .and_then(|s| s.lines().next());
    let mut parts = first.unwrap_or("").split_whitespace();
    let path = if parts.next() == Some("GET") {
        parts.next()
    } else {
        None
    };
    let file = path.and_then(|p| resolve(root, p));
    let body = file.as_ref().and_then(|p| fs::read(p).ok());
    let (status, content_type, body) = match body {
        Some(body) => {
            let kind = match file
                .as_deref()
                .and_then(Path::extension)
                .and_then(|e| e.to_str())
            {
                Some("html") => "text/html; charset=utf-8",
                Some("js") => "text/javascript; charset=utf-8",
                Some("m3u8") => "application/vnd.apple.mpegurl",
                Some("ts") => "video/mp2t",
                Some("mp4" | "m4s") => "video/mp4",
                _ => "application/octet-stream",
            };
            ("200 OK", kind, body)
        }
        None => ("404 Not Found", "text/plain", b"Not found".to_vec()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

fn capture_duration(value: &str) -> Result<u64, &'static str> {
    let seconds = value
        .parse::<u64>()
        .map_err(|_| "duration must be an integer from 1 to 60 seconds")?;
    if !(1..=60).contains(&seconds) {
        return Err("duration must be an integer from 1 to 60 seconds");
    }
    Ok(seconds)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    match args.as_slice() {
        [_, command, name, directory] if command == "fixture" => {
            download(name, Path::new(directory))
        }
        [_, command, path, seconds] if command == "loopback" => {
            let duration = capture_duration(seconds)?;
            #[cfg(windows)]
            { loopback::run_worker(Path::new(path), duration) }
            #[cfg(not(windows))]
            { let _ = (path, duration); Err("WASAPI requires Windows".into()) }
        }
        #[cfg(windows)]
        [_, command, path, seconds] if command == "loopback-worker" => {
            loopback::capture(Path::new(path), capture_duration(seconds)?)
        }
        #[cfg(windows)]
        [_, command, path, seconds, x, y, width, height] if command == "screen" => {
            let region = screen::Region { x: x.parse()?, y: y.parse()?, width: width.parse()?, height: height.parse()? };
            screen::capture(Path::new(path), capture_duration(seconds)?, region)
        }
        [_, command, channel] if command == "resolve-twitch" => {
            use rillcast_core::config::TwitchRemoteConfig;
            use rillcast_core::platform::StreamResolver;
            use rillcast_twitch::api::TwitchResolver;
            let resolver = TwitchResolver::new(TwitchRemoteConfig::default());
            let stream = resolver.resolve_stream(channel)?;
            println!(
                "twitch channel={} live={} variants={}",
                stream.channel.id,
                stream.is_live,
                stream.variants.len()
            );
            Ok(())
        }
        [_, command, video_id] if command == "resolve-youtube" => {
            use rillcast_core::config::YouTubeRemoteConfig;
            use rillcast_core::platform::StreamResolver;
            use rillcast_youtube::YouTubeResolver;
            let resolver = YouTubeResolver::new(YouTubeRemoteConfig::default());
            let stream = resolver.resolve_stream(video_id)?;
            println!(
                "youtube video={} live={} has_hls={}",
                stream.channel.id,
                stream.is_live,
                !stream.master_source.url.is_empty()
            );
            Ok(())
        }
        [_, command, directory] if command == "serve" => {
            let root = Path::new(directory).canonicalize()?;
            if !root.is_dir() {
                return Err("replay root must be a directory".into());
            }
            let listener = TcpListener::bind("127.0.0.1:8765")?;
            println!("Serving replay files on http://127.0.0.1:8765/");
            for stream in listener.incoming() {
                match stream.and_then(|s| handle(s, &root)) {
                    Ok(()) => (),
                    Err(error) => eprintln!("Replay request failed: {error}"),
                }
            }
            Ok(())
        }
        _ => Err(
            "usage: cargo run -p xtask -- fixture <name.m3u8> <directory> | serve <directory> | loopback <output.raw> <seconds> | screen <output.rgba> <seconds> <x> <y> <width> <height>"
                .into(),
        ),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_duration_is_bounded() {
        assert_eq!(capture_duration("1"), Ok(1));
        assert_eq!(capture_duration("60"), Ok(60));
        for invalid in ["0", "61", "-1", "no", "999999999999999999999999999"] {
            assert!(capture_duration(invalid).is_err());
        }
    }
    #[test]
    fn rejects_unsafe_fixture_names() {
        assert!(fixture_name("test_1.m3u8"));
        for name in ["../test.m3u8", ".hidden.m3u8", "test.txt", "a/b.m3u8"] {
            assert!(!fixture_name(name));
        }
    }
    #[test]
    fn replay_resolution_stays_in_root() -> io::Result<()> {
        let root = env::temp_dir().join(format!("rillcast-xtask-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        fs::write(root.join("test.m3u8"), b"#EXTM3U")?;
        let canonical = root.canonicalize()?;
        assert!(resolve(&canonical, "/test.m3u8?x=1").is_some());
        for path in [
            "/../test.m3u8",
            "/%2e%2e/test.m3u8",
            "/..\\test.m3u8",
            "/missing",
        ] {
            assert!(resolve(&canonical, path).is_none());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn replay_serves_updated_playlists_without_caching() -> io::Result<()> {
        let root = env::temp_dir().join(format!("rillcast-live-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        let root = root.canonicalize()?;
        fs::write(
            root.join("index.m3u8"),
            b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:1\n",
        )?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let address = listener.local_addr()?;
        let server_root = root.clone();
        let server = std::thread::spawn(move || -> io::Result<()> {
            for _ in 0..2 {
                let (stream, _) = listener.accept()?;
                handle(stream, &server_root)?;
            }
            Ok(())
        });
        let fetch = || -> io::Result<String> {
            let mut client = TcpStream::connect(address)?;
            client.write_all(b"GET /index.m3u8 HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
            let mut response = String::new();
            client.read_to_string(&mut response)?;
            Ok(response)
        };
        let first = fetch()?;
        fs::write(
            root.join("index.m3u8"),
            b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:2\n",
        )?;
        let second = fetch()?;
        server
            .join()
            .map_err(|_| io::Error::other("replay thread panicked"))??;
        assert!(first.contains("Cache-Control: no-store\r\n"));
        assert!(first.contains("MEDIA-SEQUENCE:1"));
        assert!(second.contains("MEDIA-SEQUENCE:2"));
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
