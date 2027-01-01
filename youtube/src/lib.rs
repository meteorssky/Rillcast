//! YouTube Innertube stream & live chat parser (P4 / C6).
//!
//! Reference (behavior only, not ported code):
//! - Streamlink `src/streamlink/plugins/youtube.py` (checked 2026-11-14)
//!   for ANDROID Innertube `hlsManifestUrl` resolution and live chat polling.
//!
//! Unverified against live YouTube endpoints until L3 integration.

use rillcast_core::Source;
use rillcast_core::config::YouTubeRemoteConfig;
use rillcast_core::credentials::SecretToken;
use rillcast_core::http::{HttpTransport, WinHttpTransport};
use rillcast_core::platform::{
    ChannelId, ChannelState, ChatConnection, ChatEvent, ChatFragment, ChatMessage, Platform,
    PlatformError, PlatformStream, StreamResolver, StreamStatus,
};
use rillcast_core::reconnect::BackoffPolicy;
use serde::Deserialize;
use serde_json::Value;

/// Builds the ANDROID Innertube `player` request body using `YouTubeRemoteConfig`.
pub fn build_android_player_request(video_id: &str, config: &YouTubeRemoteConfig) -> String {
    serde_json::json!({
        "videoId": video_id,
        "context": {
            "client": {
                "clientName": "ANDROID",
                "clientVersion": config.android_client_version,
                "hl": "en",
                "gl": "US",
                "androidSdkVersion": 34,
            }
        }
    })
    .to_string()
}

/// Builds an Innertube `get_live_chat` request body using `YouTubeRemoteConfig`.
pub fn build_live_chat_request(continuation: &str, config: &YouTubeRemoteConfig) -> String {
    serde_json::json!({
        "continuation": continuation,
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": config.web_client_version,
            }
        }
    })
    .to_string()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlayerResponse {
    playability_status: Option<PlayabilityStatus>,
    streaming_data: Option<StreamingData>,
    video_details: Option<VideoDetails>,
}

#[derive(Deserialize)]
struct PlayabilityStatus {
    status: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamingData {
    hls_manifest_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VideoDetails {
    author: Option<String>,
    title: Option<String>,
    is_live: Option<bool>,
}

/// Parses an Innertube `player` response into unified `ChannelState` and optional `PlatformStream`.
///
/// Both are identified by the requested `video_id` (not the uploader's channel id), because
/// callers match results back to the entry they asked about.
pub fn parse_player_response(
    video_id: &str,
    body: &str,
) -> Result<(ChannelState, Option<PlatformStream>), PlatformError> {
    let parsed: PlayerResponse = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid YouTube player JSON".into()))?;
    let details = parsed.video_details.as_ref();
    let channel = ChannelId::new(Platform::YouTube, video_id);
    let display_name = details
        .and_then(|d| d.author.clone())
        .unwrap_or_else(|| video_id.to_string());
    let title = details.and_then(|d| d.title.clone()).unwrap_or_default();
    let is_live = details.and_then(|d| d.is_live).unwrap_or(false);
    let playable = parsed.playability_status.and_then(|p| p.status).as_deref() == Some("OK");

    let hls_url = parsed
        .streaming_data
        .and_then(|s| s.hls_manifest_url)
        .filter(|u| !u.is_empty());

    let status = if playable && is_live && hls_url.is_some() {
        StreamStatus::Live
    } else {
        StreamStatus::Offline
    };

    let state = ChannelState {
        channel: channel.clone(),
        display_name,
        title,
        status,
        viewer_count: None,
        avatar_url: None,
        raid_target: None,
    };

    let stream = if status == StreamStatus::Live {
        hls_url.map(|url| PlatformStream {
            channel,
            master_source: Source { url },
            variants: Vec::new(),
            is_live: true,
        })
    } else {
        None
    };

    Ok((state, stream))
}

/// Result of parsing a `get_live_chat` JSON payload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveChatPage {
    pub events: Vec<ChatEvent>,
    pub next_continuation: Option<String>,
}

/// Parses an Innertube `get_live_chat` response, tolerating unknown renderers without panicking.
pub fn parse_live_chat_response(body: &str) -> Result<LiveChatPage, PlatformError> {
    let root: Value = serde_json::from_str(body)
        .map_err(|_| PlatformError::Parse("invalid YouTube live chat JSON".into()))?;

    let mut page = LiveChatPage::default();
    let live_chat_cont = root
        .pointer("/continuationContents/liveChatContinuation")
        .unwrap_or(&Value::Null);

    if let Some(conts) = live_chat_cont
        .get("continuations")
        .and_then(Value::as_array)
    {
        for cont in conts {
            let next = cont
                .pointer("/invalidationContinuationData/continuation")
                .or_else(|| cont.pointer("/timedContinuationData/continuation"))
                .and_then(Value::as_str);
            if let Some(token) = next {
                page.next_continuation = Some(token.to_string());
                break;
            }
        }
    }

    if let Some(actions) = live_chat_cont.get("actions").and_then(Value::as_array) {
        for action in actions {
            let Some(item) = action.pointer("/addChatItemAction/item") else {
                continue;
            };
            page.events.push(parse_chat_item(item));
        }
    }

    Ok(page)
}

fn parse_chat_item(item: &Value) -> ChatEvent {
    let Some(obj) = item.as_object() else {
        return ChatEvent::Unknown {
            kind: "non_object_item".to_string(),
        };
    };

    if let Some(renderer) = obj
        .get("liveChatTextMessageRenderer")
        .or_else(|| obj.get("liveChatPaidMessageRenderer"))
    {
        let id = renderer
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let author = renderer
            .pointer("/authorName/simpleText")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let timestamp_ms = renderer
            .get("timestampUsec")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .map(|usec| usec / 1000)
            .unwrap_or(0);
        let fragments = parse_runs(renderer.pointer("/message/runs"));
        return ChatEvent::Message(ChatMessage {
            id,
            author,
            badges: Vec::new(),
            fragments,
            timestamp_ms,
            is_system: false,
        });
    }

    let kind = obj
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "empty_item".to_string());
    ChatEvent::Unknown { kind }
}

