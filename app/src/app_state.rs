//! Unified MVP application state across Twitch & YouTube (P3 / P4 / P5).

use crate::logger::LocalLogger;
use crate::notifications::{LiveNotification, LiveTracker};
use crate::playback::{Effect, Playback};
use crate::settings::UserPreferences;
use crate::twitch_account::{AccountSession, LoginFlow};
use rillcast_core::config::RemoteConfig;
use rillcast_core::credentials::{CredentialStore, SecretToken};
use rillcast_core::platform::{
    ChannelId, ChannelState, ChatEvent, Platform, PlatformError, RaidTarget, StreamStatus,
};
use rillcast_emotes::EmoteCatalog;
use rillcast_hls_loader::{AdBoundaryStrategy, CodecPreference};
use rillcast_twitch::account::AccountTokens;
use rillcast_twitch::http::HttpTransport;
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
    CancelTwitchLogin,
    ReopenTwitchLogin,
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
        /// Player position in seconds, used to resume a VOD.
        #[serde(default)]
        position: Option<f64>,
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

/// What the user has to see while approving a device login.
#[derive(Debug, Clone, Serialize)]
pub struct DeviceLoginView {
    pub user_code: String,
    pub verification_uri: String,
}

/// Unified state snapshot pushed to the WebView UI.
#[derive(Debug, Clone, Serialize)]
pub struct UiSnapshot {
    pub channels: Vec<ChannelState>,
    pub active_channel: Option<ChannelId>,
    /// `"live"` or `"vod"`; `None` while stopped.
    pub playback_kind: Option<&'static str>,
    /// `"resolving"`, `"playing"`, `"offline"` or `"failed"`; `None` while stopped.
    pub playback_phase: Option<&'static str>,
    pub pending_raid: Option<RaidTarget>,
    pub preferred_quality: Option<String>,
    pub codec_preference: &'static str,
    pub ad_boundary_strategy: &'static str,
    pub remote_config_source: &'static str,
    pub update_status: UpdateStatus,
    /// Either Twitch credential is stored.
    pub twitch_logged_in: bool,
    pub twitch_account_logged_in: bool,
    pub twitch_web_logged_in: bool,
    pub twitch_account_name: Option<String>,
    pub twitch_account_status: Option<String>,
    pub twitch_login_waiting: bool,
    pub twitch_device_login: Option<DeviceLoginView>,
    /// About the pasted web token.
    pub twitch_login_status: Option<String>,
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
    /// A web token (`auth-token`) is stored.
    pub twitch_web_logged_in: bool,
    /// The official account is signed in.
    pub twitch_account_logged_in: bool,
    /// Login name of the official account, once Twitch has confirmed it.
    pub twitch_account_name: Option<String>,
    pub twitch_account_status: Option<String>,
    pub twitch_login_flow: LoginFlow,
    /// Result of the last web token check, shown in the account settings.
    pub twitch_login_status: Option<String>,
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
    pub playback: Playback,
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
            twitch_web_logged_in: false,
            twitch_account_logged_in: false,
            twitch_account_name: None,
            twitch_account_status: None,
            twitch_login_flow: LoginFlow::default(),
            twitch_login_status: None,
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
            playback: Playback::default(),
        }
    }

    pub fn apply_preferences(&mut self, prefs: UserPreferences) {
        let mut prefs = prefs.normalized();
        for saved in &prefs.saved_channels {
            // Deserialised ids bypass `ChannelId::new`, so normalise them here.
            let channel = ChannelId::new(saved.platform, saved.id.clone());
            if !self.channels.iter().any(|c| c.channel == channel) {
                self.channels.push(ChannelState {
                    channel,
                    display_name: saved.id.clone(),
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
        self.twitch_web_logged_in = credentials
            .get(crate::auth::KEY_TWITCH_OAUTH)
            .ok()
            .flatten()
            .is_some();
        self.twitch_account_logged_in = credentials
            .get(crate::twitch_account::KEY_TWITCH_ACCOUNT)
            .ok()
            .flatten()
            .is_some();
        self.youtube_logged_in = credentials
            .get(crate::auth::KEY_YOUTUBE_COOKIE)
            .ok()
            .flatten()
            .is_some();
    }

    pub fn twitch_logged_in(&self) -> bool {
        self.twitch_web_logged_in || self.twitch_account_logged_in
    }

    /// Signs in with the approved tokens, unless `attempt` was cancelled or superseded, in which
    /// case the tokens are handed back to be revoked. `None` tokens mean Twitch ended the login.
    pub fn finish_device_login<S: CredentialStore, T: HttpTransport>(
        &mut self,
        account: &AccountSession<S, T>,
        attempt: u64,
        tokens: Option<AccountTokens>,
    ) -> Option<AccountTokens> {
        if !self.twitch_login_flow.finish(attempt) {
            return tokens;
        }
        let status = match tokens.map(|tokens| account.sign_in(&tokens)) {
            Some(Ok(())) => {
                self.twitch_account_logged_in = true;
                self.twitch_account_name = None;
                self.logger.log("INFO", "signed in to the Twitch account");
                None
            }
            Some(Err(err)) => {
                self.logger
                    .log("WARN", &format!("failed to store Twitch sign-in: {err}"));
                // The write may have left the previous sign-in in place.
                self.twitch_account_logged_in = account.signed_in();
                Some("無法存入 Windows 認證管理員，請再試一次".into())
            }
            None => Some("授權未完成（已拒絕或逾時），請再按一次登入".into()),
        };
        self.twitch_account_status = status;
        None
    }

    /// The session removed its tokens because Twitch rejected the refresh token.
    pub fn twitch_account_expired(&mut self) {
        self.logger.log("WARN", "Twitch sign-in expired");
        self.twitch_account_logged_in = false;
        self.twitch_account_name = None;
        self.twitch_account_status = Some("Twitch 登入已失效，請重新登入".into());
    }

    /// Removes both Twitch credentials and returns the account access token to revoke.
    pub fn logout_twitch<S: CredentialStore, T: HttpTransport>(
        &mut self,
        credentials: &dyn CredentialStore,
        account: &AccountSession<S, T>,
    ) -> Result<Option<SecretToken>, String> {
        self.twitch_login_flow.cancel();
        let signed_out = account.sign_out();
        if signed_out.is_ok() {
            self.twitch_account_logged_in = false;
            self.twitch_account_name = None;
            self.twitch_account_status = None;
        }
        // The web credentials are removed even if the account could not be.
        let platform = Platform::Twitch;
        self.handle_command(UiCommand::LogoutPlatform { platform }, credentials)?;
        signed_out.map_err(|e| e.to_string())
    }

    /// Applies Twitch's verdict on a token. `new_token` is a pasted token, stored only when Twitch
    /// accepts it; `None` means the stored token was checked. Returns whether a token was stored.
    pub fn finish_twitch_login(
        &mut self,
        credentials: &dyn CredentialStore,
        new_token: Option<&SecretToken>,
        result: Result<String, PlatformError>,
    ) -> bool {
        let mut stored = false;
        let status = match (result, new_token) {
            (Ok(login), None) => Some(format!("網頁權杖有效（{login}）")),
            (Ok(login), Some(token)) => match crate::auth::save_twitch_auth(credentials, token) {
                Ok(()) => {
                    stored = true;
                    self.twitch_web_logged_in = true;
                    self.logger.log("INFO", "verified and saved Twitch token");
                    Some(format!("網頁權杖有效（{login}）"))
                }
                Err(err) => {
                    self.logger.log("WARN", &err.to_string());
                    Some("權杖正確，但無法存入 Windows 認證管理員".into())
                }
            },
            (Err(PlatformError::AuthRequired), new_token) => {
                self.logger.log("WARN", "Twitch rejected the token");
                Some(if new_token.is_some() {
                    "Twitch 不接受這個權杖，尚未儲存。請確認複製的是 auth-token 的完整內容".into()
                } else {
                    "網頁權杖已失效，請到「進階」重新貼上".into()
                })
            }
            (Err(err), new_token) => {
                self.logger
                    .log("WARN", &format!("failed to check Twitch token: {err}"));
                new_token.map(|_| "無法向 Twitch 驗證，權杖尚未儲存。請稍後再試".into())
            }
        };
        self.twitch_login_status = status;
        stored
    }

    pub fn snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            channels: self.channels.clone(),
            active_channel: self.active_channel.clone(),
            playback_kind: self.playback.kind_name(),
            playback_phase: self.playback.phase_name(),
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
            twitch_logged_in: self.twitch_logged_in(),
            twitch_account_logged_in: self.twitch_account_logged_in,
            twitch_web_logged_in: self.twitch_web_logged_in,
            twitch_account_name: self.twitch_account_name.clone(),
            twitch_account_status: self.twitch_account_status.clone(),
            twitch_login_waiting: self.twitch_login_flow.waiting(),
            twitch_device_login: self.twitch_login_flow.login().map(|login| DeviceLoginView {
                user_code: login.user_code.clone(),
                verification_uri: login.verification_uri.clone(),
            }),
            twitch_login_status: self.twitch_login_status.clone(),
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

    /// Applies a state-only command and returns what the caller must do to the player.
    pub fn handle_command(
        &mut self,
        cmd: UiCommand,
        credentials: &dyn CredentialStore,
    ) -> Result<Effect, String> {
        let prev_active = self.active_channel.clone();
        let mut effect = Effect::None;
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
                effect = self.playback.select(&target);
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
                    effect = self.playback.select(&next);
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
            // Checked with Twitch first; `finish_twitch_login` stores it.
            UiCommand::SaveTwitchToken { .. } => {}
            UiCommand::ClearTwitchToken => {
                crate::auth::clear_twitch_auth(credentials).map_err(|e| e.to_string())?;
                self.twitch_web_logged_in = false;
                self.twitch_login_status = None;
                self.logger
                    .log("INFO", "cleared Twitch token from credential store");
            }
            // Both need the browser or a thread; `mvp.rs` handles them.
            UiCommand::LoginPlatform { .. } | UiCommand::ReopenTwitchLogin => {}
            UiCommand::CancelTwitchLogin => self.twitch_login_flow.cancel(),
            UiCommand::LogoutPlatform { platform } => match platform {
                Platform::Twitch => {
                    // The account tokens are removed by `logout_twitch`.
                    crate::auth::clear_twitch_auth(credentials).map_err(|e| e.to_string())?;
                    self.twitch_web_logged_in = false;
                    self.twitch_login_status = None;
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
                            return Ok(Effect::None);
                        }
                        combined
                    }
                };
                let parsed = crate::streamlink_config::parse_streamlink_config(&raw_text);
                if let Some(ref oauth) = parsed.twitch_oauth {
                    credentials
                        .set(crate::auth::KEY_TWITCH_OAUTH, oauth)
                        .map_err(|e| e.to_string())?;
                    self.twitch_web_logged_in = true;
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
            UiCommand::PlayVod { vod_id } => {
                effect = self.playback.play_vod(vod_id.trim());
            }
            UiCommand::FetchVods { .. }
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
        // Selections decide for themselves above; this covers channel list edits that moved
        // the active channel.
        if effect == Effect::None && self.active_channel != prev_active {
            effect = self.playback.follow_active(self.active_channel.as_ref());
        }
        Ok(effect)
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

    fn test_state(name: &str) -> AppState {
        let log_path =
            std::env::temp_dir().join(format!("rillcast-{name}-{}.log", std::process::id()));
        AppState::new(log_path, CodecPreference::AllowHevc)
    }

    fn run(state: &mut AppState, cmd: UiCommand) -> Effect {
        state
            .handle_command(cmd, &MemoryCredentialStore::default())
            .expect("command")
    }

    fn add(state: &mut AppState, platform: Platform, id: &str) -> Effect {
        let id = id.into();
        run(state, UiCommand::AddChannel { platform, id })
    }

    fn remove(state: &mut AppState, id: &str) -> Effect {
        let (platform, id) = (Platform::Twitch, id.into());
        run(state, UiCommand::RemoveChannel { platform, id })
    }

    fn select(state: &mut AppState, id: &str) -> Effect {
        let (platform, id) = (Platform::Twitch, id.into());
        run(state, UiCommand::SelectChannel { platform, id })
    }

    fn activate_live(id: &str) -> Effect {
        Effect::Activate(crate::playback::Activation {
            target: crate::playback::Target::Live(ChannelId::new(Platform::Twitch, id)),
            stop_player: true,
        })
    }

    #[test]
    fn removing_the_live_channel_moves_to_the_next_and_the_last_one_stops() {
        let mut state = test_state("remove-live");
        assert_eq!(add(&mut state, Platform::Twitch, "a"), activate_live("a"));
        assert_eq!(add(&mut state, Platform::Twitch, "b"), Effect::None);
        assert_eq!(remove(&mut state, "a"), activate_live("b"));
        assert_eq!(remove(&mut state, "b"), Effect::Stop);
        assert_eq!(state.active_channel, None);
        let snap = state.snapshot();
        assert_eq!((snap.playback_kind, snap.playback_phase), (None, None));
    }

    #[test]
    fn editing_the_channel_list_does_not_interrupt_a_vod() {
        let mut state = test_state("vod-edit");
        add(&mut state, Platform::Twitch, "a");
        let vod_id = " 123 ".into();
        run(&mut state, UiCommand::PlayVod { vod_id });
        assert_eq!(remove(&mut state, "a"), Effect::None);
        assert_eq!(add(&mut state, Platform::Twitch, "b"), Effect::None);
        assert_eq!(
            state.playback.target(),
            Some(&crate::playback::Target::Vod("123".into()))
        );
        let snap = state.snapshot();
        assert_eq!(
            (snap.playback_kind, snap.playback_phase),
            (Some("vod"), Some("resolving"))
        );
        // "b" is already the active channel, and selecting it still starts it live.
        assert_eq!(select(&mut state, "b"), activate_live("b"));
    }

    #[test]
    fn accepting_a_raid_activates_its_target() {
        let mut state = test_state("raid-activate");
        add(&mut state, Platform::Twitch, "a");
        state.apply_chat_event(ChatEvent::RaidNotice(RaidTarget {
            channel: ChannelId::new(Platform::Twitch, "b"),
            display_name: "B".into(),
        }));
        let effect = run(&mut state, UiCommand::AcceptManualRaid);
        assert_eq!(effect, activate_live("b"));
    }

    #[test]
    fn twitch_token_is_stored_only_after_twitch_accepts_it() {
        let mut state = test_state("token-check");
        let creds = MemoryCredentialStore::default();
        let stored = |creds: &MemoryCredentialStore| {
            creds
                .get(crate::auth::KEY_TWITCH_OAUTH)
                .unwrap()
                .map(|t| t.expose().to_string())
        };
        let (good, bad) = (SecretToken::new("good"), SecretToken::new("bad"));

        for err in [
            PlatformError::AuthRequired,
            PlatformError::Network("x".into()),
        ] {
            assert!(!state.finish_twitch_login(&creds, Some(&bad), Err(err)));
            assert!(!state.twitch_logged_in() && stored(&creds).is_none());
            assert!(state.twitch_login_status.is_some());
        }

        assert!(state.finish_twitch_login(&creds, Some(&good), Ok("me".into())));
        assert!(state.twitch_web_logged_in);
        assert_eq!(stored(&creds).as_deref(), Some("good"));
        assert!(state.twitch_login_status.as_deref().unwrap().contains("me"));

        // A rejected replacement or an expired session never deletes the stored token.
        state.finish_twitch_login(&creds, Some(&bad), Err(PlatformError::AuthRequired));
        state.finish_twitch_login(&creds, None, Err(PlatformError::AuthRequired));
        assert_eq!(stored(&creds).as_deref(), Some("good"));

        state
            .handle_command(UiCommand::ClearTwitchToken, &creds)
            .unwrap();
        assert!(state.twitch_login_status.is_none() && stored(&creds).is_none());
    }

    #[test]
    fn either_credential_counts_as_logged_in() {
        use crate::auth::KEY_TWITCH_OAUTH;
        use crate::twitch_account::KEY_TWITCH_ACCOUNT;
        let mut state = test_state("auth-combinations");
        for (web, account) in [(false, false), (true, false), (false, true), (true, true)] {
            let creds = MemoryCredentialStore::default();
            for (stored, key) in [(web, KEY_TWITCH_OAUTH), (account, KEY_TWITCH_ACCOUNT)] {
                if stored {
                    creds.set(key, &SecretToken::new("made\nup")).unwrap();
                }
            }
            state.sync_auth_status(&creds);
            let snap = state.snapshot();
            assert_eq!(snap.twitch_web_logged_in, web);
            assert_eq!(snap.twitch_account_logged_in, account);
            assert_eq!(snap.twitch_logged_in, web || account);
        }
    }

    #[test]
    fn logout_removes_both_twitch_credentials_and_clear_token_keeps_the_account() {
        use crate::auth::KEY_TWITCH_OAUTH;
        let (account, store, _) = crate::twitch_account::tests::session(Default::default());
        let mut state = test_state("twitch-logout");
        let web = SecretToken::new("web");
        store.set(KEY_TWITCH_OAUTH, &web).unwrap();
        state.sync_auth_status(&store);

        state
            .handle_command(UiCommand::ClearTwitchToken, &store)
            .unwrap();
        assert!(account.signed_in() && state.twitch_account_logged_in);
        assert!(!state.twitch_web_logged_in && store.get(KEY_TWITCH_OAUTH).unwrap().is_none());

        store.set(KEY_TWITCH_OAUTH, &web).unwrap();
        state.sync_auth_status(&store);
        let revoke = state.logout_twitch(&store, &account).unwrap();
        assert_eq!(revoke, Some(SecretToken::new("old-access")));
        assert!(!account.signed_in() && !state.twitch_logged_in());
        assert!(store.get(KEY_TWITCH_OAUTH).unwrap().is_none());
    }

    #[test]
    fn a_cancelled_or_superseded_login_does_not_sign_in() {
        use crate::twitch_account::tests::{session, tokens};
        let (account, store, _) = session(Default::default());
        account.sign_out().unwrap();
        let mut state = test_state("late-login");

        let (old, _) = state.twitch_login_flow.begin();
        let (current, _) = state.twitch_login_flow.begin();
        let late = Some(tokens("late"));
        assert_eq!(state.finish_device_login(&account, old, late.clone()), late);
        state
            .handle_command(UiCommand::CancelTwitchLogin, &store)
            .unwrap();
        assert_eq!(
            state.finish_device_login(&account, current, late.clone()),
            late
        );
        let (pending, _) = state.twitch_login_flow.begin();
        state.logout_twitch(&store, &account).unwrap();
        assert!(state.finish_device_login(&account, pending, late).is_some());
        assert!(!account.signed_in() && !state.twitch_logged_in());

        let (wanted, _) = state.twitch_login_flow.begin();
        assert_eq!(
            state.finish_device_login(&account, wanted, Some(tokens("good"))),
            None
        );
        assert!(account.signed_in() && state.twitch_account_logged_in);
    }

    #[test]
    fn mixed_case_twitch_ids_from_add_channel_make_one_entry() {
        let mut state = test_state("case-add");
        add(&mut state, Platform::Twitch, "Shroud");
        add(&mut state, Platform::Twitch, "shroud");
        assert_eq!(state.channels.len(), 1);
        assert_eq!(state.channels[0].channel.id, "shroud");
        assert_eq!(state.channels[0].display_name, "Shroud");
        assert_eq!(select(&mut state, "SHROUD"), Effect::None);
        add(&mut state, Platform::YouTube, "AbC_dEf");
        assert_eq!(state.channels[1].channel.id, "AbC_dEf");
    }

    #[test]
    fn saved_preferences_are_normalised_and_deduplicated() {
        let mut state = test_state("case-prefs");
        let prefs: UserPreferences = serde_json::from_value(serde_json::json!({
            "saved_channels": [
                {"platform": "twitch", "id": "Shroud"},
                {"platform": "twitch", "id": "shroud"},
                {"platform": "youtube", "id": "AbC"},
                {"platform": "youtube", "id": "abc"},
            ],
            "notify_channels": ["twitch:Shroud"],
            "default_live_channel": "twitch:Shroud",
        }))
        .expect("preferences");
        state.apply_preferences(prefs);

        let ids: Vec<_> = state
            .channels
            .iter()
            .map(|c| c.channel.id.as_str())
            .collect();
        assert_eq!(ids, ["shroud", "AbC", "abc"]);
        assert_eq!(state.preferences.saved_channels.len(), 3);
        assert_eq!(state.preferences.saved_channels[0].id, "shroud");
        let channel = &state.channels[0].channel;
        assert!(state.should_notify(channel));
        assert_eq!(
            state.preferences.default_live_channel,
            Some(crate::settings::channel_key(channel))
        );
    }
}
