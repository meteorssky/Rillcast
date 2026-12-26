//! Playback contracts independent of any particular player or UI.

pub mod config;
pub mod credentials;
pub mod http;
pub mod platform;
pub mod reconnect;

/// A playable source. The URL may contain credentials and must not be logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    pub url: String,
}

/// A player-reported quality option, identified by an opaque backend ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quality {
    pub id: String,
    pub label: String,
}

/// Observable playback state changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaybackEvent {
    Ready,
    Playing,
    Paused,
    Ended,
    Error(String),
}

/// Optional metrics: absent values mean the backend cannot currently report them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Diagnostics {
    pub av_offset_ms: Option<f64>,
    pub buffered_seconds: Option<f64>,
    pub dropped_frames: Option<u64>,
    pub position_seconds: Option<f64>,
    /// Frames reported as presented by the backend; not an independent pixel measurement.
    pub presented_frames: Option<u64>,
}

/// Backend-neutral controls. Implementations must not log source URLs or secrets.
///
/// Volume is normalized to 0.0–1.0. `None` selects automatic quality.
/// Concrete WebView2/hls.js and libmpv behavior remains unverified until G0.
pub trait PlaybackBackend {
    type Error: std::error::Error;

    fn load(&mut self, source: Source) -> Result<(), Self::Error>;
    fn play(&mut self) -> Result<(), Self::Error>;
    fn pause(&mut self) -> Result<(), Self::Error>;
    fn set_volume(&mut self, volume: f32) -> Result<(), Self::Error>;
    fn qualities(&self) -> Result<Vec<Quality>, Self::Error>;
    fn select_quality(&mut self, id: Option<&str>) -> Result<(), Self::Error>;
    fn poll_event(&mut self) -> Option<PlaybackEvent>;
    fn diagnostics(&self) -> Diagnostics;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::convert::Infallible;

    #[derive(Default)]
    struct MockPlayer {
        source: Option<Source>,
        volume: f32,
        events: VecDeque<PlaybackEvent>,
    }

    impl PlaybackBackend for MockPlayer {
        type Error = Infallible;
        fn load(&mut self, source: Source) -> Result<(), Self::Error> {
            self.source = Some(source);
            self.events.push_back(PlaybackEvent::Ready);
            Ok(())
        }
        fn play(&mut self) -> Result<(), Self::Error> {
            self.events.push_back(PlaybackEvent::Playing);
            Ok(())
        }
        fn pause(&mut self) -> Result<(), Self::Error> {
            self.events.push_back(PlaybackEvent::Paused);
            Ok(())
        }
        fn set_volume(&mut self, volume: f32) -> Result<(), Self::Error> {
            self.volume = volume;
            Ok(())
        }
        fn qualities(&self) -> Result<Vec<Quality>, Self::Error> {
            Ok(vec![])
        }
        fn select_quality(&mut self, _id: Option<&str>) -> Result<(), Self::Error> {
            Ok(())
        }
        fn poll_event(&mut self) -> Option<PlaybackEvent> {
            self.events.pop_front()
        }
        fn diagnostics(&self) -> Diagnostics {
            Diagnostics::default()
        }
    }

    #[test]
    fn mock_exercises_backend_contract() -> Result<(), Infallible> {
        let mut player = MockPlayer::default();
        player.load(Source {
            url: "https://example.invalid/live.m3u8".into(),
        })?;
        player.set_volume(0.5)?;
        player.play()?;
        player.pause()?;
        assert_eq!(player.volume, 0.5);
        assert_eq!(player.poll_event(), Some(PlaybackEvent::Ready));
        assert_eq!(player.poll_event(), Some(PlaybackEvent::Playing));
        assert_eq!(player.poll_event(), Some(PlaybackEvent::Paused));
        assert_eq!(player.poll_event(), None);
        assert_eq!(player.diagnostics(), Diagnostics::default());
        Ok(())
    }
}
