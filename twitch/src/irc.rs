//! Twitch IRC over WebSocket (`wss://`) parser and connection state (P3).
//!
//! Tolerates unknown IRC commands, tags, and `USERNOTICE` `msg-id` values without panicking.
//! `msg-id=raid` announces an incoming raid on the joined channel, so it is an ordinary system
//! message and never a `ChatEvent::RaidNotice`.
//! Live WebSocket transport is unverified against Twitch IRC until L3 integration.

use rillcast_core::config::TwitchRemoteConfig;
use rillcast_core::platform::{
    ChatConnection, ChatEvent, ChatFragment, ChatMessage, PlatformError,
};
use rillcast_core::reconnect::BackoffPolicy;
use std::collections::{BTreeMap, VecDeque};

/// Parses a single IRCv3 line into normalized `ChatEvent`s.
///
/// Unknown commands and unknown `USERNOTICE` types become `ChatEvent::Unknown`
/// rather than failing or panicking.
pub fn parse_irc_line(raw: &str) -> Option<ChatEvent> {
    let line = raw.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return None;
    }

    let (tags, rest) = if let Some(after_at) = line.strip_prefix('@') {
        let (tag_str, remainder) = after_at.split_once(' ')?;
        (parse_tags(tag_str), remainder.trim_start())
    } else {
        (BTreeMap::new(), line)
    };

    let (prefix, rest) = if let Some(after_colon) = rest.strip_prefix(':') {
        match after_colon.split_once(' ') {
            Some((p, r)) => (Some(p), r.trim_start()),
            None => return None,
        }
    } else {
        (None, rest)
    };

    let (head, trailing) = match rest.split_once(" :") {
        Some((h, t)) => (h, Some(t)),
        None => (rest, None),
    };
    let mut parts = head.split_whitespace();
    let command = parts.next()?;

    match command {
        "PRIVMSG" => {
            let text = trailing.unwrap_or("");
            let author = tags
                .get("display-name")
                .filter(|s| !s.is_empty())
                .cloned()
                .or_else(|| prefix.and_then(|p| p.split('!').next()).map(str::to_string))
                .unwrap_or_else(|| "unknown".to_string());
            let id = tags.get("id").cloned().unwrap_or_default();
            let timestamp_ms = tags
                .get("tmi-sent-ts")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let badges = parse_badges(tags.get("badges").map(String::as_str).unwrap_or(""));
            let fragments =
                split_emote_fragments(text, tags.get("emotes").map(String::as_str).unwrap_or(""));
            Some(ChatEvent::Message(ChatMessage {
                id,
                author,
                badges,
                fragments,
                timestamp_ms,
                is_system: false,
            }))
        }
        "USERNOTICE" => {
            let msg_id = tags.get("msg-id").map(String::as_str).unwrap_or("");
            if let Some(sys_msg) = tags.get("system-msg").filter(|s| !s.is_empty()) {
                return Some(ChatEvent::Message(ChatMessage {
                    id: tags.get("id").cloned().unwrap_or_default(),
                    author: "Twitch".to_string(),
                    badges: Vec::new(),
                    fragments: vec![ChatFragment::Text {
                        text: sys_msg.clone(),
                    }],
                    timestamp_ms: tags
                        .get("tmi-sent-ts")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0),
                    is_system: true,
                }));
            }
            Some(ChatEvent::Unknown {
                kind: format!("USERNOTICE:{msg_id}"),
            })
        }
        "RECONNECT" => Some(ChatEvent::Disconnected {
            reason: "server requested reconnect".to_string(),
        }),
        "001" => Some(ChatEvent::Connected),
        _ => Some(ChatEvent::Unknown {
            kind: command.to_string(),
        }),
    }
}

fn parse_tags(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), unescape_tag_value(v));
        }
    }
    map
}