fn parse_runs(runs: Option<&Value>) -> Vec<ChatFragment> {
    let Some(arr) = runs.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .map(|run| {
            if let Some(text) = run.get("text").and_then(Value::as_str) {
                ChatFragment::Text {
                    text: text.to_string(),
                }
            } else if let Some(emoji) = run.get("emoji") {
                let id = emoji
                    .get("emojiId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = emoji
                    .pointer("/shortcuts/0")
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_string();
                let url = emoji
                    .pointer("/image/thumbnails/0/url")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                ChatFragment::Emote { id, name, url }
            } else {
                ChatFragment::Unknown
            }
        })
        .collect()
}

/// Validates a YouTube video ID (`[a-zA-Z0-9_-]{6,32}`).
pub fn is_valid_video_id(video_id: &str) -> bool {
    (6..=32).contains(&video_id.len())
        && video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// YouTube Innertube stream resolver using `YouTubeRemoteConfig` and `HttpTransport`.
pub struct YouTubeResolver<T = WinHttpTransport> {
    config: YouTubeRemoteConfig,
    transport: T,
    cookie: Option<SecretToken>,
}

impl YouTubeResolver<WinHttpTransport> {
    pub fn new(config: YouTubeRemoteConfig) -> Self {
        Self::with_transport(config, WinHttpTransport)
    }
}

impl<T: HttpTransport> YouTubeResolver<T> {
    pub fn with_transport(config: YouTubeRemoteConfig, transport: T) -> Self {
        Self {
            config,
            transport,
            cookie: None,
        }
    }

    pub fn with_cookie(mut self, cookie: Option<SecretToken>) -> Self {
        self.cookie = cookie;
        self
    }

    fn fetch_player(
        &self,
        video_id: &str,
    ) -> Result<(ChannelState, Option<PlatformStream>), PlatformError> {
        if !is_valid_video_id(video_id) {
            return Err(PlatformError::InvalidChannel);
        }
        let body = build_android_player_request(video_id, &self.config);
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(ref cookie) = self.cookie {
            headers.push(("Cookie", cookie.expose()));
        }
        let resp = self.transport.request(
            "POST",
            &self.config.innertube_endpoint,
            &headers,
            Some(&body),
        )?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(PlatformError::Network(format!(
                "YouTube Innertube status {}",
                resp.status
            )));
        }
        parse_player_response(video_id, &resp.body)
    }
}

impl<T: HttpTransport> StreamResolver for YouTubeResolver<T> {
    fn platform(&self) -> Platform {
        Platform::YouTube
    }

    fn channel_state(&self, channel_id: &str) -> Result<ChannelState, PlatformError> {
        let (state, _) = self.fetch_player(channel_id)?;
        Ok(state)
    }

    fn resolve_stream(&self, channel_id: &str) -> Result<PlatformStream, PlatformError> {
        let (_, stream) = self.fetch_player(channel_id)?;
        stream.ok_or(PlatformError::Offline)
    }
}

/// YouTube InnerTube `get_live_chat` poller implementing `ChatConnection`.
pub struct YouTubeChatClient<T = WinHttpTransport> {
    config: YouTubeRemoteConfig,
    transport: T,
    continuation: Option<String>,
    backoff: BackoffPolicy,
    connected: bool,
}

impl YouTubeChatClient<WinHttpTransport> {
    pub fn new(config: YouTubeRemoteConfig) -> Self {
        Self::with_transport(config, WinHttpTransport)
    }
}

impl<T: HttpTransport> YouTubeChatClient<T> {
    pub fn with_transport(config: YouTubeRemoteConfig, transport: T) -> Self {
        Self {
            config,
            transport,
            continuation: None,
            backoff: BackoffPolicy::default(),
            connected: false,
        }
    }

    pub fn set_continuation(&mut self, token: impl Into<String>) {
        self.continuation = Some(token.into());
    }

    pub fn next_reconnect_delay(&mut self) -> std::time::Duration {
        self.backoff.next_delay()
    }
}

impl<T: HttpTransport> ChatConnection for YouTubeChatClient<T> {
    fn connect(&mut self, channel_id: &str) -> Result<(), PlatformError> {
        if channel_id.trim().is_empty() {
            return Err(PlatformError::InvalidChannel);
        }
        self.connected = true;
        self.backoff.reset();
        Ok(())
    }

    fn poll_events(&mut self) -> Result<Vec<ChatEvent>, PlatformError> {
        let Some(ref cont) = self.continuation else {
            return Ok(Vec::new());
        };
        let payload = build_live_chat_request(cont, &self.config);
        let resp = self.transport.request(
            "POST",
            &self.config.live_chat_endpoint,
            &[("Content-Type", "application/json")],
            Some(&payload),
        )?;
        if resp.status < 200 || resp.status >= 300 {
            self.connected = false;
            return Err(PlatformError::Network(format!(
                "YouTube chat status {}",
                resp.status
            )));
        }
        let page = parse_live_chat_response(&resp.body)?;
        if let Some(next) = page.next_continuation {
            self.continuation = Some(next);
        }
        Ok(page.events)
    }

    fn disconnect(&mut self) {
        self.connected = false;
        self.continuation = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rillcast_core::http::HttpResponse;

    struct StaticHttp(HttpResponse);
    impl HttpTransport for StaticHttp {
        fn request(
            &self,
            _method: &str,
            _url: &str,
            _headers: &[(&str, &str)],
            _body: Option<&str>,
        ) -> Result<HttpResponse, PlatformError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn offline_player_response_keeps_requested_video_id() {
        let body = r#"{
            "playabilityStatus": {"status": "OK"},
            "videoDetails": {"channelId": "UC123", "author": "Creator", "title": "Ended", "isLive": false}
        }"#;
        let (state, stream) = parse_player_response("dQw4w9WgXcQ", body).expect("parses");
        assert!(stream.is_none());
        assert_eq!(state.status, StreamStatus::Offline);
        assert_eq!(state.channel.id, "dQw4w9WgXcQ");
        assert_eq!(state.display_name, "Creator");
        assert_eq!(state.title, "Ended");
    }

    #[test]
    fn parses_live_youtube_player_and_live_chat_with_unknown_renderer() {
        let player_json = r#"{
            "playabilityStatus": {"status": "OK"},
            "streamingData": {"hlsManifestUrl": "https://example.invalid/yt.m3u8"},
            "videoDetails": {"channelId": "UC123", "author": "Creator", "title": "Live Stream", "isLive": true}
        }"#;
        let resolver = YouTubeResolver::with_transport(
            YouTubeRemoteConfig::default(),
            StaticHttp(HttpResponse {
                status: 200,
                body: player_json.into(),
            }),
        );
        let stream = resolver.resolve_stream("dQw4w9WgXcQ").expect("live stream");
        assert!(stream.is_live);
        assert_eq!(stream.channel.id, "dQw4w9WgXcQ");
        let state = resolver.channel_state("dQw4w9WgXcQ").expect("live state");
        assert_eq!(state.status, StreamStatus::Live);
        assert_eq!(state.channel.id, "dQw4w9WgXcQ");
        assert_eq!(state.display_name, "Creator");
        assert_eq!(state.title, "Live Stream");

        let chat_json = r#"{
            "continuationContents": {
                "liveChatContinuation": {
                    "continuations": [{"invalidationContinuationData": {"continuation": "next_tok"}}],
                    "actions": [
                        {"addChatItemAction": {"item": {"liveChatTextMessageRenderer": {
                            "id": "c1",
                            "authorName": {"simpleText": "Bob"},
                            "timestampUsec": "5000000",
                            "message": {"runs": [{"text": "hello"}]}
                        }}}},
                        {"addChatItemAction": {"item": {"liveChatFutureGifRenderer": {"id": "x"}}}}
                    ]
                }
            }
        }"#;
        let page = parse_live_chat_response(chat_json).expect("chat parses");
        assert_eq!(page.next_continuation.as_deref(), Some("next_tok"));
        assert_eq!(page.events.len(), 2);
        assert!(matches!(&page.events[0], ChatEvent::Message(m) if m.author == "Bob"));
        assert_eq!(
            page.events[1],
            ChatEvent::Unknown {
                kind: "liveChatFutureGifRenderer".to_string()
            }
        );
    }
}
