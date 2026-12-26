//! Minimal HTTP transport abstraction and Windows WinHTTP client.
//!
//! Unverified against live remote endpoints until L3 integration.

use crate::platform::PlatformError;

/// Response from an HTTP request.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Binary response from an HTTP request (for media segments).
#[derive(Debug, Clone)]
pub struct HttpBytesResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Transport abstraction so API logic is decoupled from live network I/O.
pub trait HttpTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, PlatformError>;
}

/// Binary transport abstraction for media segments and playlists.
pub trait HttpBytesTransport {
    fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpBytesResponse, PlatformError>;
}

/// Resolves a potentially relative URL against an HTTP/HTTPS `base` URL.
///
/// Normalizes `.` and `..` path segments and preserves `https://` / `http://`
/// schemes on absolute targets.
pub fn resolve_url(base: &str, target: &str) -> Option<String> {
    if target.starts_with("https://") || target.starts_with("http://") {
        return Some(target.to_string());
    }
    let scheme_end = base.find("://")?;
    let scheme = &base[..scheme_end];
    if target.starts_with("//") {
        return Some(format!("{scheme}:{target}"));
    }
    let host_start = scheme_end + 3;
    let host_end = base[host_start..]
        .find(['/', '?', '#'])
        .map(|i| host_start + i)
        .unwrap_or(base.len());
    let origin = &base[..host_end];

    let (target_path, target_suffix) = match target.find(['?', '#']) {
        Some(idx) => (&target[..idx], &target[idx..]),
        None => (target, ""),
    };

    let raw_path = if target_path.starts_with('/') {
        target_path.to_string()
    } else if target_path.is_empty() {
        let base_no_frag = base.split('#').next().unwrap_or(base);
        let base_path = base_no_frag[host_end..].split('?').next().unwrap_or("/");
        if base_path.is_empty() {
            "/".to_string()
        } else {
            base_path.to_string()
        }
    } else {
        let base_no_query = base[host_end..].split(['?', '#']).next().unwrap_or("");
        let dir = match base_no_query.rfind('/') {
            Some(idx) => &base_no_query[..=idx],
            None => "/",
        };
        format!("{dir}{target_path}")
    };

    let mut stack: Vec<&str> = Vec::new();
    let trailing_slash = raw_path.ends_with('/');
    for seg in raw_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let mut normalized = String::from("/");
    normalized.push_str(&stack.join("/"));
    if trailing_slash && normalized.len() > 1 {
        normalized.push('/');
    }
    Some(format!("{origin}{normalized}{target_suffix}"))
}

/// Native Windows WinHTTP transport (zero external TLS/HTTP dependencies).
#[derive(Debug, Default, Clone, Copy)]
pub struct WinHttpTransport;

impl WinHttpTransport {
    #[cfg(windows)]
    pub fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpBytesResponse, PlatformError> {
        winhttp_request_bytes(method, url, headers, body)
    }

    #[cfg(not(windows))]
    pub fn request_bytes(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(&str, &str)],
        _body: Option<&str>,
    ) -> Result<HttpBytesResponse, PlatformError> {
        Err(PlatformError::Network(
            "WinHTTP is only available on Windows".into(),
        ))
    }
}

#[cfg(windows)]
impl HttpBytesTransport for WinHttpTransport {
    fn request_bytes(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpBytesResponse, PlatformError> {
        winhttp_request_bytes(method, url, headers, body)
    }
}

#[cfg(not(windows))]
impl HttpBytesTransport for WinHttpTransport {
    fn request_bytes(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(&str, &str)],
        _body: Option<&str>,
    ) -> Result<HttpBytesResponse, PlatformError> {
        Err(PlatformError::Network(
            "WinHTTP is only available on Windows".into(),
        ))
    }
}

#[cfg(windows)]
impl HttpTransport for WinHttpTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> Result<HttpResponse, PlatformError> {
        let resp = winhttp_request_bytes(method, url, headers, body)?;
        let text = String::from_utf8(resp.body)
            .map_err(|_| PlatformError::Parse("response body is not valid UTF-8".into()))?;
        Ok(HttpResponse {
            status: resp.status,
            body: text,
        })
    }
}

#[cfg(not(windows))]
impl HttpTransport for WinHttpTransport {
    fn request(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(&str, &str)],
        _body: Option<&str>,
    ) -> Result<HttpResponse, PlatformError> {
        Err(PlatformError::Network(
            "WinHTTP is only available on Windows".into(),
        ))
    }
}

#[cfg(windows)]
fn parse_https_url(url: &str) -> Result<(&str, u16, &str), PlatformError> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| PlatformError::Network("only https URLs are supported".into()))?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .map_err(|_| PlatformError::Network("invalid port".into()))?,
        ),
        None => (host_port, 443),
    };
    if host.is_empty() {
        return Err(PlatformError::Network("empty host".into()));
    }
    Ok((host, port, path))
}

#[cfg(windows)]
fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct WinHttpHandle(*mut core::ffi::c_void);

