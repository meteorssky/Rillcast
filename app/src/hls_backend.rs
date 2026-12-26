//! Experimental asynchronous hls.js bridge behind the playback contract.
use rillcast_core::{Diagnostics, PlaybackBackend, PlaybackEvent, Quality, Source};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;

/// Transports a serialized command to the player without logging it.
pub trait Transport {
    type Error: Error;
    fn send(&mut self, command: &str) -> Result<(), Self::Error>;
}

pub enum BridgeError<E> {
    Transport(E),
    InvalidInput,
    InvalidMessage,
}
impl<E: Error> fmt::Debug for BridgeError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl<E: Error> fmt::Display for BridgeError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Underlying transport errors may contain source URLs; never print them here.
        f.write_str(match self {
            Self::Transport(_) => "player transport failed",
            Self::InvalidInput => "invalid player input",
            Self::InvalidMessage => "invalid player message",
        })
    }
}
impl<E: Error + 'static> Error for BridgeError<E> {}

pub struct HlsBackend<T: Transport> {
    transport: T,
    qualities: Vec<Quality>,
    active_quality: Option<String>,
    diagnostics: Diagnostics,
    events: VecDeque<PlaybackEvent>,
}

impl<T: Transport> HlsBackend<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            qualities: Vec::new(),
            active_quality: None,
            diagnostics: Diagnostics::default(),
            events: VecDeque::new(),
        }
    }
    /// Last quality confirmed by hls.js; absent until a switch event arrives.
    pub fn active_quality(&self) -> Option<&str> {
        self.active_quality.as_deref()
    }
    fn send(&mut self, value: Value) -> Result<(), BridgeError<T::Error>> {
        self.transport
            .send(&value.to_string())
            .map_err(BridgeError::Transport)
    }
    /// Consume one player event. Unknown event types are deliberately ignored.
    pub fn receive(&mut self, message: &str) -> Result<(), BridgeError<T::Error>> {
        if message.len() > 65_536 {
            return Err(BridgeError::InvalidMessage);
        }
        let value: Value =
            serde_json::from_str(message).map_err(|_| BridgeError::InvalidMessage)?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or(BridgeError::InvalidMessage)?;
        let event = match kind {
            "ready" => Some(PlaybackEvent::Ready),
            "playing" => Some(PlaybackEvent::Playing),
            "paused" => Some(PlaybackEvent::Paused),
            "ended" => Some(PlaybackEvent::Ended),
            "error" => Some(PlaybackEvent::Error("playback failed".into())),
            "quality_active" => {
                let id = value
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit())
                    })
                    .ok_or(BridgeError::InvalidMessage)?;
                self.active_quality = Some(id.into());
                None
            }
            "qualities" => {
                let items = value
                    .get("items")
                    .and_then(Value::as_array)
                    .ok_or(BridgeError::InvalidMessage)?;
                if items.len() > 128 {
                    return Err(BridgeError::InvalidMessage);
                }
                let mut qualities = Vec::with_capacity(items.len());
                for item in items {
                    let id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty() && s.len() <= 32)
                        .ok_or(BridgeError::InvalidMessage)?;
                    let label = item
                        .get("label")
                        .and_then(Value::as_str)
                        .filter(|s| s.len() <= 128)
                        .ok_or(BridgeError::InvalidMessage)?;
                    qualities.push(Quality {
                        id: id.into(),
                        label: label.into(),
                    });
                }
                self.qualities = qualities;
                None
            }
            "diagnostics" => {
                let number = |name: &str| {
                    value
                        .get(name)
                        .and_then(Value::as_f64)
                        .filter(|n| n.is_finite() && *n >= 0.0)
                };
                self.diagnostics.buffered_seconds = number("buffered_seconds");
                self.diagnostics.dropped_frames =
                    value.get("dropped_frames").and_then(Value::as_u64);
                self.diagnostics.position_seconds = number("position_seconds");
                self.diagnostics.presented_frames =
                    value.get("presented_frames").and_then(Value::as_u64);
                None
            }
            _ => None,
        };
        if let Some(event) = event {
            if self.events.len() == 128 {
                self.events.pop_front();
            }
            self.events.push_back(event);
        }
        Ok(())
    }
}

