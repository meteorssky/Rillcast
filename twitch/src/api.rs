//! Twitch GQL PlaybackAccessToken & usher v2 stream resolution (P2 / G1).
//!
//! Reference (behavior only, not ported code):
//! - Streamlink `src/streamlink/plugins/twitch.py`
//!   (commit `993f9f1b63bd7a87292e05eda98d461ddc1f62c9`, checked 2026-11-14)
//!   for persisted GQL `PlaybackAccessToken` -> usher v2 HLS playlist resolution.
//!
//! Unverified against live Twitch network until L3 integration.

use crate::http::{HttpTransport, WinHttpTransport};
use crate::{MasterVariant, parse_master_playlist};
use rillcast_core::Source;
use rillcast_core::config::TwitchRemoteConfig;
use rillcast_core::credentials::SecretToken;
use rillcast_core::platform::{
    ChannelId, ChannelState, Platform, PlatformError, PlatformStream, StreamResolver, StreamStatus,
    StreamVariant,
};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Access token and signature returned by Twitch GQL `PlaybackAccessToken`.
#[derive(Clone, PartialEq, Eq)]
pub struct PlaybackAccessToken {
    pub value: String,
    pub signature: String,
}

impl fmt::Debug for PlaybackAccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlaybackAccessToken([REDACTED])")
    }
}

