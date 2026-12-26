use rillcast_core::credentials::SecretToken;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct StreamlinkImport {
    pub twitch_oauth: Option<SecretToken>,
    pub twitch_client_integrity: Option<SecretToken>,
    pub youtube_cookie: Option<SecretToken>,
    pub preferred_quality: Option<String>,
    pub twitch_disable_ads: Option<bool>,
    pub twitch_low_latency: Option<bool>,
    pub applied_keys: Vec<String>,
    pub ignored_keys: Vec<String>,
}

impl StreamlinkImport {
    pub fn summary(&self) -> String {
        if self.applied_keys.is_empty() {
            if self.ignored_keys.is_empty() {
                return "未偵測到可套用的 Streamlink 設定".to_string();
            }
            return format!(
                "未找到可套用項目（略過 {} 項：{}）",
                self.ignored_keys.len(),
                self.ignored_keys.join(", ")
            );
        }
        if self.ignored_keys.is_empty() {
            format!("已套用：{}", self.applied_keys.join(", "))
        } else {
            format!(
                "已套用：{}（略過 {} 項）",
                self.applied_keys.join(", "),
                self.ignored_keys.len()
            )
        }
    }
}

/// Returns standard Windows Streamlink configuration file locations.
pub fn default_streamlink_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join("streamlink");
        paths.push(dir.join("config"));
        paths.push(dir.join("config.twitch"));
    }
    paths
}

/// Parses Streamlink `config` / `config.twitch` text into Rillcast settings & credentials.
pub fn parse_streamlink_config(content: &str) -> StreamlinkImport {
    let mut out = StreamlinkImport::default();
    let mut http_cookies: Vec<(String, String)> = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let line = line.strip_prefix("--").unwrap_or(line);
        let (raw_key, raw_val) = split_key_value(line);
        let key = raw_key.to_ascii_lowercase();
        let val = raw_val.map(unquote);

        match key.as_str() {
            "twitch-oauth-token" => {
                if let Some(tok) = val.filter(|s| !s.is_empty()) {
                    out.twitch_oauth = Some(SecretToken::new(strip_oauth_prefix(tok)));
                    push_unique(&mut out.applied_keys, "twitch-oauth-token");
                }
            }
            "twitch-api-header" => {
                if let Some(hdr) = val {
                    if let Some((h_name, h_val)) = hdr.split_once('=') {
                        let h_name_trim = h_name.trim();
                        let h_val_trim = unquote(h_val.trim());
                        if h_name_trim.eq_ignore_ascii_case("Authorization") {
                            let tok = strip_oauth_prefix(h_val_trim);
                            if !tok.is_empty() {
                                out.twitch_oauth = Some(SecretToken::new(tok));
                                push_unique(
                                    &mut out.applied_keys,
                                    "twitch-api-header(Authorization)",
                                );
                            }
                        } else if h_name_trim.eq_ignore_ascii_case("Client-Integrity") {
                            if !h_val_trim.is_empty() {
                                out.twitch_client_integrity =
                                    Some(SecretToken::new(h_val_trim.to_string()));
                                push_unique(
                                    &mut out.applied_keys,
                                    "twitch-api-header(Client-Integrity)",
                                );
                            }
                        } else {
                            push_unique(&mut out.ignored_keys, &key);
                        }
                    } else {
                        push_unique(&mut out.ignored_keys, &key);
                    }
                }
            }
            "http-header" => {
                if let Some(hdr) = val
                    && let Some((h_name, h_val)) = hdr.split_once('=')
                    && h_name.trim().eq_ignore_ascii_case("Cookie")
                {
                    for pair in h_val.split(';') {
                        if let Some((ck, cv)) = pair.trim().split_once('=') {
                            http_cookies.push((ck.trim().to_string(), cv.trim().to_string()));
                        }
                    }
                } else {
                    push_unique(&mut out.ignored_keys, &key);
                }
            }
            "http-cookie" => {
                if let Some(cookie) = val
                    && let Some((ck, cv)) = cookie.split_once('=')
                {
                    http_cookies.push((ck.trim().to_string(), cv.trim().to_string()));
                }
            }
            "default-stream" | "stream" => {
                if let Some(q) = val.filter(|s| !s.is_empty()) {
                    let first = q.split(',').next().unwrap_or(q).trim();
                    if !first.eq_ignore_ascii_case("best") && !first.eq_ignore_ascii_case("source")
                    {
                        out.preferred_quality = Some(first.to_string());
                    } else {
                        out.preferred_quality = None;
                    }
                    push_unique(&mut out.applied_keys, &key);
                }
            }
            "twitch-disable-ads" => {
                out.twitch_disable_ads = Some(parse_bool(val));
                push_unique(&mut out.applied_keys, "twitch-disable-ads");
            }
            "twitch-low-latency" => {
                out.twitch_low_latency = Some(parse_bool(val));
                push_unique(&mut out.applied_keys, "twitch-low-latency");
            }
            _ => push_unique(&mut out.ignored_keys, &key),
        }
    }

    if !http_cookies.is_empty() {
        if let Some(yt_cookie) = crate::auth::extract_youtube_cookie(&http_cookies) {
            out.youtube_cookie = Some(yt_cookie);
            push_unique(&mut out.applied_keys, "youtube-cookie");
        } else {
            push_unique(&mut out.ignored_keys, "http-cookie");
        }
    }

    out
}

fn split_key_value(line: &str) -> (&str, Option<&str>) {
    if let Some((k, v)) = line.split_once('=') {
        (k.trim(), Some(v.trim()))
    } else if let Some((k, v)) = line.split_once(char::is_whitespace) {
        (k.trim(), Some(v.trim()))
    } else {
        (line.trim(), None)
    }
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn strip_oauth_prefix(s: &str) -> String {
    let trimmed = s.trim();
    for prefix in ["OAuth ", "oauth ", "Bearer ", "bearer "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn parse_bool(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(
            v.to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
    }
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|x| x == item) {
        list.push(item.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_streamlink_twitch_and_quality_options() {
        let cfg = r#"
# Streamlink config
--twitch-api-header=Authorization=OAuth secret_tok_123
twitch-disable-ads
twitch-low-latency=true
default-stream=1080p60,720p60,best
player="C:\Program Files\mpv\mpv.exe"
"#;
        let parsed = parse_streamlink_config(cfg);
        assert_eq!(
            parsed.twitch_oauth.as_ref().map(SecretToken::expose),
            Some("secret_tok_123")
        );
        assert_eq!(parsed.twitch_disable_ads, Some(true));
        assert_eq!(parsed.twitch_low_latency, Some(true));
        assert_eq!(parsed.preferred_quality.as_deref(), Some("1080p60"));
        assert!(parsed.ignored_keys.contains(&"player".to_string()));
    }

    #[test]
    fn parses_legacy_twitch_oauth_and_youtube_cookie_headers() {
        let cfg = r#"
twitch-oauth-token=legacy_oauth_456
http-header=Cookie=SAPISID=sapi999; SID=sid888
"#;
        let parsed = parse_streamlink_config(cfg);
        assert_eq!(
            parsed.twitch_oauth.as_ref().map(SecretToken::expose),
            Some("legacy_oauth_456")
        );
        let yt = parsed.youtube_cookie.as_ref().unwrap().expose();
        assert!(yt.contains("SAPISID=sapi999"));
        assert!(yt.contains("SID=sid888"));
    }
}
