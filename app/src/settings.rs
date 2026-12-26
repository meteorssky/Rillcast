//! First-run capability settings and persistent user preferences.
use rillcast_core::platform::{ChannelId, Platform};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UserPreferences {
    pub default_quality: Option<String>,
    pub low_latency_mode: bool,
    pub default_volume: u8,
    pub start_muted: bool,
    pub codec_policy: String,
    pub ad_boundary_strategy: String,
    /// `"auto"` (decide from the detected environment), `"on"` or `"off"`: lower the
    /// automatic quality ceiling when the player keeps dropping frames.
    pub drop_guard: String,
    pub notifications_enabled: bool,
    pub windows_toast_enabled: bool,
    pub in_app_toast_enabled: bool,
    pub poll_interval_secs: u64,
    pub show_sidebar_by_default: bool,
    pub show_chat_by_default: bool,
    pub chat_font_size: u8,
    pub chat_max_messages: u16,
    pub show_diag_hud_by_default: bool,
    pub auto_claim_channel_points: bool,
    pub saved_channels: Vec<ChannelId>,
    pub notify_channels: Vec<String>,
    pub default_live_channel: Option<String>,
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            default_quality: None,
            low_latency_mode: true,
            default_volume: 100,
            start_muted: false,
            codec_policy: "auto".to_string(),
            ad_boundary_strategy: "keep_playing".to_string(),
            drop_guard: "auto".to_string(),
            notifications_enabled: true,
            windows_toast_enabled: true,
            in_app_toast_enabled: true,
            poll_interval_secs: 60,
            show_sidebar_by_default: true,
            show_chat_by_default: true,
            chat_font_size: 13,
            chat_max_messages: 300,
            show_diag_hud_by_default: false,
            auto_claim_channel_points: true,
            saved_channels: Vec::new(),
            notify_channels: Vec::new(),
            default_live_channel: None,
        }
    }
}

impl UserPreferences {
    pub fn normalized(mut self) -> Self {
        self.default_volume = self.default_volume.min(100);
        self.poll_interval_secs = self.poll_interval_secs.clamp(15, 600);
        self.chat_font_size = self.chat_font_size.clamp(11, 20);
        self.chat_max_messages = self.chat_max_messages.clamp(50, 1000);
        if !matches!(
            self.codec_policy.as_str(),
            "auto" | "allow_hevc" | "force_avc"
        ) {
            self.codec_policy = "auto".to_string();
        }
        if !matches!(
            self.ad_boundary_strategy.as_str(),
            "keep_playing" | "rebuild_pipeline" | "switch_prewarmed"
        ) {
            self.ad_boundary_strategy = "keep_playing".to_string();
        }
        if !matches!(self.drop_guard.as_str(), "auto" | "on" | "off") {
            self.drop_guard = "auto".to_string();
        }
        let mut normalized_notify = Vec::new();
        for raw in &self.notify_channels {
            if let Some(ch) = parse_channel_key(raw) {
                let key = channel_key(&ch);
                if !normalized_notify.contains(&key) {
                    normalized_notify.push(key);
                }
            }
        }
        self.notify_channels = normalized_notify;
        self.default_live_channel = self
            .default_live_channel
            .as_deref()
            .and_then(parse_channel_key)
            .map(|ch| channel_key(&ch));
        self
    }
}

pub fn channel_key(ch: &ChannelId) -> String {
    let prefix = match ch.platform {
        Platform::Twitch => "twitch",
        Platform::YouTube => "youtube",
    };
    let id = match ch.platform {
        Platform::Twitch => ch.id.to_ascii_lowercase(),
        Platform::YouTube => ch.id.clone(),
    };
    format!("{prefix}:{id}")
}

pub fn parse_channel_key(raw: &str) -> Option<ChannelId> {
    let (plat, id) = raw.trim().split_once(':')?;
    let id_trimmed = id.trim();
    if id_trimmed.is_empty() {
        return None;
    }
    match plat.trim().to_ascii_lowercase().as_str() {
        "twitch" => Some(ChannelId::new(
            Platform::Twitch,
            id_trimmed.to_ascii_lowercase(),
        )),
        "youtube" => Some(ChannelId::new(Platform::YouTube, id_trimmed)),
        _ => None,
    }
}

pub fn load_preferences(path: &Path) -> io::Result<UserPreferences> {
    let Some(root) = read(path)? else {
        return Ok(UserPreferences::default());
    };
    let Some(prefs_val) = root.get("preferences") else {
        return Ok(UserPreferences::default());
    };
    let prefs: UserPreferences = serde_json::from_value(prefs_val.clone())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(prefs.normalized())
}

