//! G0-only libmpv implementation of the shared playback contract.
use libmpv2::{
    Format, Mpv,
    events::{Event, PropertyData},
    mpv_end_file_reason,
};
use rillcast_core::{Diagnostics, PlaybackBackend, PlaybackEvent, Quality, Source};
use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    InvalidInput,
    PlayerFailure,
    Loading,
}
impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // libmpv errors may contain URLs; report a fixed message.
        f.write_str(match self {
            Self::InvalidInput => "invalid player input",
            Self::PlayerFailure => "libmpv operation failed",
            Self::Loading => "a source is already loading",
        })
    }
}
impl Error for BackendError {}

pub struct MpvBackend {
    // The client must be dropped before the player context.
    events: Mpv,
    player: Mpv,
    state: LoadState,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoadState {
    Idle,
    AwaitingStart,
    Loading,
    Ready,
}
impl LoadState {
    fn handle(&mut self, event: Event<'_>) -> Option<PlaybackEvent> {
        match event {
            Event::StartFile if *self == Self::AwaitingStart => *self = Self::Loading,
            Event::FileLoaded if *self == Self::Loading => {
                *self = Self::Ready;
                return Some(PlaybackEvent::Ready);
            }
            Event::PropertyChange {
                name: "pause",
                change: PropertyData::Flag(paused),
                ..
            } if *self == Self::Ready => {
                return Some(if paused {
                    PlaybackEvent::Paused
                } else {
                    PlaybackEvent::Playing
                });
            }
            Event::EndFile(reason) if matches!(*self, Self::Loading | Self::Ready) => {
                *self = if reason == mpv_end_file_reason::Redirect {
                    Self::AwaitingStart
                } else {
                    Self::Idle
                };
                if reason == mpv_end_file_reason::Eof {
                    return Some(PlaybackEvent::Ended);
                }
                if reason == mpv_end_file_reason::Error {
                    return Some(PlaybackEvent::Error("playback failed".into()));
                }
            }
            Event::QueueOverflow => {
                return Some(PlaybackEvent::Error("player event failed".into()));
            }
            _ => (),
        }
        None
    }
}
impl MpvBackend {
    pub fn new(player: Mpv) -> Result<Self, BackendError> {
        let events = player
            .create_client(None)
            .map_err(|_| BackendError::PlayerFailure)?;
        events
            .observe_property("pause", Format::Flag, 1)
            .map_err(|_| BackendError::PlayerFailure)?;
        Ok(Self {
            events,
            player,
            state: LoadState::Idle,
        })
    }

    /// Experimental observation for comparing decoded local fixtures.
    pub fn video_dimensions(&self) -> Option<(u32, u32)> {
        if self.state != LoadState::Ready {
            return None;
        }
        let width = self.player.get_property::<i64>("video-params/w").ok()?;
        let height = self.player.get_property::<i64>("video-params/h").ok()?;
        let width = u32::try_from(width).ok().filter(|&v| v > 0)?;
        let height = u32::try_from(height).ok().filter(|&v| v > 0)?;
        Some((width, height))
    }
}

fn volume_percent(volume: f32) -> Result<f64, BackendError> {
    if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
        return Err(BackendError::InvalidInput);
    }
    Ok(f64::from(volume) * 100.0)
}