/// Validates a Twitch channel login (`[a-zA-Z0-9_]{1,25}`).
pub fn is_valid_channel_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 25
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn is_valid_vod_id(vod_id: &str) -> bool {
    !vod_id.is_empty() && vod_id.len() <= 20 && vod_id.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TwitchVodInfo {
    pub id: String,
    pub title: String,
    pub length_seconds: u64,
    pub created_at: String,
    pub view_count: u64,
}

/// Public profile shown in place of the player while a channel is offline.
/// Field availability on live Twitch GQL is unverified until L3 integration.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TwitchChannelProfile {
    pub login: String,
    pub display_name: String,
    pub description: String,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub follower_count: Option<u64>,
    pub created_at: Option<String>,
    pub last_broadcast_title: Option<String>,
    pub last_broadcast_at: Option<String>,
    /// `"partner"`, `"affiliate"` or `None`.
    pub role: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelPointsStatus {
    pub channel_id: String,
    pub channel_login: String,
    pub balance: u64,
    pub available_claim_id: Option<String>,
    #[serde(default)]
    pub watch_streak: Option<u32>,
    #[serde(default)]
    pub claim_error: Option<String>,
}

/// Builds the GQL persisted-query JSON body for `PlaybackAccessToken`.
pub fn build_playback_token_gql(channel_login: &str, config: &TwitchRemoteConfig) -> String {
    serde_json::json!({
        "operationName": "PlaybackAccessToken",
        "variables": {
            "isLive": true,
            "login": channel_login.to_ascii_lowercase(),
            "isVod": false,
            "vodID": "",
            "playerType": "site",
        },
        "extensions": {
            "persistedQuery": {
                "version": 1,
                "sha256Hash": config.playback_access_token_hash,
            }
        }
    })
    .to_string()
}

#[derive(Deserialize)]
struct GqlEnvelope {
    data: Option<serde_json::Map<String, serde_json::Value>>,
    errors: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
struct GqlToken {
    value: Option<String>,
    signature: Option<String>,
}

/// Parses a GQL `PlaybackAccessToken` response without leaking token contents on error.
///
/// `Offline` means Twitch answered with an explicit `null` token and no errors.
pub fn parse_playback_token_response(body: &str) -> Result<PlaybackAccessToken, PlatformError> {
    let parsed: GqlEnvelope = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid GQL token JSON".into()))?;
    parse_gql_token(parsed, "streamPlaybackAccessToken", PlatformError::Offline)
}

/// Like [`parse_playback_token_response`], but a `null` token means the VOD id does not
/// resolve to a playable video, which says nothing about the channel being offline.
pub fn parse_vod_token_response(body: &str) -> Result<PlaybackAccessToken, PlatformError> {
    let parsed: GqlEnvelope = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid GQL VOD token JSON".into()))?;
    parse_gql_token(
        parsed,
        "videoPlaybackAccessToken",
        PlatformError::InvalidChannel,
    )
}

/// A usable token wins over `errors`; otherwise `errors` wins over the shape of `data`.
fn parse_gql_token(
    envelope: GqlEnvelope,
    field: &str,
    null_error: PlatformError,
) -> Result<PlaybackAccessToken, PlatformError> {
    let token = match envelope.data.and_then(|mut data| data.remove(field)) {
        Some(serde_json::Value::Null) => Err(null_error),
        Some(value) => serde_json::from_value(value)
            .map_err(|_| PlatformError::Parse("invalid GQL token object".into()))
            .and_then(extract_gql_token),
        None => Err(PlatformError::Parse("missing GQL token data".into())),
    };
    match envelope.errors {
        Some(errors) if token.is_err() && !errors.is_empty() => Err(gql_token_error(&errors)),
        _ => token,
    }
}

/// Surfaces GQL error messages, bounded and stripped of control characters.
fn gql_token_error(errors: &[serde_json::Value]) -> PlatformError {
    let joined = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("; ");
    let msg: String = joined
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let msg = if msg.is_empty() {
        "unknown error"
    } else {
        msg.as_str()
    };
    PlatformError::Network(format!("Twitch GQL error: {msg}"))
}

fn extract_gql_token(token: GqlToken) -> Result<PlaybackAccessToken, PlatformError> {
    let (Some(value), Some(signature)) = (token.value, token.signature) else {
        return Err(PlatformError::Parse(
            "missing token value or signature".into(),
        ));
    };
    if value.is_empty() || signature.is_empty() {
        return Err(PlatformError::Parse(
            "empty token value or signature".into(),
        ));
    }
    Ok(PlaybackAccessToken { value, signature })
}

pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// Builds the usher v2 master playlist `Source` URL.
pub fn build_usher_url(
    channel_login: &str,
    token: &PlaybackAccessToken,
    config: &TwitchRemoteConfig,
    seed: u32,
) -> Source {
    let base = config.usher_base_url.trim_end_matches('/');
    let login = channel_login.to_ascii_lowercase();
    let encoded_token = percent_encode(&token.value);
    let encoded_sig = percent_encode(&token.signature);
    let url = format!(
        "{base}/api/channel/hls/{login}.m3u8?allow_source=true&allow_audio_only=true&p={seed}&player_backend=mediaplayer&sig={encoded_sig}&token={encoded_token}"
    );
    Source { url }
}

/// Builds the usher v2 VOD master playlist `Source` URL.
pub fn build_vod_usher_url(
    vod_id: &str,
    token: &PlaybackAccessToken,
    config: &TwitchRemoteConfig,
    seed: u32,
) -> Source {
    let base = config.usher_base_url.trim_end_matches('/');
    let encoded_token = percent_encode(&token.value);
    let encoded_sig = percent_encode(&token.signature);
    let url = format!(
        "{base}/vod/{vod_id}.m3u8?allow_source=true&allow_audio_only=true&nauth={encoded_token}&nauthsig={encoded_sig}&p={seed}&player_backend=mediaplayer"
    );
    Source { url }
}

fn map_variant(idx: usize, v: MasterVariant) -> StreamVariant {
    let (width, height) = v
        .resolution
        .as_deref()
        .and_then(|r| r.split_once('x'))
        .map(|(w, h)| (w.parse().ok(), h.parse().ok()))
        .unwrap_or((None, None));
    let fps = v
        .frame_rate
        .as_deref()
        .and_then(|f| f.parse::<f64>().ok())
        .map(|f| f.round() as u32);
    let label = v.name.clone().unwrap_or_else(|| {
        height
            .map(|h| format!("{h}p"))
            .unwrap_or_else(|| format!("variant-{idx}"))
    });
    StreamVariant {
        id: format!("twitch-{idx}"),
        label,
        codec: v.codecs,
        width,
        height,
        fps,
        bandwidth: v.bandwidth,
    }
}

const TOKEN_VALIDATE_URL: &str = "https://id.twitch.tv/oauth2/validate";

/// Twitch stream resolver backed by `TwitchRemoteConfig` and `HttpTransport`.
pub struct TwitchResolver<T = WinHttpTransport> {
    config: TwitchRemoteConfig,
    transport: T,
    oauth_token: Option<SecretToken>,
    integrity_token: Option<SecretToken>,
}

impl TwitchResolver<WinHttpTransport> {
    pub fn new(config: TwitchRemoteConfig) -> Self {
        Self::with_transport(config, WinHttpTransport)
    }
}

impl<T: HttpTransport> TwitchResolver<T> {
    pub fn with_transport(config: TwitchRemoteConfig, transport: T) -> Self {
        Self {
            config,
            transport,
            oauth_token: None,
            integrity_token: None,
        }
    }

    pub fn with_tokens(
        mut self,
        oauth_token: Option<SecretToken>,
        integrity_token: Option<SecretToken>,
    ) -> Self {
        self.oauth_token = oauth_token;
        self.integrity_token = integrity_token;
        self
    }

    /// Asks Twitch whether the configured OAuth token is valid and returns its account login.
    /// `AuthRequired` means Twitch rejected the token; other errors say nothing about it.
    pub fn validate_token(&self) -> Result<String, PlatformError> {
        #[derive(Deserialize)]
        struct Resp {
            login: String,
        }
        let Some(ref oauth) = self.oauth_token else {
            return Err(PlatformError::AuthRequired);
        };
        let auth_header = format!("OAuth {}", oauth.expose());
        let resp = self.transport.request(
            "GET",
            TOKEN_VALIDATE_URL,
            &[("Authorization", auth_header.as_str())],
            None,
        )?;
        match resp.status {
            200 => serde_json::from_str::<Resp>(&resp.body)
                .map(|r| r.login)
                .map_err(|_| PlatformError::Parse("invalid Twitch token validation JSON".into())),
            401 => Err(PlatformError::AuthRequired),
            status => Err(PlatformError::Network(format!(
                "token validation status {status}"
            ))),
        }
    }

    pub fn fetch_followed_live(&self) -> Result<Vec<ChannelState>, PlatformError> {
        let Some(ref oauth) = self.oauth_token else {
            return Err(PlatformError::AuthRequired);
        };
        let payload = serde_json::json!({
            "operationName": "SideNav",
            "variables": {
                "input": {},
                "withFreeformTags": false,
                "creatorAnniversariesFeature": false
            },
            "extensions": {
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": "b235e7c084bc768d827343cda0b95310535a0956d449e574885b00e176fe5f27"
                }
            }
        })
        .to_string();
        let auth_header = format!("OAuth {}", oauth.expose());
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
            ("Authorization", auth_header.as_str()),
            ("Origin", "https://www.twitch.tv"),
            ("Referer", "https://www.twitch.tv/"),
            (
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            ),
            ("X-Device-Id", "rillcastdeviceid0000000000000001"),
        ];
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_followed_live_response(&resp.body)
    }

    pub fn fetch_channel_vods(
        &self,
        channel_login: &str,
    ) -> Result<Vec<TwitchVodInfo>, PlatformError> {
        if !is_valid_channel_login(channel_login) {
            return Err(PlatformError::InvalidChannel);
        }
        let login = channel_login.to_ascii_lowercase();
        let payload = serde_json::json!({
            "query": format!(
                "query {{ user(login: \"{login}\") {{ videos(first: 20, type: ARCHIVE, sort: TIME) {{ edges {{ node {{ id title lengthSeconds createdAt viewCount }} }} }} }} }}"
            )
        })
        .to_string();
        let auth_header = self
            .oauth_token
            .as_ref()
            .map(|t| format!("OAuth {}", t.expose()));
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(ref auth) = auth_header {
            headers.push(("Authorization", auth.as_str()));
        }
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_channel_vods_response(&resp.body)
    }

    /// Reads the official Twitch notification setting (the bell on a followed channel) for
    /// each login. The map holds only channels the logged-in user follows: `true` when
    /// notifications are on. Needs a user token. Queried in batches of 25 per request.
    /// Field availability on live Twitch GQL is unverified until L3 integration.
    pub fn fetch_notification_settings(
        &self,
        logins: &[String],
    ) -> Result<std::collections::HashMap<String, bool>, PlatformError> {
        let Some(oauth) = self.oauth_token.as_ref() else {
            return Err(PlatformError::AuthRequired);
        };
        let valid: Vec<String> = logins
            .iter()
            .filter(|l| is_valid_channel_login(l))
            .map(|l| l.to_ascii_lowercase())
            .collect();
        let auth_header = format!("OAuth {}", oauth.expose());
        let mut out = std::collections::HashMap::new();
        for chunk in valid.chunks(25) {
            let ops: Vec<serde_json::Value> = chunk
                .iter()
                .map(|login| {
                    serde_json::json!({
                        "query": format!(
                            "query {{ user(login: \"{login}\") {{ login self {{ follower {{ disableNotifications }} }} }} }}"
                        )
                    })
                })
                .collect();
            let payload = serde_json::Value::Array(ops).to_string();
            let mut headers = vec![
                ("Client-ID", self.config.gql_client_id.as_str()),
                ("Content-Type", "application/json"),
                ("Authorization", auth_header.as_str()),
            ];
            if let Some(ref integrity) = self.integrity_token {
                headers.push(("Client-Integrity", integrity.expose()));
            }
            let resp = self.transport.request(
                "POST",
                &self.config.gql_endpoint,
                &headers,
                Some(&payload),
            )?;
            if resp.status == 401 || resp.status == 403 {
                return Err(PlatformError::AuthRequired);
            }
            if resp.status < 200 || resp.status >= 300 {
                return Err(PlatformError::Network(format!(
                    "GQL status {}",
                    resp.status
                )));
            }
            out.extend(parse_notification_settings_response(&resp.body)?);
        }
        Ok(out)
    }

    /// Fetches public profile information for a channel (used while it is offline).
    pub fn fetch_channel_profile(
        &self,
        channel_login: &str,
    ) -> Result<TwitchChannelProfile, PlatformError> {
        if !is_valid_channel_login(channel_login) {
            return Err(PlatformError::InvalidChannel);
        }
        let login = channel_login.to_ascii_lowercase();
        let payload = serde_json::json!({
            "query": format!(
                "query {{ user(login: \"{login}\") {{ login displayName description profileImageURL(width: 300) bannerImageURL createdAt followers {{ totalCount }} lastBroadcast {{ startedAt title }} roles {{ isPartner isAffiliate }} }} }}"
            )
        })
        .to_string();
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
        ];
        let auth_header = self
            .oauth_token
            .as_ref()
            .map(|t| format!("OAuth {}", t.expose()));
        if let Some(ref auth) = auth_header {
            headers.push(("Authorization", auth.as_str()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_channel_profile_response(&resp.body, &login)
    }

    pub fn fetch_vod_access_token(
        &self,
        vod_id: &str,
    ) -> Result<PlaybackAccessToken, PlatformError> {
        if !is_valid_vod_id(vod_id) {
            return Err(PlatformError::InvalidChannel);
        }
        let payload = serde_json::json!({
            "query": format!(
                "query {{ videoPlaybackAccessToken(id: \"{vod_id}\", params: {{ platform: \"web\", playerBackend: \"mediaplayer\", playerType: \"site\" }}) {{ value signature }} }}"
            )
        })
        .to_string();
        let auth_header = self
            .oauth_token
            .as_ref()
            .map(|t| format!("OAuth {}", t.expose()));
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
        ];
        if let Some(ref auth) = auth_header {
            headers.push(("Authorization", auth.as_str()));
        }
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_vod_token_response(&resp.body)
    }

    pub fn resolve_vod(&self, vod_id: &str) -> Result<PlatformStream, PlatformError> {
        let token = self.fetch_vod_access_token(vod_id)?;
        let master_source = build_vod_usher_url(vod_id, &token, &self.config, 1_000_000);
        let resp = self
            .transport
            .request("GET", &master_source.url, &[], None)?;
        if resp.status == 404 {
            return Err(PlatformError::Offline);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "usher VOD status {}",
                resp.status
            )));
        }
        let master =
            parse_master_playlist(&resp.body).map_err(|e| PlatformError::Parse(e.to_string()))?;
        let variants: Vec<StreamVariant> = master
            .variants
            .into_iter()
            .enumerate()
            .map(|(idx, v)| map_variant(idx, v))
            .collect();
        if variants.is_empty() {
            return Err(PlatformError::Offline);
        }
        Ok(PlatformStream {
            channel: ChannelId::new(Platform::Twitch, format!("vod:{vod_id}")),
            master_source,
            variants,
            is_live: false,
        })
    }

    pub fn resolve_vod_media_url(
        &self,
        vod_id: &str,
        preferred_quality: Option<&str>,
    ) -> Result<String, PlatformError> {
        let token = self.fetch_vod_access_token(vod_id)?;
        let master_source = build_vod_usher_url(vod_id, &token, &self.config, 1_000_000);
        let resp = self
            .transport
            .request("GET", &master_source.url, &[], None)?;
        if resp.status == 404 {
            return Err(PlatformError::Offline);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "usher VOD status {}",
                resp.status
            )));
        }
        let master =
            parse_master_playlist(&resp.body).map_err(|e| PlatformError::Parse(e.to_string()))?;
        let chosen = preferred_quality
            .and_then(|q| {
                master
                    .variants
                    .iter()
                    .find(|v| v.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(q)))
            })
            .or_else(|| {
                master
                    .variants
                    .iter()
                    .max_by_key(|v| v.bandwidth.unwrap_or(0))
            })
            .ok_or(PlatformError::Offline)?;
        Ok(chosen.uri.clone())
    }

    pub fn fetch_channel_points(
        &self,
        channel_login: &str,
    ) -> Result<ChannelPointsStatus, PlatformError> {
        if !is_valid_channel_login(channel_login) {
            return Err(PlatformError::InvalidChannel);
        }
        let Some(ref oauth) = self.oauth_token else {
            return Err(PlatformError::AuthRequired);
        };
        let login = channel_login.to_ascii_lowercase();
        let payload = serde_json::json!({
            "query": format!(
                "query {{ channel(name: \"{login}\") {{ id self {{ communityPoints {{ balance availableClaim {{ id }} }} watchStreakMilestone {{ watchStreakMilestone {{ value }} state }} }} }} }}"
            )
        })
        .to_string();
        let auth_header = format!("OAuth {}", oauth.expose());
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
            ("Authorization", auth_header.as_str()),
        ];
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_channel_points_response(&login, &resp.body)
    }

    pub fn claim_channel_points(
        &self,
        channel_id: &str,
        claim_id: &str,
    ) -> Result<u64, PlatformError> {
        if !is_valid_vod_id(channel_id)
            || claim_id.trim().is_empty()
            || !claim_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(PlatformError::InvalidChannel);
        }
        let Some(ref oauth) = self.oauth_token else {
            return Err(PlatformError::AuthRequired);
        };
        let payload = serde_json::json!({
            "query": format!(
                "mutation {{ claimCommunityPoints(input: {{ channelID: \"{channel_id}\", claimID: \"{claim_id}\" }}) {{ currentPoints }} }}"
            )
        })
        .to_string();
        let auth_header = format!("OAuth {}", oauth.expose());
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
            ("Authorization", auth_header.as_str()),
        ];
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_claim_points_response(&resp.body)
    }

    pub fn fetch_access_token(
        &self,
        channel_login: &str,
    ) -> Result<PlaybackAccessToken, PlatformError> {
        if !is_valid_channel_login(channel_login) {
            return Err(PlatformError::InvalidChannel);
        }
        let payload = build_playback_token_gql(channel_login, &self.config);
        let mut headers = vec![
            ("Client-ID", self.config.gql_client_id.as_str()),
            ("Content-Type", "application/json"),
        ];
        let auth_header = self
            .oauth_token
            .as_ref()
            .map(|t| format!("OAuth {}", t.expose()));
        if let Some(ref auth) = auth_header {
            headers.push(("Authorization", auth.as_str()));
        }
        if let Some(ref integrity) = self.integrity_token {
            headers.push(("Client-Integrity", integrity.expose()));
        }
        let resp =
            self.transport
                .request("POST", &self.config.gql_endpoint, &headers, Some(&payload))?;
        if resp.status == 401 || resp.status == 403 {
            return Err(PlatformError::AuthRequired);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "GQL status {}",
                resp.status
            )));
        }
        parse_playback_token_response(&resp.body)
    }
}

