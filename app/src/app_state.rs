//! Unified MVP application state across Twitch & YouTube (P3 / P4 / P5).

use crate::logger::LocalLogger;
use crate::notifications::{LiveNotification, LiveTracker};
use crate::settings::UserPreferences;
use rillcast_core::config::RemoteConfig;
use rillcast_core::credentials::{CredentialStore, SecretToken};
use rillcast_core::platform::{
    ChannelId, ChannelState, ChatEvent, Platform, RaidTarget, StreamStatus,
};
use rillcast_emotes::EmoteCatalog;
use rillcast_hls_loader::{AdBoundaryStrategy, CodecPreference};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Tracks application version and rollback state (P5).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current_version: String,
    pub previous_version: Option<String>,
    pub update_available: Option<String>,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            previous_version: None,
            update_available: None,
        }
    }
}

/// UI-facing commands sent from the WebView frontend.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum UiCommand {
    AddChannel {
        platform: Platform,
        id: String,
    },
    RemoveChannel {
        platform: Platform,
        id: String,
    },
    SelectChannel {
        platform: Platform,
        id: String,
    },
    AcceptManualRaid,
    SetQuality {
        id: Option<String>,
    },
    ApplyRemoteConfig {
        #[allow(dead_code)]
        envelope_json: String,
    },
    SaveTwitchToken {
        token: String,
    },
    ClearTwitchToken,
    LoginPlatform {
        platform: Platform,
    },
    LogoutPlatform {
        platform: Platform,
    },
    ImportStreamlinkConfig {
        content: Option<String>,
    },
    SetNotificationsEnabled {
        enabled: bool,
    },
    ToggleChannelNotify {
        platform: Platform,
        id: String,
    },
    ToggleDefaultLiveChannel {
        platform: Platform,
        id: String,
    },
    UpdatePreferences {
        preferences: UserPreferences,
    },
    ResetPreferences,
    FetchVods {
        channel: String,
    },
    PlayVod {
        vod_id: String,
    },
    DownloadVod {
        vod_id: String,
        title: String,
    },
    CancelVodDownload {
        vod_id: String,
    },
    ClaimChannelPoints {
        channel_id: String,
        claim_id: String,
    },
    Ready,
    PlaybackAnomaly {
        reason: String,
    },
    /// Environment facts measured by the web player (GPU, refresh rate, codec support).
    LogEnvironment {
        summary: String,
    },
    RefreshFollowed,
    RollbackUpdate,
}

/// Result of processing polled channel updates.
#[derive(Debug, Clone, Default)]
pub struct ChannelUpdateOutcome {
    pub notifications: Vec<LiveNotification>,
    pub auto_switch_to: Option<ChannelId>,
}

/// Unified state snapshot pushed to the WebView UI.
#[derive(Debug, Clone, Serialize)]
pub struct UiSnapshot {
    pub channels: Vec<ChannelState>,
    pub active_channel: Option<ChannelId>,
    pub pending_raid: Option<RaidTarget>,
    pub preferred_quality: Option<String>,
    pub codec_preference: &'static str,
    pub ad_boundary_strategy: &'static str,
    pub remote_config_source: &'static str,
    pub update_status: UpdateStatus,
    pub twitch_logged_in: bool,
    pub youtube_logged_in: bool,
    pub notifications_enabled: bool,
    pub streamlink_import_status: Option<String>,
    pub preferences: UserPreferences,
    pub settings_path: String,
    pub environment: crate::env::EnvironmentInfo,
    pub official_notify: std::collections::HashMap<String, bool>,
}