impl PlaybackBackend for MpvBackend {
    type Error = BackendError;
    fn load(&mut self, source: Source) -> Result<(), Self::Error> {
        if source.url.is_empty() || source.url.len() > 8192 || source.url.contains('\0') {
            return Err(BackendError::InvalidInput);
        }
        if matches!(self.state, LoadState::AwaitingStart | LoadState::Loading) {
            return Err(BackendError::Loading);
        }
        self.player
            .set_property("pause", true)
            .map_err(|_| BackendError::PlayerFailure)?;
        self.player
            .command("loadfile", &[&source.url, "replace"])
            .map_err(|_| BackendError::PlayerFailure)?;
        self.state = LoadState::AwaitingStart;
        Ok(())
    }
    fn play(&mut self) -> Result<(), Self::Error> {
        self.player
            .set_property("pause", false)
            .map_err(|_| BackendError::PlayerFailure)
    }
    fn pause(&mut self) -> Result<(), Self::Error> {
        self.player
            .set_property("pause", true)
            .map_err(|_| BackendError::PlayerFailure)
    }
    fn set_volume(&mut self, volume: f32) -> Result<(), Self::Error> {
        self.player
            .set_property("volume", volume_percent(volume)?)
            .map_err(|_| BackendError::PlayerFailure)
    }
    fn qualities(&self) -> Result<Vec<Quality>, Self::Error> {
        if self.state != LoadState::Ready {
            return Ok(Vec::new());
        }
        let count = self
            .player
            .get_property::<i64>("track-list/count")
            .map_err(|_| BackendError::PlayerFailure)?;
        if !(0..=128).contains(&count) {
            return Err(BackendError::PlayerFailure);
        }
        let mut tracks = Vec::new();
        for index in 0..count {
            let kind = self
                .player
                .get_property::<String>(&format!("track-list/{index}/type"))
                .map_err(|_| BackendError::PlayerFailure)?;
            if kind == "video" {
                let id = self
                    .player
                    .get_property::<i64>(&format!("track-list/{index}/id"))
                    .map_err(|_| BackendError::PlayerFailure)?;
                if id > 0 {
                    tracks.push(Quality {
                        id: id.to_string(),
                        label: format!("Video track {id}"),
                    });
                }
            }
        }
        Ok(tracks)
    }
    fn select_quality(&mut self, id: Option<&str>) -> Result<(), Self::Error> {
        match id {
            None => self
                .player
                .set_property("vid", "auto")
                .map_err(|_| BackendError::PlayerFailure),
            Some(value) => {
                let id: i64 = value.parse().map_err(|_| BackendError::InvalidInput)?;
                if id <= 0 || !self.qualities()?.iter().any(|track| track.id == value) {
                    return Err(BackendError::InvalidInput);
                }
                self.player
                    .set_property("vid", id)
                    .map_err(|_| BackendError::PlayerFailure)
            }
        }
    }
    fn poll_event(&mut self) -> Option<PlaybackEvent> {
        // Bound processing of unrecognised events; callers may poll again.
        for _ in 0..64 {
            let event = self.events.wait_event(0.0)?;
            let mapped = match event {
                Ok(event) => self.state.handle(event),
                Err(_) => Some(PlaybackEvent::Error("player event failed".into())),
            };
            if mapped.is_some() {
                return mapped;
            }
        }
        None
    }
    fn diagnostics(&self) -> Diagnostics {
        let nonnegative = |name: &str| {
            self.player
                .get_property::<f64>(name)
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        Diagnostics {
            // libmpv's internal A/V estimate is not physical loopback measurement.
            av_offset_ms: self
                .player
                .get_property::<f64>("avsync")
                .ok()
                .filter(|n| n.is_finite())
                .map(|seconds| seconds * 1000.0),
            buffered_seconds: nonnegative("demuxer-cache-duration"),
            dropped_frames: self
                .player
                .get_property::<i64>("frame-drop-count")
                .ok()
                .and_then(|n| u64::try_from(n).ok()),
            position_seconds: nonnegative("time-pos"),
            presented_frames: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_ignores_old_completion_until_next_start() {
        let mut state = LoadState::AwaitingStart;
        assert_eq!(state.handle(Event::EndFile(mpv_end_file_reason::Eof)), None);
        assert_eq!(state.handle(Event::FileLoaded), None);
        assert_eq!(state.handle(Event::StartFile), None);
        assert_eq!(state.handle(Event::FileLoaded), Some(PlaybackEvent::Ready));
        assert_eq!(
            state.handle(Event::EndFile(mpv_end_file_reason::Eof)),
            Some(PlaybackEvent::Ended)
        );
        assert_eq!(state, LoadState::Idle);
    }
    #[test]
    fn normalized_volume_rejects_invalid_input() {
        assert_eq!(volume_percent(0.0), Ok(0.0));
        assert_eq!(volume_percent(1.0), Ok(100.0));
        assert_eq!(volume_percent(-0.1), Err(BackendError::InvalidInput));
        assert_eq!(volume_percent(f32::NAN), Err(BackendError::InvalidInput));
    }
    #[test]
    fn errors_do_not_include_source_urls() {
        assert_eq!(
            format!("{:?}", BackendError::PlayerFailure),
            "PlayerFailure"
        );
        assert!(!format!("{}", BackendError::PlayerFailure).contains("token"));
    }
}
