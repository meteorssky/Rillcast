//! Localhost HLS proxy for WebView2 `--mvp` mode.
//!
//! Keeps upstream tokens/URLs out of WebView2 DOM, bypasses browser CORS,
//! and preserves all ad segments while rewriting playlist URIs to opaque IDs.

use rillcast_core::http::{WinHttpTransport, resolve_url};
use std::collections::{HashMap, VecDeque, hash_map::RandomState};
use std::hash::BuildHasher;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const MAX_PROXY_ENTRIES: usize = 4096;

fn generate_opaque_id(counter: u64) -> String {
    let hi = RandomState::new().hash_one(counter);
    let lo = RandomState::new().hash_one(counter.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    format!("{hi:016x}{lo:016x}")
}

pub fn is_allowed_upstream_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(host_port)
        .to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    const ALLOWED_SUFFIXES: &[&str] = &[
        "ttvnw.net",
        "twitch.tv",
        "twitchsvc.net",
        "googlevideo.com",
        "youtube.com",
        "ytimg.com",
        "ggpht.com",
    ];
    let allowed = ALLOWED_SUFFIXES
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")));
    #[cfg(test)]
    let allowed = allowed || host.ends_with(".example.invalid");
    allowed
}

#[derive(Default)]
struct ProxyTable {
    by_id: HashMap<String, String>,
    by_url: HashMap<String, String>,
    order: VecDeque<String>,
    next_id: u64,
}

impl ProxyTable {
    fn touch(&mut self, id: &str) {
        if let Some(pos) = self.order.iter().position(|existing| existing == id) {
            self.order.remove(pos);
            self.order.push_back(id.to_string());
        }
    }

    fn register(&mut self, upstream_url: String) -> Option<String> {
        if !is_allowed_upstream_url(&upstream_url) {
            return None;
        }
        if let Some(existing) = self.by_url.get(&upstream_url).cloned() {
            self.touch(&existing);
            return Some(existing);
        }
        self.next_id += 1;
        let id = generate_opaque_id(self.next_id);
        if self.by_id.len() >= MAX_PROXY_ENTRIES
            && let Some(oldest_id) = self.order.pop_front()
            && let Some(old_url) = self.by_id.remove(&oldest_id)
        {
            self.by_url.remove(&old_url);
        }
        self.order.push_back(id.clone());
        self.by_url.insert(upstream_url.clone(), id.clone());
        self.by_id.insert(id.clone(), upstream_url);
        Some(id)
    }

    fn get(&mut self, id: &str) -> Option<String> {
        let url = self.by_id.get(id).cloned()?;
        self.touch(id);
        Some(url)
    }
}

pub struct LocalHlsProxy {
    addr: SocketAddr,
    table: Arc<Mutex<ProxyTable>>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
}

impl LocalHlsProxy {
    pub fn start(mvp_html: String) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let table = Arc::new(Mutex::new(ProxyTable::default()));
        let html = Arc::new(mvp_html);
        let hls_js_bytes = load_hls_min_js();
        if hls_js_bytes.is_empty() {
            eprintln!("WARN: hls.min.js not found; WebView2 HLS playback will be unavailable");
        }
        let hls_js = Arc::new(hls_js_bytes);

        let (tx, rx) = mpsc::sync_channel::<TcpStream>(64);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..8 {
            let rx_w = Arc::clone(&rx);
            let t = Arc::clone(&table);
            let h = Arc::clone(&html);
            let j = Arc::clone(&hls_js);
            std::thread::spawn(move || {
                loop {
                    let stream = {
                        let guard = rx_w.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok(stream) = stream else {
                        break;
                    };
                    let _ = handle_client(stream, addr, &t, &h, &j);
                }
            });
        }

        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let accept_shutdown = Arc::clone(&shutdown);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if accept_shutdown.load(std::sync::atomic::Ordering::Acquire) {
                    drop(stream);
                    break;
                }
                if tx.try_send(stream).is_err() {
                    // Drop excess connections when worker queue is saturated.
                }
            }
        });

        Ok(Self {
            addr,
            table,
            shutdown,
        })
    }

    pub fn shutdown(&self) {
        if !self
            .shutdown
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            let _ = TcpStream::connect_timeout(&self.addr, std::time::Duration::from_millis(50));
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn register_source(&self, upstream_url: String) -> Option<String> {
        let mut guard = self.table.lock().unwrap_or_else(|e| e.into_inner());
        let id = guard.register(upstream_url)?;
        Some(format!("http://{}/hls/{id}", self.addr))
    }
}