impl<T: HttpTransport> StreamResolver for TwitchResolver<T> {
    fn platform(&self) -> Platform {
        Platform::Twitch
    }

    fn channel_state(&self, channel_id: &str) -> Result<ChannelState, PlatformError> {
        if !is_valid_channel_login(channel_id) {
            return Err(PlatformError::InvalidChannel);
        }
        let status = match self.resolve_stream(channel_id) {
            Ok(_) => StreamStatus::Live,
            Err(PlatformError::Offline) => StreamStatus::Offline,
            Err(err) => return Err(err),
        };
        Ok(ChannelState {
            channel: ChannelId::new(Platform::Twitch, channel_id.to_ascii_lowercase()),
            display_name: channel_id.to_string(),
            title: String::new(),
            status,
            viewer_count: None,
            avatar_url: None,
            raid_target: None,
        })
    }

    fn resolve_stream(&self, channel_id: &str) -> Result<PlatformStream, PlatformError> {
        let token = self.fetch_access_token(channel_id)?;
        let master_source = build_usher_url(channel_id, &token, &self.config, 1_234_567);
        let resp = self
            .transport
            .request("GET", &master_source.url, &[], None)?;
        if resp.status == 404 {
            return Err(PlatformError::Offline);
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "usher status {}",
                resp.status
            )));
        }
        let master =
            parse_master_playlist(&resp.body).map_err(|e| PlatformError::Parse(e.to_string()))?;
        let variants = master
            .variants
            .into_iter()
            .enumerate()
            .map(|(idx, v)| map_variant(idx, v))
            .collect();
        Ok(PlatformStream {
            channel: ChannelId::new(Platform::Twitch, channel_id.to_ascii_lowercase()),
            master_source,
            variants,
            is_live: true,
        })
    }
}