fn unescape_tag_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some(':') => out.push(';'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_badges(raw: &str) -> Vec<String> {
    raw.split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Splits `text` into text and Twitch emote fragments using `emotes` tag char indices.
pub fn split_emote_fragments(text: &str, emotes_tag: &str) -> Vec<ChatFragment> {
    if emotes_tag.is_empty() {
        return vec![ChatFragment::Text {
            text: text.to_string(),
        }];
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut spans: Vec<(usize, usize, String)> = Vec::new();
    for entry in emotes_tag.split('/') {
        let Some((id, ranges)) = entry.split_once(':') else {
            continue;
        };
        for range in ranges.split(',') {
            let Some((start_s, end_s)) = range.split_once('-') else {
                continue;
            };
            let (Ok(start), Ok(end)) = (start_s.parse::<usize>(), end_s.parse::<usize>()) else {
                continue;
            };
            if start <= end && end < chars.len() {
                spans.push((start, end, id.to_string()));
            }
        }
    }
    if spans.is_empty() {
        return vec![ChatFragment::Text {
            text: text.to_string(),
        }];
    }
    spans.sort_by_key(|s| s.0);

    let mut fragments = Vec::new();
    let mut cursor = 0_usize;
    for (start, end, id) in spans {
        if start < cursor {
            continue;
        }
        if start > cursor {
            let slice_start = chars[cursor].0;
            let slice_end = chars[start].0;
            fragments.push(ChatFragment::Text {
                text: text[slice_start..slice_end].to_string(),
            });
        }
        let byte_start = chars[start].0;
        let byte_end = chars[end].0 + chars[end].1.len_utf8();
        let name = text[byte_start..byte_end].to_string();
        fragments.push(ChatFragment::Emote {
            url: Some(format!(
                "https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/1.0"
            )),
            id,
            name,
        });
        cursor = end + 1;
    }
    if cursor < chars.len() {
        let slice_start = chars[cursor].0;
        fragments.push(ChatFragment::Text {
            text: text[slice_start..].to_string(),
        });
    }
    fragments
}

/// Anonymous read-only Twitch IRC connection with reconnect backoff state.
pub struct TwitchIrcClient {
    config: TwitchRemoteConfig,
    channel: Option<String>,
    backoff: BackoffPolicy,
    queued_events: VecDeque<ChatEvent>,
    connected: bool,
    #[cfg(windows)]
    socket: Option<rillcast_core::http::WinHttpWebSocket>,
}

impl TwitchIrcClient {
    pub fn new(config: TwitchRemoteConfig) -> Self {
        Self {
            config,
            channel: None,
            backoff: BackoffPolicy::default(),
            queued_events: VecDeque::new(),
            connected: false,
            #[cfg(windows)]
            socket: None,
        }
    }

    pub fn wss_url(&self) -> &str {
        &self.config.irc_wss_url
    }

    pub fn next_reconnect_delay(&mut self) -> std::time::Duration {
        self.backoff.next_delay()
    }

    /// Connects to Twitch IRC over WinHTTP WebSocket and joins the configured channel.
    #[cfg(windows)]
    pub fn connect_live(&mut self, channel_id: &str) -> Result<(), PlatformError> {
        self.connect(channel_id)?;
        let ws = rillcast_core::http::WinHttpWebSocket::connect(&self.config.irc_wss_url)?;
        ws.send_text("CAP REQ :twitch.tv/tags twitch.tv/commands\r\n")?;
        ws.send_text("PASS SCHMOOPIIE\r\n")?;
        ws.send_text("NICK justinfan12345\r\n")?;
        ws.send_text(&format!("JOIN #{}\r\n", channel_id.to_ascii_lowercase()))?;
        self.socket = Some(ws);
        Ok(())
    }

    /// Reads one WebSocket text frame from the live IRC socket and replies to `PING`.
    #[cfg(windows)]
    pub fn read_live_frame(&mut self) -> Result<bool, PlatformError> {
        let Some(ref ws) = self.socket else {
            return Ok(false);
        };
        let frame = match ws.receive_text() {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                self.connected = false;
                self.socket = None;
                self.queued_events.push_back(ChatEvent::Disconnected {
                    reason: "websocket closed".to_string(),
                });
                return Ok(false);
            }
            Err(PlatformError::Timeout) => return Ok(true),
            Err(err) => return Err(err),
        };
        for line in frame.lines() {
            if let Some(rest) = line.strip_prefix("PING ") {
                let _ = ws.send_text(&format!("PONG {rest}\r\n"));
            }
        }
        self.ingest_raw_lines(&frame);
        Ok(true)
    }

    /// Feeds raw IRC lines into the normalized event queue (used by transport & tests).
    pub fn ingest_raw_lines(&mut self, payload: &str) {
        for line in payload.lines() {
            if let Some(ev) = parse_irc_line(line) {
                if matches!(ev, ChatEvent::Connected) {
                    self.connected = true;
                    self.backoff.reset();
                } else if matches!(ev, ChatEvent::Disconnected { .. }) {
                    self.connected = false;
                }
                self.queued_events.push_back(ev);
            }
        }
    }
}

impl ChatConnection for TwitchIrcClient {
    fn connect(&mut self, channel_id: &str) -> Result<(), PlatformError> {
        if !crate::api::is_valid_channel_login(channel_id) {
            return Err(PlatformError::InvalidChannel);
        }
        self.channel = Some(channel_id.to_ascii_lowercase());
        self.connected = false;
        Ok(())
    }

    fn poll_events(&mut self) -> Result<Vec<ChatEvent>, PlatformError> {
        Ok(self.queued_events.drain(..).collect())
    }

    fn disconnect(&mut self) {
        self.connected = false;
        self.channel = None;
        self.queued_events.clear();
        #[cfg(windows)]
        {
            self.socket = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_privmsg_with_unicode_emotes_and_tolerates_unknown_events() {
        let line = "@badges=broadcaster/1;display-name=Alice;emotes=25:3-7;id=m1;tmi-sent-ts=1000 :alice!alice@alice.tmi.twitch.tv PRIVMSG #demo :hi Kappa !";
        let Some(ChatEvent::Message(msg)) = parse_irc_line(line) else {
            panic!("expected message");
        };
        assert_eq!(msg.author, "Alice");
        assert_eq!(msg.badges, vec!["broadcaster/1"]);
        assert_eq!(msg.fragments.len(), 3);
        assert!(
            matches!(&msg.fragments[1], ChatFragment::Emote { id, name, .. } if id == "25" && name == "Kappa")
        );

        let unknown = "@msg-id=watch_streak :tmi.twitch.tv USERNOTICE #demo";
        assert_eq!(
            parse_irc_line(unknown),
            Some(ChatEvent::Unknown {
                kind: "USERNOTICE:watch_streak".to_string()
            })
        );
    }

    #[test]
    fn incoming_raid_usernotice_is_a_system_message() {
        let line = r"@id=r1;msg-id=raid;msg-param-login=source_ch;msg-param-displayName=SourceCh;msg-param-viewerCount=15;system-msg=15\sraiders\sfrom\sSourceCh\shave\sjoined\\s!;tmi-sent-ts=2000 :tmi.twitch.tv USERNOTICE #demo";
        let Some(ChatEvent::Message(msg)) = parse_irc_line(line) else {
            panic!("expected system message");
        };
        assert!(msg.is_system);
        assert_eq!(msg.id, "r1");
        assert_eq!(msg.timestamp_ms, 2000);
        assert_eq!(
            msg.fragments,
            vec![ChatFragment::Text {
                text: r"15 raiders from SourceCh have joined\s!".to_string(),
            }]
        );
    }

    #[test]
    fn incoming_raid_without_system_msg_is_unknown() {
        for line in [
            "@msg-id=raid;msg-param-login=source_ch;msg-param-displayName=SourceCh :tmi.twitch.tv USERNOTICE #demo",
            "@msg-id=raid;system-msg= :tmi.twitch.tv USERNOTICE #demo",
        ] {
            assert_eq!(
                parse_irc_line(line),
                Some(ChatEvent::Unknown {
                    kind: "USERNOTICE:raid".to_string()
                })
            );
        }
    }
}
