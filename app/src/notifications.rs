use rillcast_core::platform::{ChannelId, ChannelState, StreamStatus};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LiveNotification {
    pub channel: ChannelId,
    pub display_name: String,
    pub title: String,
    pub viewer_count: Option<u64>,
}

/// Tracks channel live status and emits notifications only on transitions into `Live`.
#[derive(Debug, Default)]
pub struct LiveTracker {
    known_status: HashMap<ChannelId, StreamStatus>,
}

impl LiveTracker {
    pub fn detect_transitions(&mut self, updates: &[ChannelState]) -> Vec<LiveNotification> {
        let mut notifications = Vec::new();
        for ch in updates {
            let prev = self.known_status.get(&ch.channel).copied();
            if ch.status == StreamStatus::Live && prev != Some(StreamStatus::Live) {
                notifications.push(LiveNotification {
                    channel: ch.channel.clone(),
                    display_name: ch.display_name.clone(),
                    title: ch.title.clone(),
                    viewer_count: ch.viewer_count,
                });
            }
            if ch.status != StreamStatus::Unknown {
                self.known_status.insert(ch.channel.clone(), ch.status);
            }
        }
        notifications
    }
}

/// Builds the toast XML. The script is constant: channel names and stream titles are written by
/// other people, so they are passed as environment variables and inserted as DOM text nodes.
/// Never interpolate them here; PowerShell also accepts typographic quotes as delimiters.
#[cfg(windows)]
const TOAST_XML_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml('<toast><visual><binding template="ToastText02"><text id="1"></text><text id="2"></text></binding></visual></toast>')
$nodes = $xml.GetElementsByTagName('text')
$nodes.Item(0).AppendChild($xml.CreateTextNode([string]$env:RILLCAST_TOAST_TITLE)) | Out-Null
$nodes.Item(1).AppendChild($xml.CreateTextNode([string]$env:RILLCAST_TOAST_BODY)) | Out-Null
"#;

#[cfg(windows)]
const TOAST_SHOW_SCRIPT: &str = r#"
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe').Show($toast)
"#;

/// Prepares PowerShell to run the toast XML script followed by `tail`, a trusted constant.
#[cfg(windows)]
fn toast_command(title: &str, body: &str, tail: &'static str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // Control characters are invalid in XML, and NUL is invalid in environment variables.
    let clean = |s: &str| s.replace(char::is_control, " ");
    let mut command = std::process::Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command"])
        .arg(format!("{TOAST_XML_SCRIPT}{tail}"))
        .env("RILLCAST_TOAST_TITLE", clean(title))
        .env("RILLCAST_TOAST_BODY", clean(body))
        .creation_flags(CREATE_NO_WINDOW);
    command
}

/// Shows a non-blocking Windows desktop toast notification via PowerShell WinRT Toast API.
#[cfg(windows)]
pub fn send_windows_toast(title: &str, body: &str) {
    let mut command = toast_command(title, body, TOAST_SHOW_SCRIPT);
    std::thread::spawn(move || {
        let _ = command.output();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rillcast_core::platform::Platform;

    fn make_state(id: &str, status: StreamStatus) -> ChannelState {
        ChannelState {
            channel: ChannelId::new(Platform::Twitch, id),
            display_name: id.to_string(),
            title: "Live now".into(),
            status,
            viewer_count: Some(42),
            avatar_url: None,
            raid_target: None,
        }
    }

    #[test]
    fn notifies_on_transition_to_live_and_resets_after_offline() {
        let mut tracker = LiveTracker::default();
        let first = tracker.detect_transitions(&[make_state("shroud", StreamStatus::Live)]);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].display_name, "shroud");

        // Staying live does not re-notify.
        let second = tracker.detect_transitions(&[make_state("shroud", StreamStatus::Live)]);
        assert!(second.is_empty());

        // Going offline resets state; coming back live notifies again.
        let offline = tracker.detect_transitions(&[make_state("shroud", StreamStatus::Offline)]);
        assert!(offline.is_empty());
        let relived = tracker.detect_transitions(&[make_state("shroud", StreamStatus::Live)]);
        assert_eq!(relived.len(), 1);
    }

    /// Runs the real toast script up to (not including) showing it and checks that the text
    /// nodes hold exactly the given strings. Injected commands would change stdout.
    #[cfg(windows)]
    fn assert_toast_text_is_literal(title: &str, body: &str) {
        const PRINT_TEXT_AS_HEX: &str = r#"
foreach ($i in 0, 1) {
    [BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($nodes.Item($i).InnerText))
}
"#;
        let hex = |s: &str| {
            s.bytes()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join("-")
        };
        let output = toast_command(title, body, PRINT_TEXT_AS_HEX)
            .output()
            .expect("powershell runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            [hex(title), hex(body)],
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn toast_text_cannot_inject_powershell() {
        // PowerShell treats U+2018..U+201B as single quotes and U+201C..U+201E as double quotes.
        let breakouts: String = "'\u{2018}\u{2019}\u{201A}\u{201B}\"\u{201C}\u{201D}\u{201E}"
            .chars()
            .map(|quote| format!("{quote}); Write-Output INJECTED; "))
            .collect();
        assert_toast_text_is_literal(
            &format!("x</text></binding></visual></toast>{breakouts}#"),
            "$(Write-Output INJECTED) `n $env:PATH; Write-Output INJECTED",
        );
    }

    #[cfg(windows)]
    #[test]
    fn toast_text_keeps_xml_characters_and_cjk() {
        assert_toast_text_is_literal("A & B <Live> \"Test\"", "中文、日本語、한국어 &amp; 🎮");
    }

    #[cfg(windows)]
    #[test]
    fn toast_command_strips_control_characters() {
        let command = toast_command("a\0b\r\nc", "d\u{1b}e", "");
        let envs: Vec<_> = command
            .get_envs()
            .filter_map(|(_, value)| value?.to_str())
            .collect();
        assert_eq!(envs, ["d e", "a b  c"]);
    }

    /// Manual check: shows a real Windows toast with CJK text so the encoding can be verified
    /// by eye. Run with `cargo test -p rillcast-app sends_real_toast -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "shows a real desktop notification"]
    fn sends_real_toast_for_manual_encoding_check() {
        send_windows_toast(
            "Rillcast 測試通知",
            "編碼檢查：中文、日本語、한국어 是否正常",
        );
        std::thread::sleep(std::time::Duration::from_secs(6));
    }
}