impl<T: Transport> PlaybackBackend for HlsBackend<T>
where
    T::Error: 'static,
{
    type Error = BridgeError<T::Error>;
    fn load(&mut self, source: Source) -> Result<(), Self::Error> {
        if source.url.is_empty() || source.url.len() > 8192 {
            return Err(BridgeError::InvalidInput);
        }
        self.send(json!({"action":"load", "url":source.url}))?;
        self.qualities.clear();
        self.active_quality = None;
        self.diagnostics = Diagnostics::default();
        self.events.clear();
        Ok(())
    }
    fn play(&mut self) -> Result<(), Self::Error> {
        self.send(json!({"action":"play"}))
    }
    fn pause(&mut self) -> Result<(), Self::Error> {
        self.send(json!({"action":"pause"}))
    }
    fn set_volume(&mut self, volume: f32) -> Result<(), Self::Error> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(BridgeError::InvalidInput);
        }
        self.send(json!({"action":"volume", "value":volume}))
    }
    fn qualities(&self) -> Result<Vec<Quality>, Self::Error> {
        Ok(self.qualities.clone())
    }
    fn select_quality(&mut self, id: Option<&str>) -> Result<(), Self::Error> {
        if id.is_some_and(|s| {
            s.is_empty() || s.len() > 32 || !self.qualities.iter().any(|q| q.id == s)
        }) {
            return Err(BridgeError::InvalidInput);
        }
        self.send(json!({"action":"quality", "id":id}))
    }
    fn poll_event(&mut self) -> Option<PlaybackEvent> {
        self.events.pop_front()
    }
    fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;
    #[derive(Default)]
    struct MockTransport {
        sent: Vec<String>,
    }
    impl Transport for MockTransport {
        type Error = Infallible;
        fn send(&mut self, command: &str) -> Result<(), Self::Error> {
            self.sent.push(command.into());
            Ok(())
        }
    }
    #[derive(Debug)]
    struct SensitiveError;
    impl fmt::Display for SensitiveError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("https://example.invalid/?token=secret")
        }
    }
    impl Error for SensitiveError {}
    struct FailingTransport;
    impl Transport for FailingTransport {
        type Error = SensitiveError;
        fn send(&mut self, _: &str) -> Result<(), Self::Error> {
            Err(SensitiveError)
        }
    }

    #[test]
    fn transport_errors_do_not_expose_source_in_display_or_debug() {
        let mut backend = HlsBackend::new(FailingTransport);
        let error = backend.play().err();
        assert!(error.is_some());
        if let Some(error) = error {
            assert!(!format!("{error}").contains("secret"));
            assert!(!format!("{error:?}").contains("secret"));
        }
    }
    #[test]
    fn commands_are_json_and_input_is_validated() -> Result<(), Box<dyn Error>> {
        let mut backend = HlsBackend::new(MockTransport::default());
        let url = "https://example.invalid/live?token=\";evil()";
        backend.load(Source { url: url.into() })?;
        let command: Value = serde_json::from_str(&backend.transport.sent[0])?;
        assert_eq!(command["url"], url);
        assert!(backend.set_volume(f32::NAN).is_err());
        assert!(backend.set_volume(1.1).is_err());
        assert!(backend.select_quality(Some("unlisted")).is_err());
        backend.receive(r#"{"type":"qualities","items":[{"id":"0","label":"720p"}]}"#)?;
        backend.receive(r#"{"type":"quality_active","id":"0"}"#)?;
        assert_eq!(backend.active_quality(), Some("0"));
        assert!(
            backend
                .receive(r#"{"type":"quality_active","id":"invalid"}"#)
                .is_err()
        );
        assert_eq!(backend.active_quality(), Some("0"));
        backend.select_quality(Some("0"))?;
        backend.select_quality(None)?;
        assert_eq!(backend.qualities()?[0].label, "720p");
        assert!(
            backend
                .receive(r#"{"type":"qualities","items":[{"id":7}]}"#)
                .is_err()
        );
        assert_eq!(backend.qualities()?[0].label, "720p");
        backend.load(Source {
            url: "http://127.0.0.1:8765/index.m3u8".into(),
        })?;
        assert_eq!(backend.active_quality(), None);
        assert!(backend.qualities()?.is_empty());
        Ok(())
    }
    #[test]
    fn events_and_metrics_are_bounded_and_unknown_is_safe() -> Result<(), Box<dyn Error>> {
        let mut backend = HlsBackend::new(MockTransport::default());
        assert!(backend.receive("not json").is_err());
        assert!(backend.receive(&"x".repeat(65_537)).is_err());
        backend.receive(r#"{"type":"unknown"}"#)?;
        backend.receive(r#"{"type":"diagnostics","buffered_seconds":2.5,"dropped_frames":3,"position_seconds":4.0,"presented_frames":20}"#)?;
        assert_eq!(backend.diagnostics().presented_frames, Some(20));
        assert_eq!(backend.diagnostics().buffered_seconds, Some(2.5));
        for _ in 0..130 {
            backend.receive(r#"{"type":"playing"}"#)?;
        }
        assert_eq!(backend.events.len(), 128);
        assert_eq!(backend.poll_event(), Some(PlaybackEvent::Playing));
        backend.receive(r#"{"type":"error","message":"secret"}"#)?;
        assert_eq!(
            backend.events.back(),
            Some(&PlaybackEvent::Error("playback failed".into()))
        );
        Ok(())
    }
}