impl Drop for LocalHlsProxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn load_hls_min_js() -> Vec<u8> {
    let mut candidates = Vec::new();
    if let Ok(custom) = std::env::var("RILLCAST_HLS_JS_PATH") {
        candidates.push(PathBuf::from(custom));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("hls.min.js"));
    }
    candidates.push(PathBuf::from(
        "experiments/webview/node_modules/hls.js/dist/hls.min.js",
    ));
    candidates.push(PathBuf::from("hls.min.js"));
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            return bytes;
        }
    }
    Vec::new()
}

fn is_valid_local_request(req: &str, addr: SocketAddr) -> bool {
    let expected_host = addr.to_string();
    let expected_localhost = format!("localhost:{}", addr.port());
    let expected_origin = format!("http://{addr}");
    for line in req.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, val)) = line.split_once(':') {
            let val = val.trim();
            if name.eq_ignore_ascii_case("host")
                && val != expected_host
                && val != expected_localhost
            {
                return false;
            }
            if name.eq_ignore_ascii_case("origin") && val != expected_origin && val != "null" {
                return false;
            }
        }
    }
    true
}

fn read_http_request(stream: &mut TcpStream) -> std::io::Result<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::with_capacity(2048);
    let mut buf = [0_u8; 1024];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.windows(4).any(|w| w == b"\r\n\r\n") || raw.len() >= 16 * 1024 {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

fn extract_header<'a>(req: &'a str, header_name: &str) -> Option<&'a str> {
    for line in req.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case(header_name)
        {
            return Some(val.trim());
        }
    }
    None
}