#[cfg(windows)]
unsafe impl Send for WinHttpHandle {}
#[cfg(windows)]
unsafe impl Sync for WinHttpHandle {}

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
        }
    }
}

#[cfg(windows)]
fn shared_winhttp_session() -> Result<*mut core::ffi::c_void, PlatformError> {
    use std::sync::OnceLock;
    use windows_sys::Win32::Networking::WinHttp::*;

    static SESSION: OnceLock<WinHttpHandle> = OnceLock::new();
    if let Some(handle) = SESSION.get() {
        return Ok(handle.0);
    }
    let agent = to_wide_z("Rillcast/0.1");
    let raw = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if raw.is_null() {
        return Err(PlatformError::Network("WinHttpOpen failed".into()));
    }
    let handle = SESSION.get_or_init(|| WinHttpHandle(raw));
    if handle.0 != raw {
        unsafe { WinHttpCloseHandle(raw) };
    }
    Ok(handle.0)
}

#[cfg(windows)]
fn query_content_type(req: *mut core::ffi::c_void) -> Option<String> {
    use windows_sys::Win32::Networking::WinHttp::*;
    let mut size_bytes: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CONTENT_TYPE,
            std::ptr::null(),
            std::ptr::null_mut(),
            &raw mut size_bytes,
            std::ptr::null_mut(),
        );
    }
    if size_bytes == 0 || size_bytes > 4096 {
        return None;
    }
    let mut buf = vec![0_u16; (size_bytes as usize) / 2 + 1];
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CONTENT_TYPE,
            std::ptr::null(),
            buf.as_mut_ptr().cast(),
            &raw mut size_bytes,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let len = (size_bytes as usize) / 2;
    let s = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let trimmed = s.trim_end_matches('\0').trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(windows)]
fn winhttp_request_bytes(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<HttpBytesResponse, PlatformError> {
    use windows_sys::Win32::Networking::WinHttp::*;

    let (host, port, path) = parse_https_url(url)?;
    let session = shared_winhttp_session()?;

    let host_w = to_wide_z(host);
    let conn = WinHttpHandle(unsafe { WinHttpConnect(session, host_w.as_ptr(), port, 0) });
    if conn.0.is_null() {
        return Err(PlatformError::Network("WinHttpConnect failed".into()));
    }

    let method_w = to_wide_z(method);
    let path_w = to_wide_z(path);
    let req = WinHttpHandle(unsafe {
        WinHttpOpenRequest(
            conn.0,
            method_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if req.0.is_null() {
        return Err(PlatformError::Network("WinHttpOpenRequest failed".into()));
    }
    unsafe {
        WinHttpSetTimeouts(req.0, 10_000, 10_000, 15_000, 30_000);
    }

    let header_block: String = headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect();
    let header_w: Vec<u16> = header_block.encode_utf16().collect();
    let (hdr_ptr, hdr_len) = if header_w.is_empty() {
        (std::ptr::null(), 0)
    } else {
        (header_w.as_ptr(), header_w.len() as u32)
    };

    let body_bytes = body.map(str::as_bytes).unwrap_or(&[]);
    let body_len = u32::try_from(body_bytes.len())
        .map_err(|_| PlatformError::Network("request body too large".into()))?;
    let body_ptr = if body_bytes.is_empty() {
        std::ptr::null()
    } else {
        body_bytes.as_ptr() as *const _
    };

    let sent =
        unsafe { WinHttpSendRequest(req.0, hdr_ptr, hdr_len, body_ptr, body_len, body_len, 0) };
    if sent == 0 || unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
        return Err(PlatformError::Network("WinHTTP request failed".into()));
    }

    let mut status: u32 = 0;
    let mut status_size = std::mem::size_of::<u32>() as u32;
    let queried = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &raw mut status_size,
            std::ptr::null_mut(),
        )
    };
    if queried == 0 {
        return Err(PlatformError::Network("failed to read status code".into()));
    }

    let content_type = query_content_type(req.0);

    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        let mut avail: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(req.0, &raw mut avail) } == 0 {
            return Err(PlatformError::Network(
                "WinHttpQueryDataAvailable failed".into(),
            ));
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read: u32 = 0;
        if unsafe { WinHttpReadData(req.0, buf.as_mut_ptr().cast(), to_read, &raw mut read) } == 0 {
            return Err(PlatformError::Network("WinHttpReadData failed".into()));
        }
        if read == 0 {
            break;
        }
        out.extend_from_slice(&buf[..read as usize]);
        if out.len() > 32 * 1024 * 1024 {
            return Err(PlatformError::Network(
                "response exceeded 32 MiB limit".into(),
            ));
        }
    }

    Ok(HttpBytesResponse {
        status: u16::try_from(status).unwrap_or(500),
        content_type,
        body: out,
    })
}

/// Native Windows WinHTTP WebSocket client for `wss://` streams (e.g. Twitch IRC).
/// Unverified against live Twitch IRC until L3 integration.
#[cfg(windows)]
pub struct WinHttpWebSocket {
    // Field order matters: Rust drops fields in declaration order, so the
    // websocket handle must be declared before its parent connection handle.
    ws: WinHttpHandle,
    _conn: WinHttpHandle,
}

