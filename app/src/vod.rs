use rillcast_core::http::{HttpBytesTransport, HttpTransport, WinHttpTransport, resolve_url};
use rillcast_core::platform::PlatformError;
use rillcast_twitch::api::TwitchResolver;
use serde::Serialize;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VodError {
    Cancelled,
    Message(String),
}

impl fmt::Display for VodError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("已取消下載"),
            Self::Message(msg) => f.write_str(msg),
        }
    }
}

impl Error for VodError {}

#[derive(Debug, Clone, Serialize)]
pub struct VodDownloadProgress {
    pub vod_id: String,
    pub status: String,
    pub completed_segments: usize,
    pub total_segments: usize,
    pub bytes_written: u64,
    pub output_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VodSegmentPlan {
    pub is_fmp4: bool,
    pub init_segment: Option<String>,
    pub segments: Vec<String>,
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_vod_filename(title: &str, vod_id: &str, is_fmp4: bool) -> String {
    let mut clean: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    clean = clean.trim().trim_matches('.').to_string();
    if clean.chars().count() > 60 {
        clean = clean.chars().take(60).collect();
    }
    if clean.is_empty() || is_windows_reserved_stem(&clean) {
        clean = if clean.is_empty() {
            "twitch_vod".to_string()
        } else {
            format!("_{clean}")
        };
    }
    let clean_id: String = vod_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    let safe_id = if clean_id.is_empty() {
        "vod"
    } else {
        &clean_id
    };
    let ext = if is_fmp4 { "mp4" } else { "ts" };
    format!("{clean}_{safe_id}.{ext}")
}

fn unique_output_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("twitch_vod");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    for idx in 1..=9999 {
        let next = dir.join(format!("{stem} ({idx}).{ext}"));
        if !next.exists() {
            return next;
        }
    }
    candidate
}

pub fn parse_vod_media_segments(
    playlist_url: &str,
    body: &str,
) -> Result<VodSegmentPlan, PlatformError> {
    let mut init_segment = None;
    let mut segments = Vec::new();
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(uri) = extract_quoted_uri(rest)
                && let Some(abs) = resolve_url(playlist_url, uri)
            {
                init_segment = Some(abs);
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(abs) = resolve_url(playlist_url, line) {
            segments.push(abs);
        }
    }
    if segments.is_empty() {
        return Err(PlatformError::Parse(
            "VOD media playlist has no segments".into(),
        ));
    }
    Ok(VodSegmentPlan {
        is_fmp4: init_segment.is_some(),
        init_segment,
        segments,
    })
}

fn extract_quoted_uri(attrs: &str) -> Option<&str> {
    let idx = attrs.find("URI=\"")?;
    let after = &attrs[idx + 5..];
    let end = after.find('"')?;
    Some(&after[..end])
}

pub fn download_vod(
    resolver: &TwitchResolver<WinHttpTransport>,
    vod_id: &str,
    title: &str,
    preferred_quality: Option<&str>,
    downloads_dir: &Path,
    cancel_flag: &Arc<AtomicBool>,
    on_progress: impl FnMut(VodDownloadProgress),
) -> Result<PathBuf, VodError> {
    download_vod_with_transport(
        resolver,
        &WinHttpTransport,
        vod_id,
        title,
        preferred_quality,
        downloads_dir,
        cancel_flag,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn download_vod_with_transport<T: HttpTransport + HttpBytesTransport>(
    resolver: &TwitchResolver<T>,
    transport: &T,
    vod_id: &str,
    title: &str,
    preferred_quality: Option<&str>,
    downloads_dir: &Path,
    cancel_flag: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(VodDownloadProgress),
) -> Result<PathBuf, VodError> {
    let media_url = resolver
        .resolve_vod_media_url(vod_id, preferred_quality)
        .map_err(|e| VodError::Message(format!("無法解析 VOD：{e}")))?;

    let media_resp = transport
        .request("GET", &media_url, &[], None)
        .map_err(|e| VodError::Message(format!("下載 VOD 清單失敗：{e}")))?;
    if media_resp.status < 200 || media_resp.status >= 300 {
        return Err(VodError::Message(format!(
            "VOD 清單回應錯誤：{}",
            media_resp.status
        )));
    }

    let plan = parse_vod_media_segments(&media_url, &media_resp.body)
        .map_err(|e| VodError::Message(format!("解析 VOD 分段失敗：{e}")))?;

    fs::create_dir_all(downloads_dir)
        .map_err(|e| VodError::Message(format!("建立下載資料夾失敗：{e}")))?;
    let filename = sanitize_vod_filename(title, vod_id, plan.is_fmp4);
    let output_path = unique_output_path(downloads_dir, &filename);
    let part_path = output_path.with_extension(format!(
        "{}.part",
        output_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin")
    ));
    let mut out_file =
        File::create(&part_path).map_err(|e| VodError::Message(format!("建立輸出檔失敗：{e}")))?;
    let output_display = output_path.display().to_string();

    let total_segments = plan.segments.len();
    let mut bytes_written: u64 = 0;

    let download_result: Result<(), VodError> = (|| {
        if let Some(ref init_url) = plan.init_segment {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err(VodError::Cancelled);
            }
            let resp = transport
                .request_bytes("GET", init_url, &[], None)
                .map_err(|e| VodError::Message(format!("下載初始化分段失敗：{e}")))?;
            if resp.status < 200 || resp.status >= 300 {
                return Err(VodError::Message(format!(
                    "初始化分段回應錯誤：{}",
                    resp.status
                )));
            }
            out_file
                .write_all(&resp.body)
                .map_err(|e| VodError::Message(format!("寫入檔案失敗：{e}")))?;
            bytes_written += resp.body.len() as u64;
        }

        for (idx, seg_url) in plan.segments.iter().enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err(VodError::Cancelled);
            }
            let resp = transport
                .request_bytes("GET", seg_url, &[], None)
                .map_err(|e| {
                    VodError::Message(format!("下載分段 {}/{total_segments} 失敗：{e}", idx + 1))
                })?;
            if resp.status < 200 || resp.status >= 300 {
                return Err(VodError::Message(format!("分段回應錯誤：{}", resp.status)));
            }
            out_file
                .write_all(&resp.body)
                .map_err(|e| VodError::Message(format!("寫入檔案失敗：{e}")))?;
            bytes_written += resp.body.len() as u64;

            if idx == 0 || (idx + 1) % 5 == 0 || idx + 1 == total_segments {
                on_progress(VodDownloadProgress {
                    vod_id: vod_id.to_string(),
                    status: "downloading".into(),
                    completed_segments: idx + 1,
                    total_segments,
                    bytes_written,
                    output_path: output_display.clone(),
                });
            }
        }

        out_file
            .sync_all()
            .map_err(|e| VodError::Message(format!("完成檔案寫入失敗：{e}")))?;
        Ok(())
    })();