fn handle_client(
    mut stream: TcpStream,
    addr: SocketAddr,
    table: &Arc<Mutex<ProxyTable>>,
    mvp_html: &str,
    hls_js: &[u8],
) -> std::io::Result<()> {
    let req = read_http_request(&mut stream)?;
    if req.is_empty() {
        return Ok(());
    }
    let proxy_origin = format!("http://{addr}");
    if !is_valid_local_request(&req, addr) {
        return write_response(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            &proxy_origin,
            b"forbidden",
            false,
        );
    }
    let mut parts = req.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let is_head = method.eq_ignore_ascii_case("HEAD");

    if method.eq_ignore_ascii_case("OPTIONS") {
        let header = format!(
            "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {proxy_origin}\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Range\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return stream.write_all(header.as_bytes());
    }
    if !method.eq_ignore_ascii_case("GET") && !is_head {
        return write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            &proxy_origin,
            b"method not allowed",
            is_head,
        );
    }

    if path == "/" {
        return write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            &proxy_origin,
            mvp_html.as_bytes(),
            is_head,
        );
    }
    if path == "/hls.min.js" {
        if hls_js.is_empty() {
            return write_response(
                &mut stream,
                "404 Not Found",
                "text/plain",
                &proxy_origin,
                b"hls.min.js not found",
                is_head,
            );
        }
        return write_response(
            &mut stream,
            "200 OK",
            "application/javascript; charset=utf-8",
            &proxy_origin,
            hls_js,
            is_head,
        );
    }

    if let Some(id) = path.strip_prefix("/hls/") {
        let id = id.split('?').next().unwrap_or(id);
        let upstream = table.lock().unwrap_or_else(|e| e.into_inner()).get(id);
        let Some(upstream_url) = upstream else {
            return write_response(
                &mut stream,
                "404 Not Found",
                "text/plain",
                &proxy_origin,
                b"unknown stream",
                is_head,
            );
        };
        let mut req_headers = Vec::new();
        if let Some(range) = extract_header(&req, "Range") {
            req_headers.push(("Range", range));
        }
        let transport = WinHttpTransport;
        let Ok(resp) = transport.request_bytes("GET", &upstream_url, &req_headers, None) else {
            return write_response(
                &mut stream,
                "502 Bad Gateway",
                "text/plain",
                &proxy_origin,
                b"upstream error",
                is_head,
            );
        };
        if resp.status < 200 || resp.status >= 300 {
            return write_response(
                &mut stream,
                "502 Bad Gateway",
                "text/plain",
                &proxy_origin,
                b"upstream status",
                is_head,
            );
        }
        let is_m3u8 = resp
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("mpegurl"))
            || resp.body.starts_with(b"#EXTM3U")
            || resp.body.starts_with(b"\xef\xbb\xbf#EXTM3U")
            || upstream_url
                .split('?')
                .next()
                .is_some_and(|p| p.ends_with(".m3u8"));
        if is_m3u8 {
            let text = String::from_utf8_lossy(&resp.body);
            let mut guard = table.lock().unwrap_or_else(|e| e.into_inner());
            let rewritten = rewrite_playlist(&text, &upstream_url, &proxy_origin, &mut guard);
            return write_response(
                &mut stream,
                "200 OK",
                "application/vnd.apple.mpegurl; charset=utf-8",
                &proxy_origin,
                rewritten.as_bytes(),
                is_head,
            );
        }
        let status_line = if resp.status == 206 {
            "206 Partial Content"
        } else {
            "200 OK"
        };
        let content_type = resp
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        return write_response(
            &mut stream,
            status_line,
            content_type,
            &proxy_origin,
            &resp.body,
            is_head,
        );
    }

    write_response(
        &mut stream,
        "404 Not Found",
        "text/plain",
        &proxy_origin,
        b"not found",
        is_head,
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    allowed_origin: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: {allowed_origin}\r\nVary: Origin\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if head_only {
        Ok(())
    } else {
        stream.write_all(body)
    }
}

fn rewrite_playlist(
    playlist: &str,
    base_url: &str,
    proxy_base: &str,
    table: &mut ProxyTable,
) -> String {
    let mut out = String::with_capacity(playlist.len());
    for line in playlist.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rewritten_tag) = rewrite_tag_uri(trimmed, base_url, proxy_base, table) {
            out.push_str(&rewritten_tag);
        } else if trimmed.starts_with('#') {
            out.push_str(trimmed);
        } else if let Some(abs) = resolve_url(base_url, trimmed)
            && let Some(id) = table.register(abs)
        {
            out.push_str(&format!("{proxy_base}/hls/{id}"));
        } else {
            out.push_str(trimmed);
        }
        out.push('\n');
    }
    out
}