pub fn save_preferences(path: &Path, prefs: &UserPreferences) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
    })?;
    fs::create_dir_all(parent)?;

    let mut root = match read(path) {
        Ok(Some(serde_json::Value::Object(map))) => serde_json::Value::Object(map),
        _ => serde_json::json!({ "version": 1 }),
    };
    if let Some(obj) = root.as_object_mut() {
        obj.entry("version".to_string())
            .or_insert_with(|| serde_json::json!(1));
        obj.insert(
            "preferences".to_string(),
            serde_json::to_value(prefs.clone().normalized())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        );
    }

    let data = serde_json::to_vec_pretty(&root)?;
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".prefs-{}-{sequence}.tmp", std::process::id()));
    let temp_guard = TemporaryFile(temp_path.clone());
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(&data)?;
        file.sync_all()?;
    }
    fs::rename(&temp_guard.0, path)?;
    Ok(())
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TemporaryFile(PathBuf);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn read(path: &Path) -> io::Result<Option<serde_json::Value>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn save_new(path: &Path, capabilities: serde_json::Value) -> io::Result<bool> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
    })?;
    fs::create_dir_all(parent)?;
    let data = serde_json::to_vec_pretty(
        &serde_json::json!({"version": 1, "capabilities": capabilities}),
    )?;
    publish_new(path, |file| {
        file.write_all(&data)?;
        file.sync_all()
    })
}

fn publish_new(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<bool> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "settings path has no parent")
    })?;
    let (temporary, mut file) = (0..32)
        .find_map(|_| {
            let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let temp_path = parent.join(format!(".settings-{}-{sequence}.tmp", std::process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
            {
                Ok(file) => Some(Ok((TemporaryFile(temp_path), file))),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                Err(error) => Some(Err(error)),
            }
        })
        .unwrap_or_else(|| {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "cannot allocate temporary settings file",
            ))
        })?;
    write(&mut file)?;
    drop(file);
    match fs::hard_link(&temporary.0, path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_run_saves_and_existing_settings_are_never_replaced() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "rillcast-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        let path = root.join("settings.json");
        assert!(read(&path)?.is_none());
        assert!(save_new(&path, serde_json::json!({"result": "first"}))?);
        assert!(!save_new(&path, serde_json::json!({"result": "second"}))?);
        assert_eq!(
            read(&path)?,
            Some(serde_json::json!({"version": 1, "capabilities": {"result": "first"}}))
        );
        fs::write(&path, b"invalid json")?;
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!save_new(&path, serde_json::json!({}))?);
        let failed = root.join("failed.json");
        let error = publish_new(&failed, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("simulated interrupted write"))
        });
        assert!(error.is_err());
        assert!(!failed.exists());
        let concurrent = root.join("concurrent.json");
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|i| {
                    let target = &concurrent;
                    scope.spawn(move || save_new(target, serde_json::json!({"writer": i})))
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<io::Result<Vec<_>>>()
        })?;
        assert_eq!(results.iter().filter(|&&created| created).count(), 1);
        assert!(read(&concurrent)?.unwrap()["capabilities"]["writer"].is_number());
        assert_eq!(fs::read_dir(&root)?.count(), 2);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn preferences_roundtrip_preserves_capabilities_and_normalizes() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "rillcast-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        let path = root.join("settings.json");
        assert!(save_new(
            &path,
            serde_json::json!({"hevc": {"supported": true}})
        )?);

        let prefs = UserPreferences {
            default_volume: 250,
            poll_interval_secs: 5,
            chat_font_size: 40,
            default_quality: Some("1080p60".into()),
            ..UserPreferences::default()
        };
        save_preferences(&path, &prefs)?;

        let raw = read(&path)?.unwrap();
        assert_eq!(raw["capabilities"]["hevc"]["supported"], true);
        let loaded = load_preferences(&path)?;
        assert_eq!(loaded.default_volume, 100);
        assert_eq!(loaded.poll_interval_secs, 15);
        assert_eq!(loaded.chat_font_size, 20);
        assert_eq!(loaded.default_quality.as_deref(), Some("1080p60"));
        assert_eq!(loaded.drop_guard, "auto");

        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn drop_guard_defaults_to_auto_and_rejects_unknown_values() {
        assert_eq!(UserPreferences::default().drop_guard, "auto");
        for ok in ["auto", "on", "off"] {
            let prefs = UserPreferences {
                drop_guard: ok.to_string(),
                ..UserPreferences::default()
            };
            assert_eq!(prefs.normalized().drop_guard, ok);
        }
        let bad = UserPreferences {
            drop_guard: "maybe".to_string(),
            ..UserPreferences::default()
        };
        assert_eq!(bad.normalized().drop_guard, "auto");
        // Settings files written before this field existed still load.
        let old: UserPreferences = serde_json::from_str("{\"default_volume\": 50}").unwrap();
        assert_eq!(old.drop_guard, "auto");
    }
}