    drop(out_file);
    if let Err(err) = download_result {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    fs::rename(&part_path, &output_path).map_err(|e| {
        let _ = fs::remove_file(&part_path);
        VodError::Message(format!("移動完成檔案失敗：{e}"))
    })?;

    on_progress(VodDownloadProgress {
        vod_id: vod_id.to_string(),
        status: "completed".into(),
        completed_segments: total_segments,
        total_segments,
        bytes_written,
        output_path: output_display,
    });
    Ok(output_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_filename_characters_and_traversal() {
        let name = sanitize_vod_filename("Day 1: Finals <Live> / Part*2?", "987654", false);
        assert_eq!(name, "Day 1_ Finals _Live_ _ Part_2__987654.ts");
        let fmp4 = sanitize_vod_filename("Stream", "123", true);
        assert_eq!(fmp4, "Stream_123.mp4");

        let traversal = sanitize_vod_filename("CON", "..\\..\\evil", false);
        assert!(!traversal.contains(".."));
        assert!(!traversal.contains('\\'));
        assert!(!traversal.contains('/'));
        assert!(traversal.starts_with("_CON_"));
    }

    #[test]
    fn parses_ts_and_fmp4_vod_media_playlists() {
        let ts_body = "#EXTM3U\n#EXTINF:10.0,\n0.ts\n#EXTINF:10.0,\n1.ts\n";
        let ts_plan =
            parse_vod_media_segments("https://cdn.example/vod/chunked/index.m3u8", ts_body)
                .expect("parses ts plan");
        assert!(!ts_plan.is_fmp4);
        assert_eq!(
            ts_plan.segments,
            vec![
                "https://cdn.example/vod/chunked/0.ts",
                "https://cdn.example/vod/chunked/1.ts",
            ]
        );

        let fmp4_body = "#EXTM3U\n#EXT-X-MAP:URI=\"init-0.mp4\"\n#EXTINF:4.0,\nseg-1.m4s\n";
        let fmp4_plan =
            parse_vod_media_segments("https://cdn.example/vod/hevc/index.m3u8", fmp4_body)
                .expect("parses fmp4 plan");
        assert!(fmp4_plan.is_fmp4);
        assert_eq!(
            fmp4_plan.init_segment.as_deref(),
            Some("https://cdn.example/vod/hevc/init-0.mp4")
        );
        assert_eq!(
            fmp4_plan.segments,
            vec!["https://cdn.example/vod/hevc/seg-1.m4s"]
        );
    }

    #[test]
    fn download_vod_uses_part_file_cleans_up_on_error_and_avoids_collisions() {
        use rillcast_core::config::TwitchRemoteConfig;
        use rillcast_core::http::{HttpBytesResponse, HttpResponse};

        #[derive(Clone, Copy)]
        struct MockVodTransport {
            fail_second_segment: bool,
        }

        impl HttpTransport for MockVodTransport {
            fn request(
                &self,
                _method: &str,
                url: &str,
                _headers: &[(&str, &str)],
                _body: Option<&str>,
            ) -> Result<HttpResponse, PlatformError> {
                if url.contains("gql.twitch.tv") {
                    Ok(HttpResponse {
                        status: 200,
                        body: r#"{"data":{"videoPlaybackAccessToken":{"value":"tok","signature":"sig"}}}"#.into(),
                    })
                } else if url.contains("usher.ttvnw.net") {
                    Ok(HttpResponse {
                        status: 200,
                        body: "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080\nhttps://cdn.example.invalid/vod/index.m3u8\n".into(),
                    })
                } else {
                    Ok(HttpResponse {
                        status: 200,
                        body: "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2.0,\nseg1.m4s\n#EXTINF:2.0,\nseg2.m4s\n".into(),
                    })
                }
            }
        }

        impl HttpBytesTransport for MockVodTransport {
            fn request_bytes(
                &self,
                _method: &str,
                url: &str,
                _headers: &[(&str, &str)],
                _body: Option<&str>,
            ) -> Result<HttpBytesResponse, PlatformError> {
                if url.ends_with("init.mp4") {
                    Ok(HttpBytesResponse {
                        status: 200,
                        content_type: Some("video/mp4".into()),
                        body: b"INIT".to_vec(),
                    })
                } else if url.ends_with("seg1.m4s") {
                    Ok(HttpBytesResponse {
                        status: 200,
                        content_type: Some("video/mp4".into()),
                        body: b"SEG1".to_vec(),
                    })
                } else if self.fail_second_segment {
                    Ok(HttpBytesResponse {
                        status: 500,
                        content_type: None,
                        body: Vec::new(),
                    })
                } else {
                    Ok(HttpBytesResponse {
                        status: 200,
                        content_type: Some("video/mp4".into()),
                        body: b"SEG2".to_vec(),
                    })
                }
            }
        }

        let tmp = std::env::temp_dir().join(format!("rillcast-vod-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let cancel = Arc::new(AtomicBool::new(false));

        let ok_transport = MockVodTransport {
            fail_second_segment: false,
        };
        let resolver_ok =
            TwitchResolver::with_transport(TwitchRemoteConfig::default(), ok_transport);
        let first = download_vod_with_transport(
            &resolver_ok,
            &ok_transport,
            "12345",
            "My VOD",
            None,
            &tmp,
            &cancel,
            |_| {},
        )
        .expect("downloads first vod");
        assert_eq!(fs::read(&first).unwrap(), b"INITSEG1SEG2");
        assert!(!tmp.join("My VOD_12345.mp4.part").exists());

        // Second download with same title/id must not overwrite first.
        let second = download_vod_with_transport(
            &resolver_ok,
            &ok_transport,
            "12345",
            "My VOD",
            None,
            &tmp,
            &cancel,
            |_| {},
        )
        .expect("downloads second vod with unique name");
        assert_ne!(first, second);
        assert!(second.exists());

        // Failing download must clean up its .part file and leave no partial output.
        let err_transport = MockVodTransport {
            fail_second_segment: true,
        };
        let resolver_err =
            TwitchResolver::with_transport(TwitchRemoteConfig::default(), err_transport);
        let err = download_vod_with_transport(
            &resolver_err,
            &err_transport,
            "99999",
            "Broken VOD",
            None,
            &tmp,
            &cancel,
            |_| {},
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("500"));
        assert!(!tmp.join("Broken VOD_99999.mp4").exists());
        assert!(!tmp.join("Broken VOD_99999.mp4.part").exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