#[cfg(windows)]
impl Drop for WinHttpWebSocket {
    /// Best-effort close handshake (1000 = normal closure) before the handles
    /// are released; failures are ignored because the socket may already be gone.
    fn drop(&mut self) {
        if !self.ws.0.is_null() {
            let _ = unsafe {
                windows_sys::Win32::Networking::WinHttp::WinHttpWebSocketClose(
                    self.ws.0,
                    1000,
                    std::ptr::null(),
                    0,
                )
            };
        }
    }
}

#[cfg(windows)]
impl WinHttpWebSocket {
    pub fn connect(wss_url: &str) -> Result<Self, PlatformError> {
        use windows_sys::Win32::Networking::WinHttp::*;

        let rest = wss_url
            .strip_prefix("wss://")
            .ok_or_else(|| PlatformError::Network("only wss URLs are supported".into()))?;
        let (host_port, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) => (
                h,
                p.parse::<u16>()
                    .map_err(|_| PlatformError::Network("invalid port".into()))?,
            ),
            None => (host_port, 443),
        };
        let session = shared_winhttp_session()?;
        let host_w = to_wide_z(host);
        let conn = WinHttpHandle(unsafe { WinHttpConnect(session, host_w.as_ptr(), port, 0) });
        if conn.0.is_null() {
            return Err(PlatformError::Network("WinHttpConnect failed".into()));
        }
        let get_w = to_wide_z("GET");
        let path_w = to_wide_z(path);
        let req = WinHttpHandle(unsafe {
            WinHttpOpenRequest(
                conn.0,
                get_w.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        });
        if req.0.is_null() {
            return Err(PlatformError::Network("WinHttpOpenRequest failed".into()));
        }
        let rx_timeout_ms: u32 = 2_000;
        let _ = unsafe {
            WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_RECEIVE_TIMEOUT,
                (&raw const rx_timeout_ms).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        let upgraded = unsafe {
            WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET,
                std::ptr::null(),
                0,
            )
        };
        if upgraded == 0
            || unsafe { WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) }
                == 0
            || unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0
        {
            return Err(PlatformError::Network("WebSocket handshake failed".into()));
        }
        let ws = WinHttpHandle(unsafe { WinHttpWebSocketCompleteUpgrade(req.0, 0) });
        if ws.0.is_null() {
            return Err(PlatformError::Network("WebSocket upgrade failed".into()));
        }
        Ok(Self { ws, _conn: conn })
    }

    pub fn send_text(&self, text: &str) -> Result<(), PlatformError> {
        use windows_sys::Win32::Networking::WinHttp::*;
        let bytes = text.as_bytes();
        let len = u32::try_from(bytes.len())
            .map_err(|_| PlatformError::Network("WebSocket frame too large".into()))?;
        let rc = unsafe {
            WinHttpWebSocketSend(
                self.ws.0,
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
                bytes.as_ptr() as *mut _,
                len,
            )
        };
        if rc != 0 {
            return Err(PlatformError::Network("WinHttpWebSocketSend failed".into()));
        }
        Ok(())
    }

    pub fn receive_text(&self) -> Result<Option<String>, PlatformError> {
        use windows_sys::Win32::Networking::WinHttp::*;
        let mut out = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            let mut read: u32 = 0;
            let mut buf_type: WINHTTP_WEB_SOCKET_BUFFER_TYPE = 0;
            let rc = unsafe {
                WinHttpWebSocketReceive(
                    self.ws.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &raw mut read,
                    &raw mut buf_type,
                )
            };
            if rc == ERROR_WINHTTP_TIMEOUT {
                return Err(PlatformError::Timeout);
            }
            if rc != 0 {
                return Err(PlatformError::Network(
                    "WinHttpWebSocketReceive failed".into(),
                ));
            }
            if buf_type == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE {
                return Ok(None);
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > 1024 * 1024 {
                return Err(PlatformError::Network("WebSocket message too large".into()));
            }
            if buf_type == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE
                || buf_type == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE
            {
                break;
            }
        }
        String::from_utf8(out)
            .map(Some)
            .map_err(|_| PlatformError::Parse("WebSocket text is not UTF-8".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_url;

    #[test]
    fn resolves_relative_dot_and_protocol_relative_urls() {
        let base = "https://edge.example.invalid/hls/v1/master.m3u8?token=abc";
        assert_eq!(
            resolve_url(base, "seg0.m4s?x=1").as_deref(),
            Some("https://edge.example.invalid/hls/v1/seg0.m4s?x=1")
        );
        assert_eq!(
            resolve_url(base, "../v2/init.mp4").as_deref(),
            Some("https://edge.example.invalid/hls/v2/init.mp4")
        );
        assert_eq!(
            resolve_url(base, "/root/seg.ts").as_deref(),
            Some("https://edge.example.invalid/root/seg.ts")
        );
        assert_eq!(
            resolve_url(base, "//cdn2.example.invalid/live/a.m3u8").as_deref(),
            Some("https://cdn2.example.invalid/live/a.m3u8")
        );
    }
}
