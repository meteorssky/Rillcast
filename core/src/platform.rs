//! Platform-independent channel, stream, and chat models shared by Twitch and YouTube.

use crate::Source;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;

/// Supported streaming platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Twitch,
    YouTube,
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
        })
    }
}

/// Platform-qualified channel identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChannelId {
    pub platform: Platform,
    pub id: String,
}

impl ChannelId {
    /// Twitch logins are case-insensitive and are stored lower-case; YouTube ids are
    /// case-sensitive and kept as given. Deserialisation does not go through here.
    pub fn new(platform: Platform, id: impl Into<String>) -> Self {
        let mut id = id.into();
        if platform == Platform::Twitch {
            id.make_ascii_lowercase();
        }
        Self { platform, id }
    }
}

/// Live status of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamStatus {
    Live,
    Offline,
    Unknown,
}

/// Optional raid destination shown for manual user action only; never auto-followed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaidTarget {
    pub channel: ChannelId,
    pub display_name: String,
}

/// Unified channel state presented by the UI without platform-specific branches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelState {
    pub channel: ChannelId,
    pub display_name: String,
    pub title: String,
    pub status: StreamStatus,
    pub viewer_count: Option<u64>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub raid_target: Option<RaidTarget>,
}

/// A stream quality variant reported by a platform resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamVariant {
    pub id: String,
    pub label: String,
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub bandwidth: Option<u64>,
}

/// Resolved playable stream for a channel. URLs are redacted from `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct PlatformStream {
    pub channel: ChannelId,
    pub master_source: Source,
    pub variants: Vec<StreamVariant>,
    pub is_live: bool,
}

impl fmt::Debug for PlatformStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformStream")
            .field("channel", &self.channel)
            .field("variants", &self.variants)
            .field("is_live", &self.is_live)
            .finish_non_exhaustive()
    }
}

/// A single rendered fragment inside a chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatFragment {
    Text {
        text: String,
    },
    Emote {
        id: String,
        name: String,
        url: Option<String>,
    },
    Unknown,
}

/// Normalized chat message across platforms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub author: String,
    pub badges: Vec<String>,
    pub fragments: Vec<ChatFragment>,
    pub timestamp_ms: u64,
    pub is_system: bool,
}

/// Normalized chat connection events; unknown events are preserved without panicking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEvent {
    Connected,
    Disconnected { reason: String },
    Message(ChatMessage),
    RaidNotice(RaidTarget),
    Unknown { kind: String },
}

/// Platform resolution and chat transport errors. Must never contain tokens or raw URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    InvalidChannel,
    Offline,
    Timeout,
    Network(String),
    Parse(String),
    AuthRequired,
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChannel => f.write_str("invalid channel identifier"),
            Self::Offline => f.write_str("channel is offline"),
            Self::Timeout => f.write_str("request timed out"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
            Self::Parse(msg) => write!(f, "parse error: {msg}"),
            Self::AuthRequired => f.write_str("authentication required"),
        }
    }
}

impl Error for PlatformError {}

/// Resolves channel metadata and playable stream URLs.
pub trait StreamResolver {
    fn platform(&self) -> Platform;
    fn channel_state(&self, channel_id: &str) -> Result<ChannelState, PlatformError>;
    fn resolve_stream(&self, channel_id: &str) -> Result<PlatformStream, PlatformError>;
}

/// Polls or streams normalized chat events for a channel.
pub trait ChatConnection {
    fn connect(&mut self, channel_id: &str) -> Result<(), PlatformError>;
    fn poll_events(&mut self) -> Result<Vec<ChatEvent>, PlatformError>;
    fn disconnect(&mut self);
}