pub struct AppState {
    pub channels: Vec<ChannelState>,
    pub active_channel: Option<ChannelId>,
    /// Raid target is only navigated when the user explicitly triggers `AcceptManualRaid`.
    pub pending_raid: Option<RaidTarget>,
    pub preferred_quality: Option<String>,
    pub codec_preference: CodecPreference,
    pub hardware_allow_hevc: bool,
    pub ad_boundary_strategy: AdBoundaryStrategy,
    pub remote_config: RemoteConfig,
    pub remote_config_source: &'static str,
    pub update_status: UpdateStatus,
    pub twitch_logged_in: bool,
    pub youtube_logged_in: bool,
    pub notifications_enabled: bool,
    pub live_tracker: LiveTracker,
    /// Official Twitch notification setting per followed channel (`channel_key -> bell on`).
    /// When a channel is present here it decides notifications; the local bell is only the
    /// fallback for channels without an official setting (YouTube, unfollowed, lookup failed).
    pub official_notify: std::collections::HashMap<String, bool>,
    pub streamlink_import_status: Option<String>,
    pub preferences: UserPreferences,
    pub settings_path: String,
    pub environment: crate::env::EnvironmentInfo,
    pub emotes: EmoteCatalog,
    pub logger: LocalLogger,
}

impl AppState {
    pub fn new(log_path: PathBuf, codec_preference: CodecPreference) -> Self {
        Self {
            channels: Vec::new(),
            active_channel: None,
            pending_raid: None,
            preferred_quality: None,
            codec_preference,
            hardware_allow_hevc: matches!(codec_preference, CodecPreference::AllowHevc),
            ad_boundary_strategy: AdBoundaryStrategy::KeepPlaying,
            remote_config: RemoteConfig::default(),
            remote_config_source: "builtin-default",
            update_status: UpdateStatus::default(),
            twitch_logged_in: false,
            youtube_logged_in: false,
            notifications_enabled: true,
            live_tracker: LiveTracker::default(),
            streamlink_import_status: None,
            preferences: UserPreferences::default(),
            settings_path: String::new(),
            environment: crate::env::EnvironmentInfo::default(),
            official_notify: std::collections::HashMap::new(),
            emotes: EmoteCatalog::default(),
            logger: LocalLogger::new(log_path),
        }
    }

    pub fn apply_preferences(&mut self, prefs: UserPreferences) {
        let mut prefs = prefs.normalized();
        for ch_id in &prefs.saved_channels {
            if !self.channels.iter().any(|c| &c.channel == ch_id) {
                self.channels.push(ChannelState {
                    channel: ch_id.clone(),
                    display_name: ch_id.id.clone(),
                    title: String::new(),
                    status: StreamStatus::Unknown,
                    viewer_count: None,
                    avatar_url: None,
                    raid_target: None,
                });
            }
        }
        prefs.saved_channels = self.channels.iter().map(|c| c.channel.clone()).collect();
        self.preferred_quality = prefs.default_quality.clone();
        self.notifications_enabled = prefs.notifications_enabled;
        self.codec_preference = match prefs.codec_policy.as_str() {
            "allow_hevc" => CodecPreference::AllowHevc,
            "force_avc" => CodecPreference::ForceAvcFallback,
            _ => {
                if self.hardware_allow_hevc {
                    CodecPreference::AllowHevc
                } else {
                    CodecPreference::ForceAvcFallback
                }
            }
        };
        self.ad_boundary_strategy = match prefs.ad_boundary_strategy.as_str() {
            "rebuild_pipeline" => AdBoundaryStrategy::RebuildPipeline,
            "switch_prewarmed" => AdBoundaryStrategy::SwitchPrewarmed,
            _ => AdBoundaryStrategy::KeepPlaying,
        };
        self.preferences = prefs;
    }

    pub fn sync_auth_status(&mut self, credentials: &dyn CredentialStore) {
        self.twitch_logged_in = credentials
            .get(crate::auth::KEY_TWITCH_OAUTH)
            .ok()
            .flatten()
            .is_some();
        self.youtube_logged_in = credentials
            .get(crate::auth::KEY_YOUTUBE_COOKIE)
            .ok()
            .flatten()
            .is_some();
    }