/// Parses Twitch GQL `sideNav` (or `personalSections` / legacy `currentUser.followedLiveUsers`) into live `ChannelState` entries.
pub fn parse_followed_live_response(body: &str) -> Result<Vec<ChannelState>, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
        errors: Option<Vec<GqlError>>,
    }
    #[derive(Deserialize)]
    struct GqlError {
        message: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        side_nav: Option<SideNav>,
        personal_sections: Option<Vec<PersonalSection>>,
        current_user: Option<CurrentUser>,
    }
    #[derive(Deserialize)]
    struct SideNav {
        sections: Option<SideNavSections>,
    }
    #[derive(Deserialize)]
    struct SideNavSections {
        edges: Option<Vec<SideNavSectionEdge>>,
    }
    #[derive(Deserialize)]
    struct SideNavSectionEdge {
        node: Option<SideNavSectionNode>,
    }
    #[derive(Deserialize)]
    struct SideNavSectionNode {
        id: Option<String>,
        content: Option<SideNavContent>,
    }
    #[derive(Deserialize)]
    struct SideNavContent {
        edges: Option<Vec<SideNavContentEdge>>,
    }
    #[derive(Deserialize)]
    struct SideNavContentEdge {
        node: Option<SideNavItemNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SideNavItemNode {
        broadcaster: Option<SideNavBroadcaster>,
        login: Option<String>,
        display_name: Option<String>,
        #[serde(rename = "profileImageURL")]
        profile_image_url: Option<String>,
        broadcast_settings: Option<BroadcastSettings>,
        viewers_count: Option<u64>,
        #[serde(rename = "type")]
        stream_type: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SideNavBroadcaster {
        login: String,
        display_name: Option<String>,
        #[serde(rename = "profileImageURL")]
        profile_image_url: Option<String>,
        broadcast_settings: Option<BroadcastSettings>,
    }
    #[derive(Deserialize)]
    struct BroadcastSettings {
        title: Option<String>,
    }
    #[derive(Deserialize)]
    struct PersonalSection {
        #[serde(rename = "type")]
        section_type: Option<String>,
        items: Option<Vec<PersonalSectionItem>>,
    }
    #[derive(Deserialize)]
    struct PersonalSectionItem {
        user: Option<UserNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CurrentUser {
        followed_live_users: Option<FollowedUsers>,
    }
    #[derive(Deserialize)]
    struct FollowedUsers {
        nodes: Option<Vec<UserNode>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct UserNode {
        login: String,
        display_name: Option<String>,
        #[serde(rename = "profileImageURL")]
        profile_image_url: Option<String>,
        stream: Option<StreamNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct StreamNode {
        title: Option<String>,
        viewers_count: Option<u64>,
    }

    fn push_live_user(out: &mut Vec<ChannelState>, node: UserNode) {
        if !is_valid_channel_login(&node.login) {
            return;
        }
        let Some(stream) = node.stream else {
            return;
        };
        out.push(ChannelState {
            channel: ChannelId::new(Platform::Twitch, node.login.to_ascii_lowercase()),
            display_name: node.display_name.unwrap_or_else(|| node.login.clone()),
            title: stream.title.unwrap_or_default(),
            status: StreamStatus::Live,
            viewer_count: stream.viewers_count,
            avatar_url: node.profile_image_url,
            raid_target: None,
        });
    }

    let parsed: Resp = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch followed live JSON".into()))?;

    let mut out = Vec::new();
    let mut has_sections = false;
    if let Some(data) = parsed.data {
        if let Some(edges) = data.side_nav.and_then(|s| s.sections).and_then(|s| s.edges) {
            has_sections = true;
            for edge in edges {
                let Some(section) = edge.node else { continue };
                let is_followed = section
                    .id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("provider-side-nav-followed-channels"));
                if !is_followed {
                    continue;
                }
                let items = section.content.and_then(|c| c.edges).unwrap_or_default();
                for item in items {
                    let Some(node) = item.node else { continue };
                    if let Some(broadcaster) = node.broadcaster {
                        if node.stream_type.as_deref().unwrap_or("live") != "live" {
                            continue;
                        }
                        if !is_valid_channel_login(&broadcaster.login) {
                            continue;
                        }
                        let title = broadcaster
                            .broadcast_settings
                            .and_then(|b| b.title)
                            .unwrap_or_default();
                        out.push(ChannelState {
                            channel: ChannelId::new(
                                Platform::Twitch,
                                broadcaster.login.to_ascii_lowercase(),
                            ),
                            display_name: broadcaster.display_name.unwrap_or(broadcaster.login),
                            title,
                            status: StreamStatus::Live,
                            viewer_count: node.viewers_count,
                            avatar_url: broadcaster.profile_image_url,
                            raid_target: None,
                        });
                    } else if let Some(login) = node.login {
                        if !is_valid_channel_login(&login) {
                            continue;
                        }
                        let title = node
                            .broadcast_settings
                            .and_then(|b| b.title)
                            .unwrap_or_default();
                        out.push(ChannelState {
                            channel: ChannelId::new(Platform::Twitch, login.to_ascii_lowercase()),
                            display_name: node.display_name.unwrap_or(login),
                            title,
                            status: StreamStatus::Offline,
                            viewer_count: None,
                            avatar_url: node.profile_image_url,
                            raid_target: None,
                        });
                    }
                }
            }
        }
        if let Some(sections) = data.personal_sections {
            has_sections = true;
            for section in sections {
                if section.section_type.as_deref() != Some("FOLLOWED_SECTION") {
                    continue;
                }
                for item in section.items.unwrap_or_default() {
                    if let Some(user) = item.user {
                        push_live_user(&mut out, user);
                    }
                }
            }
        }
        if let Some(nodes) = data
            .current_user
            .and_then(|u| u.followed_live_users)
            .and_then(|f| f.nodes)
        {
            has_sections = true;
            for node in nodes {
                push_live_user(&mut out, node);
            }
        }
    }

    if !has_sections
        && let Some(errors) = parsed.errors
        && !errors.is_empty()
    {
        let msg = errors
            .into_iter()
            .filter_map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(PlatformError::Network(format!("Twitch GQL error: {msg}")));
    }

    Ok(out)
}

/// Parses a batched `user { self { follower { disableNotifications } } }` response into
/// `login -> notifications on`. Channels the user does not follow, and entries without a
/// readable setting, are left out so callers can fall back to local settings.
pub fn parse_notification_settings_response(
    body: &str,
) -> Result<std::collections::HashMap<String, bool>, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        user: Option<UserNode>,
    }
    #[derive(Deserialize)]
    struct UserNode {
        login: Option<String>,
        #[serde(rename = "self")]
        self_node: Option<SelfNode>,
    }
    #[derive(Deserialize)]
    struct SelfNode {
        follower: Option<Follower>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Follower {
        disable_notifications: Option<bool>,
    }

    let parsed: Vec<Resp> = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch notification settings JSON".into()))?;
    let mut out = std::collections::HashMap::new();
    for item in parsed {
        let Some(user) = item.data.and_then(|d| d.user) else {
            continue;
        };
        let (Some(login), Some(disabled)) = (
            user.login,
            user.self_node
                .and_then(|n| n.follower)
                .and_then(|f| f.disable_notifications),
        ) else {
            continue;
        };
        out.insert(login.to_ascii_lowercase(), !disabled);
    }
    Ok(out)
}

/// Parses Twitch GQL `user` profile fields; missing optional fields stay `None`.
pub fn parse_channel_profile_response(
    body: &str,
    fallback_login: &str,
) -> Result<TwitchChannelProfile, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        user: Option<UserNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct UserNode {
        login: Option<String>,
        display_name: Option<String>,
        description: Option<String>,
        #[serde(rename = "profileImageURL")]
        profile_image_url: Option<String>,
        #[serde(rename = "bannerImageURL")]
        banner_image_url: Option<String>,
        created_at: Option<String>,
        followers: Option<Followers>,
        last_broadcast: Option<LastBroadcast>,
        roles: Option<Roles>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Followers {
        total_count: Option<u64>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LastBroadcast {
        started_at: Option<String>,
        title: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Roles {
        is_partner: Option<bool>,
        is_affiliate: Option<bool>,
    }

    let parsed: Resp = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch profile JSON".into()))?;
    let user = parsed
        .data
        .and_then(|d| d.user)
        .ok_or(PlatformError::InvalidChannel)?;
    let only_https = |url: Option<String>| url.filter(|u| u.starts_with("https://"));
    let non_empty = |text: Option<String>| text.filter(|t| !t.trim().is_empty());
    let login = user
        .login
        .unwrap_or_else(|| fallback_login.to_ascii_lowercase());
    let role = user.roles.and_then(|r| {
        if r.is_partner == Some(true) {
            Some("partner".to_string())
        } else if r.is_affiliate == Some(true) {
            Some("affiliate".to_string())
        } else {
            None
        }
    });
    let (last_broadcast_title, last_broadcast_at) = match user.last_broadcast {
        Some(b) => (non_empty(b.title), non_empty(b.started_at)),
        None => (None, None),
    };
    Ok(TwitchChannelProfile {
        display_name: non_empty(user.display_name).unwrap_or_else(|| login.clone()),
        login,
        description: user.description.unwrap_or_default().trim().to_string(),
        avatar_url: only_https(user.profile_image_url),
        banner_url: only_https(user.banner_image_url),
        follower_count: user.followers.and_then(|f| f.total_count),
        created_at: non_empty(user.created_at),
        last_broadcast_title,
        last_broadcast_at,
        role,
    })
}

/// Parses Twitch GQL `user.videos` into a list of `TwitchVodInfo`.
pub fn parse_channel_vods_response(body: &str) -> Result<Vec<TwitchVodInfo>, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        user: Option<UserNode>,
    }
    #[derive(Deserialize)]
    struct UserNode {
        videos: Option<VideosConn>,
    }
    #[derive(Deserialize)]
    struct VideosConn {
        edges: Option<Vec<VideoEdge>>,
    }
    #[derive(Deserialize)]
    struct VideoEdge {
        node: Option<VideoNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct VideoNode {
        id: String,
        title: Option<String>,
        length_seconds: Option<u64>,
        created_at: Option<String>,
        view_count: Option<u64>,
    }

    let parsed: Resp = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch videos JSON".into()))?;
    let edges = parsed
        .data
        .and_then(|d| d.user)
        .and_then(|u| u.videos)
        .and_then(|v| v.edges)
        .unwrap_or_default();

    let mut out = Vec::new();
    for edge in edges {
        let Some(node) = edge.node else {
            continue;
        };
        if !is_valid_vod_id(&node.id) {
            continue;
        }
        out.push(TwitchVodInfo {
            id: node.id,
            title: node.title.unwrap_or_else(|| "Untitled VOD".into()),
            length_seconds: node.length_seconds.unwrap_or(0),
            created_at: node.created_at.unwrap_or_default(),
            view_count: node.view_count.unwrap_or(0),
        });
    }
    Ok(out)
}

/// Parses Twitch GQL `community.channel.self.communityPoints` status.
pub fn parse_channel_points_response(
    channel_login: &str,
    body: &str,
) -> Result<ChannelPointsStatus, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
    }
    #[derive(Deserialize)]
    struct Data {
        channel: Option<ChannelNode>,
        community: Option<Community>,
    }
    #[derive(Deserialize)]
    struct Community {
        id: Option<String>,
        channel: Option<ChannelNode>,
    }
    #[derive(Deserialize)]
    struct ChannelNode {
        id: Option<String>,
        #[serde(rename = "self")]
        self_node: Option<SelfNode>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SelfNode {
        community_points: Option<CommunityPoints>,
        watch_streak_milestone: Option<WatchStreakEdge>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WatchStreakEdge {
        watch_streak_milestone: Option<WatchStreakValue>,
        state: Option<String>,
    }
    #[derive(Deserialize)]
    struct WatchStreakValue {
        value: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CommunityPoints {
        balance: Option<u64>,
        available_claim: Option<ClaimNode>,
    }
    #[derive(Deserialize)]
    struct ClaimNode {
        id: Option<String>,
    }

    let parsed: Resp = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch channel points JSON".into()))?;
    let data = parsed.data.ok_or(PlatformError::Offline)?;
    let (channel_id, self_node) = if let Some(ch) = data.channel {
        (ch.id.unwrap_or_default(), ch.self_node)
    } else if let Some(community) = data.community {
        (
            community.id.unwrap_or_default(),
            community.channel.and_then(|c| c.self_node),
        )
    } else {
        return Err(PlatformError::Offline);
    };
    let self_node = self_node.ok_or(PlatformError::AuthRequired)?;
    let watch_streak = self_node
        .watch_streak_milestone
        .filter(|edge| edge.state.as_deref() != Some("INACTIVE"))
        .and_then(|edge| edge.watch_streak_milestone)
        .and_then(|m| m.value)
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&v| v > 0);
    let points = self_node
        .community_points
        .ok_or(PlatformError::AuthRequired)?;

    Ok(ChannelPointsStatus {
        channel_id,
        channel_login: channel_login.to_ascii_lowercase(),
        balance: points.balance.unwrap_or(0),
        available_claim_id: points.available_claim.and_then(|c| c.id),
        watch_streak,
        claim_error: None,
    })
}

/// Parses Twitch GQL `claimCommunityPoints` mutation response into updated balance.
pub fn parse_claim_points_response(body: &str) -> Result<u64, PlatformError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Option<Data>,
        errors: Option<Vec<GqlError>>,
    }
    #[derive(Deserialize)]
    struct GqlError {
        message: Option<String>,
        extensions: Option<GqlErrorExt>,
    }
    #[derive(Deserialize)]
    struct GqlErrorExt {
        code: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        claim_community_points: Option<ClaimResult>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ClaimResult {
        current_points: Option<u64>,
    }

    let parsed: Resp = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid Twitch claim points JSON".into()))?;
    if let Some(current_points) = parsed
        .data
        .and_then(|d| d.claim_community_points)
        .and_then(|c| c.current_points)
    {
        return Ok(current_points);
    }
    if let Some(errors) = parsed.errors
        && !errors.is_empty()
    {
        let is_integrity = errors.iter().any(|e| {
            e.extensions.as_ref().and_then(|ext| ext.code.as_deref())
                == Some("IntegrityCheckFailed")
                || e.message
                    .as_deref()
                    .is_some_and(|m| m.contains("failed integrity check"))
        });
        if is_integrity {
            return Err(PlatformError::Network(
                "Twitch 需要瀏覽器完整性驗證 (Client-Integrity)，無法直接透過 API 領取寶箱；請至 Twitch 網頁版領取或匯入含 Client-Integrity 的 Streamlink 設定".into(),
            ));
        }
        let msg = errors
            .into_iter()
            .find_map(|e| e.message)
            .unwrap_or_else(|| "claimCommunityPoints failed".into());
        return Err(PlatformError::Network(msg));
    }
    Err(PlatformError::Parse(
        "missing currentPoints in claim response".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockHttp(Mutex<VecDeque<HttpResponse>>);

    impl HttpTransport for MockHttp {
        fn request(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: Option<&str>,
        ) -> Result<HttpResponse, PlatformError> {
            self.0
                .lock()
                .expect("lock")
                .pop_front()
                .ok_or_else(|| PlatformError::Network("no mock response".into()))
        }
    }

    #[test]
    fn token_validation_separates_rejection_from_other_failures() {
        let check = |status, body: &str| {
            let response = HttpResponse {
                status,
                body: body.into(),
            };
            TwitchResolver::with_transport(
                TwitchRemoteConfig::default(),
                MockHttp(Mutex::new(VecDeque::from([response]))),
            )
            .with_tokens(Some(SecretToken::new("tok")), None)
            .validate_token()
        };
        assert_eq!(
            check(200, r#"{"client_id":"c","login":"someone","user_id":"1"}"#).unwrap(),
            "someone"
        );
        let rejected = check(401, r#"{"status":401,"message":"invalid access token"}"#);
        assert!(matches!(rejected, Err(PlatformError::AuthRequired)));
        assert!(matches!(check(503, ""), Err(PlatformError::Network(_))));
        assert!(matches!(check(200, "<html>"), Err(PlatformError::Parse(_))));
    }

    #[test]
    fn resolves_live_twitch_stream_and_redacts_secrets() {
        let gql = r#"{"data":{"streamPlaybackAccessToken":{"value":"tok&1","signature":"sig=2"}}}"#;
        let master = "#EXTM3U\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,CODECS=\"avc1.64002A\",VIDEO=\"chunked\",FRAME-RATE=60.0\nhttps://example.invalid/live.m3u8\n";
        let transport = MockHttp(Mutex::new(VecDeque::from([
            HttpResponse {
                status: 200,
                body: gql.into(),
            },
            HttpResponse {
                status: 200,
                body: master.into(),
            },
        ])));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport);
        let stream = resolver
            .resolve_stream("Demo_User")
            .expect("should resolve");
        assert!(stream.is_live);
        assert_eq!(stream.variants.len(), 1);
        assert_eq!(stream.variants[0].label, "1080p60");
        assert!(!format!("{stream:?}").contains("tok&1"));
        assert!(!format!("{stream:?}").contains("sig=2"));
    }

    #[test]
    fn rejects_invalid_login_and_maps_offline_and_auth() {
        let offline = MockHttp(Mutex::new(VecDeque::from([
            HttpResponse {
                status: 200,
                body: r#"{"data":{"streamPlaybackAccessToken":{"value":"v","signature":"s"}}}"#
                    .into(),
            },
            HttpResponse {
                status: 404,
                body: String::new(),
            },
        ])));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), offline);
        assert_eq!(
            resolver.resolve_stream("../bad"),
            Err(PlatformError::InvalidChannel)
        );
        assert_eq!(
            resolver.resolve_stream("offline"),
            Err(PlatformError::Offline)
        );

        let unauth = MockHttp(Mutex::new(VecDeque::from([HttpResponse {
            status: 403,
            body: String::new(),
        }])));
        let resolver2 = TwitchResolver::with_transport(TwitchRemoteConfig::default(), unauth);
        assert_eq!(
            resolver2.resolve_stream("locked"),
            Err(PlatformError::AuthRequired)
        );
    }

    fn resolver_answering(gql: &str) -> TwitchResolver<MockHttp> {
        let transport = MockHttp(Mutex::new(VecDeque::from([HttpResponse {
            status: 200,
            body: gql.into(),
        }])));
        TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport)
    }

    #[test]
    fn channel_state_reports_gql_failures_as_errors_not_offline() {
        let persisted = r#"{"errors":[{"message":"PersistedQueryNotFound"}]}"#;
        let expected =
            PlatformError::Network("Twitch GQL error: PersistedQueryNotFound".to_string());
        assert_eq!(
            resolver_answering(persisted).channel_state("demo"),
            Err(expected.clone())
        );

        let null_token_with_error = r#"{"errors":[{"message":"PersistedQueryNotFound"}],"data":{"streamPlaybackAccessToken":null}}"#;
        assert_eq!(
            resolver_answering(null_token_with_error).channel_state("demo"),
            Err(expected)
        );

        for body in [
            "{}",
            r#"{"data":null}"#,
            r#"{"data":{}}"#,
            r#"{"errors":[],"data":null}"#,
        ] {
            assert!(
                matches!(
                    resolver_answering(body).channel_state("demo"),
                    Err(PlatformError::Parse(_))
                ),
                "{body}"
            );
        }

        let offline = r#"{"data":{"streamPlaybackAccessToken":null}}"#;
        let state = resolver_answering(offline)
            .channel_state("demo")
            .expect("explicit null token is offline");
        assert_eq!(state.status, StreamStatus::Offline);
    }

    #[test]
    fn gql_token_wins_over_errors_and_error_text_is_sanitized() {
        let body = r#"{"errors":[{"message":"partial failure"}],"data":{"streamPlaybackAccessToken":{"value":"v","signature":"s"}}}"#;
        let token = parse_playback_token_response(body).expect("token present");
        assert_eq!(token.value, "v");

        let long = "x".repeat(500);
        let body = format!(r#"{{"errors":[{{"message":"a\r\n\u001b{long}"}}]}}"#);
        let Err(PlatformError::Network(msg)) = parse_playback_token_response(&body) else {
            panic!("expected network error");
        };
        assert!(!msg.chars().any(char::is_control));
        assert_eq!(msg.len(), "Twitch GQL error: ".len() + 200);

        let partial = r#"{"errors":[{}],"data":{"streamPlaybackAccessToken":{"value":"secret"}}}"#;
        assert_eq!(
            parse_playback_token_response(partial),
            Err(PlatformError::Network(
                "Twitch GQL error: unknown error".to_string()
            ))
        );
    }

    #[test]
    fn vod_token_failures_are_never_offline() {
        assert_eq!(
            parse_vod_token_response(r#"{"data":{"videoPlaybackAccessToken":null}}"#),
            Err(PlatformError::InvalidChannel)
        );
        assert_eq!(
            parse_vod_token_response(r#"{"errors":[{"message":"service error"}],"data":null}"#),
            Err(PlatformError::Network(
                "Twitch GQL error: service error".to_string()
            ))
        );
        assert!(matches!(
            parse_vod_token_response(r#"{"data":null}"#),
            Err(PlatformError::Parse(_))
        ));
    }

    #[test]
    fn parses_followed_live_users_response() {
        let body = r#"{"data":{"currentUser":{"followedLiveUsers":{"nodes":[{"login":"Shroud","displayName":"shroud","stream":{"title":"Ranked","viewersCount":12000}},{"login":"offline_user","displayName":"offline","stream":null}]}}}}"#;
        let live = parse_followed_live_response(body).expect("parses live users");
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].channel.id, "shroud");
        assert_eq!(live[0].display_name, "shroud");
        assert_eq!(live[0].title, "Ranked");
        assert_eq!(live[0].viewer_count, Some(12000));
        assert_eq!(live[0].status, StreamStatus::Live);
    }

    #[test]
    fn parses_side_nav_followed_section_and_ignores_recommended() {
        let body = r#"{"data":{"sideNav":{"sections":{"edges":[{"node":{"id":"provider-side-nav-followed-channels-1","content":{"edges":[{"node":{"type":"live","viewersCount":289,"broadcaster":{"login":"57ye777","displayName":"57ye777","profileImageURL":"https://example.invalid/live.png","broadcastSettings":{"title":"Streaming now"}}}},{"node":{"__typename":"User","login":"maimaivtuber","displayName":"星崎麥麥","profileImageURL":"https://example.invalid/offline.png","broadcastSettings":{"title":"Last stream"}}}]}}},{"node":{"id":"provider-side-nav-recommended-streams-1","content":{"edges":[{"node":{"type":"live","viewersCount":525,"broadcaster":{"login":"other","displayName":"Other","broadcastSettings":{"title":"Skip"}}}}]}}}]}}}}"#;
        let channels = parse_followed_live_response(body).expect("parses sideNav");
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].channel.id, "57ye777");
        assert_eq!(channels[0].display_name, "57ye777");
        assert_eq!(channels[0].title, "Streaming now");
        assert_eq!(channels[0].viewer_count, Some(289));
        assert_eq!(
            channels[0].avatar_url.as_deref(),
            Some("https://example.invalid/live.png")
        );
        assert_eq!(channels[0].status, StreamStatus::Live);
        assert_eq!(channels[1].channel.id, "maimaivtuber");
        assert_eq!(channels[1].display_name, "星崎麥麥");
        assert_eq!(channels[1].title, "Last stream");
        assert_eq!(channels[1].viewer_count, None);
        assert_eq!(
            channels[1].avatar_url.as_deref(),
            Some("https://example.invalid/offline.png")
        );
        assert_eq!(channels[1].status, StreamStatus::Offline);
    }

    #[test]
    fn parses_personal_sections_followed_and_ignores_popular() {
        let body = r#"{"data":{"personalSections":[{"type":"POPULAR_SECTION","items":[{"user":{"login":"xqc","displayName":"xQc","stream":{"title":"Popular","viewersCount":20000}}}]},{"type":"FOLLOWED_SECTION","items":[{"user":{"login":"Faker","displayName":"Faker","stream":{"title":"SoloQ","viewersCount":15000}}},{"user":{"login":"offline_ch","displayName":"Offline","stream":null}}]}]}}"#;
        let live = parse_followed_live_response(body).expect("parses personalSections");
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].channel.id, "faker");
        assert_eq!(live[0].display_name, "Faker");
        assert_eq!(live[0].title, "SoloQ");
        assert_eq!(live[0].viewer_count, Some(15000));
    }

    #[test]
    fn surfaces_gql_errors_when_no_followed_data() {
        let body = r#"{"errors":[{"message":"service error"}],"data":{"currentUser":{"followedLiveUsers":null}}}"#;
        let err = parse_followed_live_response(body).expect_err("returns GQL error");
        assert!(matches!(err, PlatformError::Network(msg) if msg.contains("service error")));
    }

    #[test]
    fn parses_channel_vods_and_resolves_vod() {
        let vods_json = r#"{"data":{"user":{"videos":{"edges":[{"node":{"id":"22334455","title":"Grand Finals VOD","lengthSeconds":3661,"createdAt":"2026-11-10T10:00:00Z","viewCount":900}},{"node":{"id":"bad-id","title":"Skip"}}]}}}}"#;
        let vods = parse_channel_vods_response(vods_json).expect("parses vods");
        assert_eq!(vods.len(), 1);
        assert_eq!(vods[0].id, "22334455");
        assert_eq!(vods[0].length_seconds, 3661);

        let gql = r#"{"data":{"videoPlaybackAccessToken":{"value":"vtok","signature":"vsig"}}}"#;
        let master = "#EXTM3U\n#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"chunked\",NAME=\"1080p60\"\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080,VIDEO=\"chunked\"\nhttps://example.invalid/vod.m3u8\n";
        let transport = MockHttp(Mutex::new(VecDeque::from([
            HttpResponse {
                status: 200,
                body: gql.into(),
            },
            HttpResponse {
                status: 200,
                body: master.into(),
            },
        ])));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport);
        let stream = resolver.resolve_vod("22334455").expect("resolves vod");
        assert!(!stream.is_live);
        assert_eq!(stream.variants.len(), 1);
    }

    #[test]
    fn parses_channel_points_from_channel_query() {
        let body = r#"{"data":{"channel":{"id":"71092938","self":{"communityPoints":{"balance":1234,"availableClaim":{"id":"claim-1"}},"watchStreakMilestone":{"watchStreakMilestone":{"value":"3"},"state":"ACTIVE"}}}}}"#;
        let status = parse_channel_points_response("xqc", body).expect("parses channel points");
        assert_eq!(status.channel_id, "71092938");
        assert_eq!(status.balance, 1234);
        assert_eq!(status.available_claim_id.as_deref(), Some("claim-1"));
        assert_eq!(status.watch_streak, Some(3));
        assert_eq!(status.claim_error, None);
    }

    #[test]
    fn surfaces_integrity_check_failed_on_claim_points() {
        let err_json = r#"{"errors":[{"message":"failed integrity check","extensions":{"code":"IntegrityCheckFailed"}}],"data":{"claimCommunityPoints":null}}"#;
        let err = parse_claim_points_response(err_json).expect_err("surfaces integrity failure");
        assert!(matches!(err, PlatformError::Network(msg) if msg.contains("Client-Integrity")));
    }

    #[test]
    fn parses_and_claims_twitch_channel_points() {
        let points_json = r#"{"data":{"community":{"id":"37402112","channel":{"self":{"communityPoints":{"balance":1450,"availableClaim":{"id":"claim-abc-123"}}}}}}}"#;
        let claim_json = r#"{"data":{"claimCommunityPoints":{"currentPoints":1500}}}"#;
        let transport = MockHttp(Mutex::new(VecDeque::from([
            HttpResponse {
                status: 200,
                body: points_json.into(),
            },
            HttpResponse {
                status: 200,
                body: claim_json.into(),
            },
        ])));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport)
            .with_tokens(Some(SecretToken::new("oauth-test")), None);
        let status = resolver
            .fetch_channel_points("shroud")
            .expect("fetches points");
        assert_eq!(status.channel_id, "37402112");
        assert_eq!(status.balance, 1450);
        assert_eq!(status.available_claim_id.as_deref(), Some("claim-abc-123"));

        let new_balance = resolver
            .claim_channel_points(&status.channel_id, "claim-abc-123")
            .expect("claims points");
        assert_eq!(new_balance, 1500);
    }

    #[test]
    fn parses_channel_profile_and_filters_non_https_images() {
        let body = r#"{"data":{"user":{"login":"demo","displayName":"Demo","description":"  hello  ","profileImageURL":"https://cdn.example.invalid/a.png","bannerImageURL":"http://insecure.invalid/b.png","createdAt":"2020-01-02T03:04:05Z","followers":{"totalCount":1234},"lastBroadcast":{"startedAt":"2026-11-10T01:00:00Z","title":"Last stream"},"roles":{"isPartner":false,"isAffiliate":true}}}}"#;
        let p = parse_channel_profile_response(body, "demo").expect("profile");
        assert_eq!(p.display_name, "Demo");
        assert_eq!(p.description, "hello");
        assert_eq!(
            p.avatar_url.as_deref(),
            Some("https://cdn.example.invalid/a.png")
        );
        assert_eq!(p.banner_url, None);
        assert_eq!(p.follower_count, Some(1234));
        assert_eq!(p.last_broadcast_title.as_deref(), Some("Last stream"));
        assert_eq!(p.role.as_deref(), Some("affiliate"));
    }

    #[test]
    fn profile_tolerates_missing_fields_and_rejects_unknown_user() {
        let sparse = r#"{"data":{"user":{"login":"demo","lastBroadcast":null,"roles":null}}}"#;
        let p = parse_channel_profile_response(sparse, "demo").expect("profile");
        assert_eq!(p.display_name, "demo");
        assert!(p.description.is_empty());
        assert_eq!(p.follower_count, None);
        assert_eq!(p.role, None);
        assert!(matches!(
            parse_channel_profile_response(r#"{"data":{"user":null}}"#, "gone"),
            Err(PlatformError::InvalidChannel)
        ));
        assert!(parse_channel_profile_response("not json", "x").is_err());
    }

    #[test]
    fn fetch_channel_profile_validates_login_before_any_request() {
        let transport = MockHttp(Mutex::new(VecDeque::new()));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport);
        assert!(matches!(
            resolver.fetch_channel_profile("bad\"login"),
            Err(PlatformError::InvalidChannel)
        ));
    }

    #[test]
    fn parses_notification_settings_and_skips_unfollowed_channels() {
        let body = r#"[
            {"data":{"user":{"login":"Followed_On","self":{"follower":{"disableNotifications":false}}}}},
            {"data":{"user":{"login":"followed_off","self":{"follower":{"disableNotifications":true}}}}},
            {"data":{"user":{"login":"not_followed","self":{"follower":null}}}},
            {"data":{"user":{"login":"no_self","self":null}}},
            {"data":{"user":null}}
        ]"#;
        let map = parse_notification_settings_response(body).expect("settings");
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("followed_on"), Some(&true));
        assert_eq!(map.get("followed_off"), Some(&false));
        assert!(parse_notification_settings_response("{}").is_err());
    }

    #[test]
    fn notification_settings_need_a_token_and_valid_logins() {
        let transport = MockHttp(Mutex::new(VecDeque::new()));
        let anonymous = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport);
        assert!(matches!(
            anonymous.fetch_notification_settings(&["demo".to_string()]),
            Err(PlatformError::AuthRequired)
        ));

        // Invalid logins are dropped before any request, so an empty mock queue is fine.
        let transport = MockHttp(Mutex::new(VecDeque::new()));
        let resolver = TwitchResolver::with_transport(TwitchRemoteConfig::default(), transport)
            .with_tokens(Some(SecretToken::new("tok".to_string())), None);
        let map = resolver
            .fetch_notification_settings(&["bad\"login".to_string()])
            .expect("no request needed");
        assert!(map.is_empty());
    }

    #[test]
    fn notification_settings_are_queried_in_batches_of_25() {
        let one = r#"[{"data":{"user":{"login":"a","self":{"follower":{"disableNotifications":false}}}}}]"#;
        let responses = VecDeque::from([
            HttpResponse {
                status: 200,
                body: one.into(),
            },
            HttpResponse {
                status: 200,
                body: r#"[{"data":{"user":{"login":"z","self":{"follower":{"disableNotifications":true}}}}}]"#.into(),
            },
        ]);
        let resolver = TwitchResolver::with_transport(
            TwitchRemoteConfig::default(),
            MockHttp(Mutex::new(responses)),
        )
        .with_tokens(Some(SecretToken::new("tok".to_string())), None);
        let logins: Vec<String> = (0..26).map(|i| format!("chan{i}")).collect();
        let map = resolver
            .fetch_notification_settings(&logins)
            .expect("two batches");
        assert_eq!(map.get("a"), Some(&true));
        assert_eq!(map.get("z"), Some(&false));
    }
}