fn rewrite_tag_uri(
    line: &str,
    base_url: &str,
    proxy_base: &str,
    table: &mut ProxyTable,
) -> Option<String> {
    if !(line.starts_with("#EXT-X-MAP:")
        || line.starts_with("#EXT-X-MEDIA:")
        || line.starts_with("#EXT-X-KEY:"))
    {
        return None;
    }
    let marker = "URI=\"";
    let start = line.find(marker)? + marker.len();
    let end = start + line[start..].find('"')?;
    let raw_uri = &line[start..end];
    let abs = resolve_url(base_url, raw_uri)?;
    let id = table.register(abs)?;
    Some(format!(
        "{}{proxy_base}/hls/{id}{}",
        &line[..start],
        &line[end..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_relative_and_tag_uris_without_exposing_upstream_tokens() {
        let mut table = ProxyTable::default();
        let m3u8 = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXT-X-DISCONTINUITY\n#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\"\n#EXTINF:2.0,\nad_seg.m4s?secret=abc\n";
        let rewritten = rewrite_playlist(
            m3u8,
            "https://edge.example.invalid/hls/master.m3u8?token=xyz",
            "http://127.0.0.1:9999",
            &mut table,
        );
        assert!(rewritten.contains("#EXT-X-MAP:URI=\"http://127.0.0.1:9999/hls/"));
        assert!(rewritten.contains("#EXT-X-DATERANGE:ID=\"stitched-ad-1\""));
        assert!(!rewritten.contains("init.mp4"));
        assert!(!rewritten.contains("ad_seg.m4s"));
        assert!(!rewritten.contains("secret=abc"));
        assert!(!rewritten.contains("token=xyz"));
        assert_ne!(
            table.register("https://edge.example.invalid/a".into()),
            Some("s1".to_string())
        );
    }

    #[test]
    fn blocks_ssrf_hosts_and_invalid_origins() {
        assert!(is_allowed_upstream_url(
            "https://video-weaver.jfk01.hls.ttvnw.net/v1/playlist/abc.m3u8"
        ));
        assert!(is_allowed_upstream_url(
            "https://rr1---sn-abc.googlevideo.com/videoplayback"
        ));
        assert!(!is_allowed_upstream_url(
            "https://169.254.169.254/latest/meta-data/"
        ));
        assert!(!is_allowed_upstream_url("https://evil.com/seg.ts"));
        assert!(!is_allowed_upstream_url(
            "http://video-weaver.ttvnw.net/a.m3u8"
        ));

        let addr: SocketAddr = "127.0.0.1:8765".parse().unwrap();
        assert!(is_valid_local_request(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:8765\r\nOrigin: http://127.0.0.1:8765\r\n\r\n",
            addr
        ));
        assert!(!is_valid_local_request(
            "GET / HTTP/1.1\r\nHost: evil.com:8765\r\n\r\n",
            addr
        ));
        assert!(!is_valid_local_request(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:8765\r\nOrigin: https://evil.com\r\n\r\n",
            addr
        ));
    }

    #[test]
    fn local_proxy_loopback_enforces_origin_and_serves_routes() {
        let proxy = LocalHlsProxy::start("<html>ok</html>".to_string()).expect("starts proxy");
        let addr = proxy.addr;

        let send = |raw_req: &str| -> String {
            let mut stream = TcpStream::connect(addr).expect("connects");
            stream.write_all(raw_req.as_bytes()).expect("writes");
            let mut out = String::new();
            stream.read_to_string(&mut out).expect("reads");
            out
        };

        let root_resp = send(&format!("GET / HTTP/1.1\r\nHost: {addr}\r\n\r\n"));
        assert!(root_resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(root_resp.contains(&format!("Access-Control-Allow-Origin: http://{addr}")));
        assert!(root_resp.ends_with("<html>ok</html>"));

        let head_resp = send(&format!("HEAD / HTTP/1.1\r\nHost: {addr}\r\n\r\n"));
        assert!(head_resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(!head_resp.contains("<html>ok</html>"));

        let opt_resp = send(&format!(
            "OPTIONS /hls/abc HTTP/1.1\r\nHost: {addr}\r\n\r\n"
        ));
        assert!(opt_resp.starts_with("HTTP/1.1 204 No Content\r\n"));

        let bad_host = send("GET / HTTP/1.1\r\nHost: evil.invalid\r\n\r\n");
        assert!(bad_host.starts_with("HTTP/1.1 403 Forbidden\r\n"));

        let missing = send(&format!(
            "GET /hls/missing HTTP/1.1\r\nHost: {addr}\r\n\r\n"
        ));
        assert!(missing.starts_with("HTTP/1.1 404 Not Found\r\n"));
    }
}