    pub fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            channels: self.channels.clone(),
            active_channel: self.active_channel.clone(),
            pending_raid: self.pending_raid.clone(),
            preferred_quality: self.preferred_quality.clone(),
            codec_preference: match self.codec_preference {
                CodecPreference::AllowHevc => "allow_hevc",
                CodecPreference::ForceAvcFallback => "force_avc_fallback",
            },
            ad_boundary_strategy: match self.ad_boundary_strategy {
                AdBoundaryStrategy::KeepPlaying => "keep_playing",
                AdBoundaryStrategy::RebuildPipeline => "rebuild_pipeline",
                AdBoundaryStrategy::SwitchPrewarmed => "switch_prewarmed",
            },
            remote_config_source: self.remote_config_source,
            update_status: self.update_status.clone(),
            twitch_logged_in: self.twitch_logged_in,
            youtube_logged_in: self.youtube_logged_in,
            notifications_enabled: self.notifications_enabled,
            streamlink_import_status: self.streamlink_import_status.clone(),
            preferences: self.preferences.clone(),
            settings_path: self.settings_path.clone(),
            environment: self.environment.clone(),
            official_notify: self.official_notify.clone(),
        }
    }

    /// Merges official Twitch notification settings keyed by login (`login -> bell on`).
    pub fn apply_official_notify(&mut self, settings: std::collections::HashMap<String, bool>) {
        for (login, on) in settings {
            let key = crate::settings::channel_key(&ChannelId::new(Platform::Twitch, login));
            self.official_notify.insert(key, on);
        }
    }

    /// Whether going live should notify: the official Twitch setting when known, otherwise
    /// the local per-channel bell.
    pub fn should_notify(&self, channel: &ChannelId) -> bool {
        let key = crate::settings::channel_key(channel);
        match self.official_notify.get(&key) {
            Some(on) => *on,
            None => self.preferences.notify_channels.iter().any(|k| k == &key),
        }
    }

    pub fn process_channel_updates(&mut self, updates: Vec<ChannelState>) -> ChannelUpdateOutcome {
        for updated in &updates {
            if let Some(existing) = self
                .channels
                .iter_mut()
                .find(|c| c.channel == updated.channel)
            {
                existing.status = updated.status;
                if !updated.display_name.is_empty() {
                    existing.display_name = updated.display_name.clone();
                }
                if !updated.title.is_empty() {
                    existing.title = updated.title.clone();
                }
                if updated.viewer_count.is_some() {
                    existing.viewer_count = updated.viewer_count;
                }
                if updated.avatar_url.is_some() {
                    existing.avatar_url = updated.avatar_url.clone();
                }
            } else if updated.status != StreamStatus::Unknown {
                self.channels.push(updated.clone());
            }
        }
        self.channels.sort_by(|a, b| {
            let rank = |s: StreamStatus| match s {
                StreamStatus::Live => 0,
                StreamStatus::Unknown => 1,
                StreamStatus::Offline => 2,
            };
            rank(a.status)
                .cmp(&rank(b.status))
                .then_with(|| {
                    b.viewer_count
                        .unwrap_or(0)
                        .cmp(&a.viewer_count.unwrap_or(0))
                })
                .then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                })
        });
        let transitions = self.live_tracker.detect_transitions(&updates);
        let default_ch = self
            .preferences
            .default_live_channel
            .as_deref()
            .and_then(crate::settings::parse_channel_key);
        let auto_switch_to = default_ch.filter(|target| {
            if self.active_channel.as_ref() == Some(target) {
                return false;
            }
            let transitioned = transitions.iter().any(|n| &n.channel == target);
            let initial_live = self.active_channel.is_none()
                && self
                    .channels
                    .iter()
                    .any(|c| &c.channel == target && c.status == StreamStatus::Live);
            transitioned || initial_live
        });
        let notifications = if self.notifications_enabled {
            transitions
                .into_iter()
                .filter(|n| self.should_notify(&n.channel))
                .collect()
        } else {
            Vec::new()
        };
        ChannelUpdateOutcome {
            notifications,
            auto_switch_to,
        }
    }

    /// Processes a chat event without ever auto-following a raid.
    pub fn apply_chat_event(&mut self, event: ChatEvent) -> ChatEvent {
        match event {
            ChatEvent::RaidNotice(target) => {
                self.pending_raid = Some(target.clone());
                if let Some(active) = &self.active_channel
                    && let Some(ch) = self.channels.iter_mut().find(|c| &c.channel == active)
                {
                    ch.status = StreamStatus::Offline;
                    ch.raid_target = Some(target.clone());
                }
                self.logger.log(
                    "INFO",
                    "raid notice received; waiting for manual user action",
                );
                ChatEvent::RaidNotice(target)
            }
            ChatEvent::Message(mut msg) => {
                msg.fragments = self.emotes.expand_fragments(msg.fragments);
                ChatEvent::Message(msg)
            }
            other => other,
        }
    }

    pub fn handle_command(
        &mut self,
        cmd: UiCommand,
        credentials: &dyn CredentialStore,
    ) -> Result<(), String> {
        match cmd {
            UiCommand::AddChannel { platform, id } => {
                let clean = id.trim().to_string();
                if clean.is_empty() {
                    return Err("channel id cannot be empty".into());
                }
                let channel = ChannelId::new(platform, clean.clone());
                if !self.channels.iter().any(|c| c.channel == channel) {
                    self.channels.push(ChannelState {
                        channel: channel.clone(),
                        display_name: clean,
                        title: String::new(),
                        status: StreamStatus::Unknown,
                        viewer_count: None,
                        avatar_url: None,
                        raid_target: None,
                    });
                }
                if self.active_channel.is_none() {
                    self.active_channel = Some(channel);
                }
                self.preferences.saved_channels =
                    self.channels.iter().map(|c| c.channel.clone()).collect();
            }
            UiCommand::RemoveChannel { platform, id } => {
                let target = ChannelId::new(platform, id);
                self.channels.retain(|c| c.channel != target);
                if self.active_channel.as_ref() == Some(&target) {
                    self.active_channel = self.channels.first().map(|c| c.channel.clone());
                    self.pending_raid = None;
                }
                self.preferences.saved_channels =
                    self.channels.iter().map(|c| c.channel.clone()).collect();
            }
            UiCommand::SelectChannel { platform, id } => {
                let target = ChannelId::new(platform, id);
                self.active_channel = Some(target);
                self.pending_raid = None;
            }
            UiCommand::AcceptManualRaid => {
                if let Some(raid) = self.pending_raid.take() {
                    let next = raid.channel.clone();
                    if !self.channels.iter().any(|c| c.channel == next) {
                        self.channels.push(ChannelState {
                            channel: next.clone(),
                            display_name: raid.display_name,
                            title: String::new(),
                            status: StreamStatus::Unknown,
                            viewer_count: None,
                            avatar_url: None,
                            raid_target: None,
                        });
                    }
                    self.active_channel = Some(next);
                }
            }
            UiCommand::SetQuality { id } => {
                self.preferred_quality = id;
            }
            UiCommand::ApplyRemoteConfig { .. } => {
                self.logger
                    .log("WARN", "rejected ApplyRemoteConfig from UI IPC");
                return Err("remote config updates are not accepted from UI".into());
            }
            UiCommand::SaveTwitchToken { token } => {
                credentials
                    .set(crate::auth::KEY_TWITCH_OAUTH, &SecretToken::new(token))
                    .map_err(|e| e.to_string())?;
                self.twitch_logged_in = true;
                self.logger
                    .log("INFO", "saved Twitch token to credential store");
            }
            UiCommand::ClearTwitchToken => {
                crate::auth::clear_twitch_auth(credentials).map_err(|e| e.to_string())?;
                self.twitch_logged_in = false;
                self.logger
                    .log("INFO", "cleared Twitch token from credential store");
            }
            UiCommand::LoginPlatform { .. } => {}
            UiCommand::LogoutPlatform { platform } => match platform {
                Platform::Twitch => {
                    crate::auth::clear_twitch_auth(credentials).map_err(|e| e.to_string())?;
                    self.twitch_logged_in = false;
                    self.logger.log("INFO", "logged out from Twitch");
                }
                Platform::YouTube => {
                    crate::auth::clear_youtube_cookie(credentials).map_err(|e| e.to_string())?;
                    self.youtube_logged_in = false;
                    self.logger.log("INFO", "logged out from YouTube");
                }
            },
            UiCommand::ImportStreamlinkConfig { content } => {
                let raw_text = match content {
                    Some(text) => text,
                    None => {
                        let mut combined = String::new();
                        let mut found_files = Vec::new();
                        for path in crate::streamlink_config::default_streamlink_config_paths() {
                            if path.is_file()
                                && let Ok(text) = std::fs::read_to_string(&path)
                            {
                                found_files.push(path.display().to_string());
                                combined.push_str(&text);
                                combined.push('\n');
                            }
                        }
                        if found_files.is_empty() {
                            self.streamlink_import_status = Some(
                                "找不到 %APPDATA%\\streamlink\\config 或 config.twitch".into(),
                            );
                            return Ok(());
                        }
                        combined
                    }
                };
                let parsed = crate::streamlink_config::parse_streamlink_config(&raw_text);
                if let Some(ref oauth) = parsed.twitch_oauth {
                    credentials
                        .set(crate::auth::KEY_TWITCH_OAUTH, oauth)
                        .map_err(|e| e.to_string())?;
                    self.twitch_logged_in = true;
                }
                if let Some(ref integrity) = parsed.twitch_client_integrity {
                    credentials
                        .set(crate::auth::KEY_TWITCH_INTEGRITY, integrity)
                        .map_err(|e| e.to_string())?;
                }
                if let Some(ref yt_cookie) = parsed.youtube_cookie {
                    crate::auth::save_youtube_cookie(credentials, yt_cookie)
                        .map_err(|e| e.to_string())?;
                    self.youtube_logged_in = true;
                }
                if let Some(ref quality) = parsed.preferred_quality {
                    self.preferred_quality = Some(quality.clone());
                }
                let summary = parsed.summary();
                self.streamlink_import_status = Some(summary.clone());
                self.logger
                    .log("INFO", &format!("imported streamlink config: {summary}"));
            }
            UiCommand::SetNotificationsEnabled { enabled } => {
                self.notifications_enabled = enabled;
                self.preferences.notifications_enabled = enabled;
                self.logger.log(
                    "INFO",
                    if enabled {
                        "enabled go-live notifications"
                    } else {
                        "disabled go-live notifications"
                    },
                );
            }
            UiCommand::ToggleChannelNotify { platform, id } => {
                let clean = id.trim();
                if clean.is_empty() {
                    return Err("channel id cannot be empty".into());
                }
                let ch = ChannelId::new(platform, clean);
                let key = crate::settings::channel_key(&ch);
                if let Some(pos) = self
                    .preferences
                    .notify_channels
                    .iter()
                    .position(|k| k == &key)
                {
                    self.preferences.notify_channels.remove(pos);
                    self.logger
                        .log("INFO", &format!("disabled live notification for {key}"));
                } else {
                    self.preferences.notify_channels.push(key.clone());
                    self.logger
                        .log("INFO", &format!("enabled live notification for {key}"));
                }
            }
            UiCommand::ToggleDefaultLiveChannel { platform, id } => {
                let clean = id.trim();
                if clean.is_empty() {
                    return Err("channel id cannot be empty".into());
                }
                let ch = ChannelId::new(platform, clean);
                let key = crate::settings::channel_key(&ch);
                if self.preferences.default_live_channel.as_deref() == Some(key.as_str()) {
                    self.preferences.default_live_channel = None;
                    self.logger.log("INFO", "cleared default live channel");
                } else {
                    self.preferences.default_live_channel = Some(key.clone());
                    self.logger
                        .log("INFO", &format!("set default live channel to {key}"));
                    if self.active_channel.is_none()
                        && self
                            .channels
                            .iter()
                            .any(|c| c.channel == ch && c.status == StreamStatus::Live)
                    {
                        self.active_channel = Some(ch);
                    }
                }
            }
            UiCommand::UpdatePreferences { preferences } => {
                self.apply_preferences(preferences);
                self.logger.log("INFO", "updated user preferences");
            }
            UiCommand::ResetPreferences => {
                let defaults = UserPreferences {
                    saved_channels: self.channels.iter().map(|c| c.channel.clone()).collect(),
                    ..UserPreferences::default()
                };
                self.apply_preferences(defaults);
                self.logger
                    .log("INFO", "reset user preferences to defaults");
            }
            UiCommand::FetchVods { .. }
            | UiCommand::PlayVod { .. }
            | UiCommand::DownloadVod { .. }
            | UiCommand::CancelVodDownload { .. }
            | UiCommand::ClaimChannelPoints { .. }
            | UiCommand::Ready
            | UiCommand::PlaybackAnomaly { .. }
            | UiCommand::RefreshFollowed => {}
            UiCommand::LogEnvironment { summary } => {
                let clean: String = summary
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .take(600)
                    .collect();
                self.logger
                    .log("INFO", &format!("environment (player): {clean}"));
            }
            UiCommand::RollbackUpdate => {
                if let Some(prev) = self.update_status.previous_version.take() {
                    self.update_status.current_version = prev;
                    self.logger.log("INFO", "rolled back to previous version");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rillcast_core::credentials::MemoryCredentialStore;

    #[test]
    fn raid_never_auto_follows_and_only_manual_accept_switches_channel() {
        let log_path =
            std::env::temp_dir().join(format!("rillcast-test-{}.log", std::process::id()));
        let mut state = AppState::new(log_path.clone(), CodecPreference::AllowHevc);
        let creds = MemoryCredentialStore::default();

        state
            .handle_command(
                UiCommand::AddChannel {
                    platform: Platform::Twitch,
                    id: "streamer_a".into(),
                },
                &creds,
            )
            .expect("add channel");
        assert_eq!(
            state.active_channel,
            Some(ChannelId::new(Platform::Twitch, "streamer_a"))
        );

        let raid = RaidTarget {
            channel: ChannelId::new(Platform::Twitch, "streamer_b"),
            display_name: "Streamer B".into(),
        };
        state.apply_chat_event(ChatEvent::RaidNotice(raid.clone()));
        assert_eq!(
            state.active_channel,
            Some(ChannelId::new(Platform::Twitch, "streamer_a"))
        );
        assert_eq!(state.pending_raid, Some(raid));

        state
            .handle_command(UiCommand::AcceptManualRaid, &creds)
            .expect("manual raid");
        assert_eq!(
            state.active_channel,
            Some(ChannelId::new(Platform::Twitch, "streamer_b"))
        );
        assert_eq!(state.pending_raid, None);
        let _ = std::fs::remove_file(log_path);
    }

    #[test]
    fn process_channel_updates_adds_new_followed_live_channels_and_sorts_live_first() {
        let log_path =
            std::env::temp_dir().join(format!("rillcast-follow-{}.log", std::process::id()));
        let mut state = AppState::new(log_path.clone(), CodecPreference::AllowHevc);
        let creds = MemoryCredentialStore::default();
        state
            .handle_command(
                UiCommand::AddChannel {
                    platform: Platform::Twitch,
                    id: "offline_one".into(),
                },
                &creds,
            )
            .expect("add offline");

        state
            .handle_command(
                UiCommand::ToggleChannelNotify {
                    platform: Platform::Twitch,
                    id: "followed_live".into(),
                },
                &creds,
            )
            .expect("enable notify");
        state
            .handle_command(
                UiCommand::ToggleDefaultLiveChannel {
                    platform: Platform::Twitch,
                    id: "followed_live".into(),
                },
                &creds,
            )
            .expect("set default live");

        let outcome = state.process_channel_updates(vec![
            ChannelState {
                channel: ChannelId::new(Platform::Twitch, "offline_one"),
                display_name: "offline_one".into(),
                title: String::new(),
                status: StreamStatus::Offline,
                viewer_count: None,
                avatar_url: None,
                raid_target: None,
            },
            ChannelState {
                channel: ChannelId::new(Platform::Twitch, "followed_live"),
                display_name: "FollowedLive".into(),
                title: "Live Stream!".into(),
                status: StreamStatus::Live,
                viewer_count: Some(500),
                avatar_url: None,
                raid_target: None,
            },
            ChannelState {
                channel: ChannelId::new(Platform::Twitch, "unmuted_other"),
                display_name: "UnmutedOther".into(),
                title: "Other".into(),
                status: StreamStatus::Live,
                viewer_count: Some(100),
                avatar_url: None,
                raid_target: None,
            },
        ]);
        assert_eq!(outcome.notifications.len(), 1);
        assert_eq!(outcome.notifications[0].channel.id, "followed_live");
        assert_eq!(
            outcome.auto_switch_to,
            Some(ChannelId::new(Platform::Twitch, "followed_live"))
        );
        assert_eq!(state.channels.len(), 3);
        assert_eq!(state.channels[0].channel.id, "followed_live");
        assert_eq!(state.channels[2].channel.id, "offline_one");
        let _ = std::fs::remove_file(log_path);
    }

    #[test]
    fn log_environment_sanitizes_and_truncates_player_summary() {
        let log_path =
            std::env::temp_dir().join(format!("rillcast-envlog-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log_path);
        let mut state = AppState::new(log_path.clone(), CodecPreference::AllowHevc);
        let creds = MemoryCredentialStore::default();
        let long = format!(
            "gpu=X
refresh=60{}",
            "a".repeat(2000)
        );
        state
            .handle_command(UiCommand::LogEnvironment { summary: long }, &creds)
            .expect("log environment");
        let text = std::fs::read_to_string(&log_path).expect("log file");
        assert!(text.contains("environment (player): gpu=X refresh=60"));
        assert!(
            text.lines().count() == 1,
            "newlines must not split log lines"
        );
        assert!(text.len() < 800);
        let _ = std::fs::remove_file(log_path);
    }

    #[test]
    fn official_twitch_setting_overrides_the_local_bell() {
        let log_path =
            std::env::temp_dir().join(format!("rillcast-official-{}.log", std::process::id()));
        let mut state = AppState::new(log_path.clone(), CodecPreference::AllowHevc);
        let on = ChannelId::new(Platform::Twitch, "official_on");
        let off = ChannelId::new(Platform::Twitch, "official_off");
        let unknown = ChannelId::new(Platform::Twitch, "unknown_chan");
        let yt = ChannelId::new(Platform::YouTube, "yt_video");

        // Local bell only for `off` and `unknown`.
        state.preferences.notify_channels = vec![
            crate::settings::channel_key(&off),
            crate::settings::channel_key(&unknown),
        ];
        state.apply_official_notify(std::collections::HashMap::from([
            ("Official_On".to_string(), true),
            ("official_off".to_string(), false),
        ]));

        assert!(
            state.should_notify(&on),
            "official on wins without a local bell"
        );
        assert!(
            !state.should_notify(&off),
            "official off wins over a local bell"
        );
        assert!(
            state.should_notify(&unknown),
            "no official setting -> local bell"
        );
        assert!(!state.should_notify(&yt), "no official setting and no bell");
        let _ = std::fs::remove_file(log_path);
    }
}
