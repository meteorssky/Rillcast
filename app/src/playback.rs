//! What the player should be showing (live / VOD / stopped) and how far it got.
//!
//! Every decision about starting, restarting or stopping playback is made here; `mvp.rs` only
//! performs the returned effects. Pure state: no threads, webview or network.

use crate::watchdog::{PlaybackWatchdog, RestartDecision};
use rillcast_core::platform::ChannelId;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Live(ChannelId),
    Vod(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Resolving,
    Playing,
    Offline,
    Failed,
}

/// Resolve and play `target`. `stop_player` is set when the target changed, so that the old
/// audio ends now; a restart of the same target leaves the player alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activation {
    pub target: Target,
    pub stop_player: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    Activate(Activation),
    /// Nothing is left to play: drop background work and stop the player.
    Stop,
}

/// Outcome of an automatic (watchdog-limited) restart request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    Ignored(&'static str),
    Throttled {
        wait_secs: u64,
        reason: &'static str,
    },
    Restart {
        activation: Activation,
        attempt_in_window: usize,
        max_in_window: usize,
    },
}

#[derive(Debug, Default)]
pub struct Playback {
    /// `None` means stopped. The phase is meaningless without a target.
    current: Option<(Target, Phase)>,
    /// Seconds into the VOD at which a restart should resume.
    resume_at: Option<f64>,
    /// Limits automatic restarts only; user requests never consult it.
    pub watchdog: PlaybackWatchdog,
}

impl Playback {
    pub fn target(&self) -> Option<&Target> {
        self.current.as_ref().map(|(target, _)| target)
    }

    pub fn phase(&self) -> Option<Phase> {
        self.current.as_ref().map(|(_, phase)| *phase)
    }

    pub fn is_vod(&self) -> bool {
        matches!(self.target(), Some(Target::Vod(_)))
    }

    pub fn kind_name(&self) -> Option<&'static str> {
        self.target().map(|target| match target {
            Target::Live(_) => "live",
            Target::Vod(_) => "vod",
        })
    }

    pub fn phase_name(&self) -> Option<&'static str> {
        self.phase().map(|phase| match phase {
            Phase::Resolving => "resolving",
            Phase::Playing => "playing",
            Phase::Offline => "offline",
            Phase::Failed => "failed",
        })
    }

    fn is_live_target(&self, channel: &ChannelId) -> bool {
        matches!(self.target(), Some(Target::Live(current)) if current == channel)
    }

    fn start(&mut self, target: Target) -> Activation {
        let stop_player = self.target() != Some(&target);
        if stop_player {
            self.resume_at = None;
            self.watchdog.reset();
        }
        self.current = Some((target.clone(), Phase::Resolving));
        Activation {
            target,
            stop_player,
        }
    }

    /// The user (or the default-channel auto-switch) asked for `channel` live.
    pub fn select(&mut self, channel: &ChannelId) -> Effect {
        if self.is_live_target(channel)
            && matches!(self.phase(), Some(Phase::Resolving | Phase::Playing))
        {
            return Effect::None;
        }
        Effect::Activate(self.start(Target::Live(channel.clone())))
    }

    pub fn play_vod(&mut self, vod_id: &str) -> Effect {
        self.resume_at = None;
        Effect::Activate(self.start(Target::Vod(vod_id.to_string())))
    }

    /// The active channel changed as a side effect of editing the channel list. A VOD is
    /// never interrupted by this.
    pub fn follow_active(&mut self, active: Option<&ChannelId>) -> Effect {
        match (self.target(), active) {
            (Some(Target::Vod(_)), _) | (None, None) => Effect::None,
            (_, Some(channel)) if self.is_live_target(channel) => Effect::None,
            (_, Some(channel)) => Effect::Activate(self.start(Target::Live(channel.clone()))),
            (Some(Target::Live(_)), None) => {
                self.current = None;
                self.watchdog.reset();
                Effect::Stop
            }
        }
    }

    /// A poll or chat event reported `channel` offline. Returns true when the caller must
    /// disconnect, which happens once: only for the live target while it is playing or failed
    /// (a failed restart leaves the old player and chat running). While resolving, the request
    /// in flight decides, as its answer may be newer than the report.
    pub fn channel_offline(&mut self, channel: &ChannelId) -> bool {
        let disconnect = self.is_live_target(channel)
            && matches!(self.phase(), Some(Phase::Playing | Phase::Failed));
        if disconnect {
            self.current = Some((Target::Live(channel.clone()), Phase::Offline));
        }
        disconnect
    }

    /// A poll reported `channel` live. Keyed on the phase rather than on an offline-to-live
    /// transition, so a throttled attempt is made again on a later poll.
    pub fn reported_live(&mut self, channel: &ChannelId, now: Instant) -> Retry {
        if !self.is_live_target(channel)
            || !matches!(self.phase(), Some(Phase::Offline | Phase::Failed))
        {
            return Retry::Ignored("nothing to recover");
        }
        self.retry(Target::Live(channel.clone()), now)
    }

    /// The player reported a stall or a fatal error at `position` seconds.
    /// `channel_offline` is the polled status of a live target.
    pub fn anomaly(&mut self, position: Option<f64>, channel_offline: bool, now: Instant) -> Retry {
        let Some((target, phase)) = self.current.clone() else {
            return Retry::Ignored("no playback target");
        };
        let vod = matches!(target, Target::Vod(_));
        if phase == Phase::Offline || (!vod && channel_offline) {
            return Retry::Ignored("target is offline");
        }
        // A player that has not started yet reports 0; keep the earlier position then.
        if vod && let Some(seconds) = position.filter(|p| p.is_finite() && *p > 0.0) {
            self.resume_at = Some(seconds);
        }
        self.retry(target, now)
    }

    fn retry(&mut self, target: Target, now: Instant) -> Retry {
        match self.watchdog.request_restart(now) {
            RestartDecision::Allow {
                attempt_in_window,
                max_in_window,
            } => Retry::Restart {
                activation: self.start(target),
                attempt_in_window,
                max_in_window,
            },
            RestartDecision::Throttled { wait_secs, reason } => {
                Retry::Throttled { wait_secs, reason }
            }
        }
    }

    /// The current target resolved; `accepted` is false when the proxy refused its URL.
    /// Returns where the player should start, for a restarted VOD.
    pub fn resolved(&mut self, accepted: bool) -> Option<f64> {
        let (_, phase) = self.current.as_mut()?;
        *phase = if accepted {
            Phase::Playing
        } else {
            Phase::Failed
        };
        self.resume_at.filter(|_| accepted)
    }

    /// The current target failed to resolve. Returns true when the player must stop; other
    /// errors leave it running so the watchdog path can keep retrying.
    pub fn failed(&mut self, offline: bool) -> bool {
        let Some((_, phase)) = self.current.as_mut() else {
            return false;
        };
        *phase = if offline {
            Phase::Offline
        } else {
            Phase::Failed
        };
        offline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rillcast_core::platform::Platform;
    use std::time::Duration;

    fn channel(id: &str) -> ChannelId {
        ChannelId::new(Platform::Twitch, id)
    }

    fn live(id: &str, stop_player: bool) -> Effect {
        Effect::Activate(Activation {
            target: Target::Live(channel(id)),
            stop_player,
        })
    }

    fn vod(id: &str, stop_player: bool) -> Effect {
        Effect::Activate(Activation {
            target: Target::Vod(id.into()),
            stop_player,
        })
    }

    fn restarts(retry: &Retry) -> Option<&Activation> {
        match retry {
            Retry::Restart { activation, .. } => Some(activation),
            _ => None,
        }
    }

    fn playing(id: &str) -> Playback {
        let mut playback = Playback::default();
        playback.select(&channel(id));
        playback.resolved(true);
        playback
    }

    #[test]
    fn target_changes_stop_the_player_and_same_target_restarts_do_not() {
        let mut playback = Playback::default();
        assert_eq!(playback.select(&channel("a")), live("a", true));
        assert_eq!(playback.select(&channel("b")), live("b", true));
        assert_eq!(playback.play_vod("1"), vod("1", true));
        assert_eq!(playback.play_vod("1"), vod("1", false));
        assert_eq!(playback.play_vod("2"), vod("2", true));
        assert_eq!(playback.select(&channel("b")), live("b", true));
    }

    #[test]
    fn reselecting_the_live_target_only_acts_when_offline_or_failed() {
        let mut playback = Playback::default();
        playback.select(&channel("a"));
        assert_eq!(playback.select(&channel("a")), Effect::None, "resolving");
        playback.resolved(true);
        assert_eq!(playback.select(&channel("a")), Effect::None, "playing");

        assert!(playback.failed(true), "offline stops the player");
        assert_eq!(playback.phase(), Some(Phase::Offline));
        assert_eq!(playback.select(&channel("a")), live("a", false));

        assert!(!playback.failed(false), "other errors leave the player");
        assert_eq!(playback.phase(), Some(Phase::Failed));
        assert_eq!(playback.select(&channel("a")), live("a", false));
    }

    #[test]
    fn selecting_any_channel_during_a_vod_starts_it_live() {
        let mut playback = playing("a");
        playback.play_vod("1");
        playback.resolved(true);
        assert_eq!(playback.select(&channel("a")), live("a", true));
        assert_eq!(playback.phase(), Some(Phase::Resolving));
    }

    #[test]
    fn user_clicks_are_not_limited_by_the_watchdog() {
        let mut playback = playing("a");
        for _ in 0..10 {
            playback.failed(false);
            assert_eq!(playback.select(&channel("a")), live("a", false));
        }
        assert_eq!(playback.watchdog.totals(), (0, 0));
    }

    #[test]
    fn poll_recovery_retries_a_throttled_attempt_on_a_later_poll() {
        let t0 = Instant::now();
        let mut playback = playing("a");
        assert!(matches!(
            playback.reported_live(&channel("a"), t0),
            Retry::Ignored(_)
        ));

        playback.failed(true);
        assert!(matches!(
            playback.reported_live(&channel("other"), t0),
            Retry::Ignored(_)
        ));
        let first = playback.reported_live(&channel("a"), t0);
        assert_eq!(restarts(&first).map(|a| a.stop_player), Some(false));
        assert_eq!(playback.phase(), Some(Phase::Resolving));

        playback.failed(false);
        let soon = playback.reported_live(&channel("a"), t0 + Duration::from_secs(5));
        assert!(matches!(soon, Retry::Throttled { .. }));
        assert_eq!(playback.phase(), Some(Phase::Failed));
        let later = playback.reported_live(&channel("a"), t0 + Duration::from_secs(60));
        assert!(restarts(&later).is_some());
    }

    #[test]
    fn automatic_restarts_are_capped() {
        let t0 = Instant::now();
        let mut playback = playing("a");
        let allowed = (0..10)
            .filter(|i| {
                playback.failed(false);
                let retry = playback.reported_live(&channel("a"), t0 + Duration::from_secs(i * 26));
                restarts(&retry).is_some()
            })
            .count();
        assert_eq!(allowed, 3);
    }

    #[test]
    fn offline_disconnects_a_playing_target_once() {
        let mut playback = playing("a");
        assert!(playback.channel_offline(&channel("a")));
        assert_eq!(playback.phase(), Some(Phase::Offline));
        assert!(!playback.channel_offline(&channel("a")), "next poll");
        assert_eq!(playback.phase(), Some(Phase::Offline));
    }

    #[test]
    fn offline_after_a_failed_restart_disconnects_once_and_can_recover() {
        let t0 = Instant::now();
        let mut playback = playing("a");
        assert!(restarts(&playback.anomaly(None, false, t0)).is_some());
        assert!(!playback.failed(false), "the old player keeps running");

        assert!(playback.channel_offline(&channel("a")));
        assert_eq!(playback.phase(), Some(Phase::Offline));
        assert!(!playback.channel_offline(&channel("a")));

        let retry = playback.reported_live(&channel("a"), t0 + Duration::from_secs(60));
        assert!(restarts(&retry).is_some());
        assert_eq!(playback.phase(), Some(Phase::Resolving));
    }

    #[test]
    fn offline_while_resolving_is_left_to_the_resolver() {
        let mut playback = Playback::default();
        playback.select(&channel("a"));
        assert!(!playback.channel_offline(&channel("a")));
        assert_eq!(playback.phase(), Some(Phase::Resolving));
    }

    #[test]
    fn offline_is_ignored_for_anything_but_the_live_target() {
        let mut playback = Playback::default();
        assert!(!playback.channel_offline(&channel("a")), "stopped");
        assert_eq!(playback.phase(), None);

        let mut playback = playing("a");
        assert!(!playback.channel_offline(&channel("b")));
        assert_eq!(playback.phase(), Some(Phase::Playing));

        playback.play_vod("1");
        playback.resolved(true);
        assert!(!playback.channel_offline(&channel("a")));
        assert_eq!(playback.phase(), Some(Phase::Playing));
    }

    #[test]
    fn anomaly_restarts_the_vod_near_its_previous_position() {
        let t0 = Instant::now();
        let mut playback = playing("a");
        playback.play_vod("1");
        assert_eq!(playback.resolved(true), None);

        // The live channel being offline is irrelevant to a VOD.
        let retry = playback.anomaly(Some(734.5), true, t0);
        assert_eq!(
            restarts(&retry),
            Some(&Activation {
                target: Target::Vod("1".into()),
                stop_player: false
            })
        );
        assert_eq!(playback.resolved(true), Some(734.5));

        // A reloaded player that never started reports 0.
        let retry = playback.anomaly(Some(0.0), false, t0 + Duration::from_secs(60));
        assert!(restarts(&retry).is_some());
        assert_eq!(playback.resolved(true), Some(734.5));

        // Asking for the VOD again starts from the beginning.
        playback.play_vod("1");
        assert_eq!(playback.resolved(true), None);
    }

    #[test]
    fn anomaly_restarts_the_live_target_and_ignores_stopped_or_offline() {
        let t0 = Instant::now();
        let mut playback = Playback::default();
        assert!(matches!(
            playback.anomaly(None, false, t0),
            Retry::Ignored(_)
        ));

        let mut playback = playing("a");
        assert!(matches!(
            playback.anomaly(None, true, t0),
            Retry::Ignored(_)
        ));
        let retry = playback.anomaly(Some(9.0), false, t0);
        assert_eq!(
            restarts(&retry).map(|a| &a.target),
            Some(&Target::Live(channel("a")))
        );
        assert_eq!(
            playback.resolved(true),
            None,
            "live never resumes a position"
        );

        playback.failed(true);
        assert!(matches!(
            playback.anomaly(None, false, t0),
            Retry::Ignored(_)
        ));
    }

    #[test]
    fn rejected_stream_url_counts_as_failed() {
        let mut playback = Playback::default();
        playback.select(&channel("a"));
        assert_eq!(playback.resolved(false), None);
        assert_eq!(playback.phase(), Some(Phase::Failed));
        assert_eq!(playback.select(&channel("a")), live("a", false));
    }

    #[test]
    fn channel_list_edits_follow_the_active_channel_but_never_interrupt_a_vod() {
        let mut playback = playing("a");
        assert_eq!(playback.follow_active(Some(&channel("a"))), Effect::None);
        assert_eq!(playback.follow_active(Some(&channel("b"))), live("b", true));
        assert_eq!(playback.follow_active(None), Effect::Stop);
        assert_eq!(playback.target(), None);
        assert_eq!(playback.follow_active(None), Effect::None);
        assert_eq!(playback.follow_active(Some(&channel("c"))), live("c", true));

        playback.play_vod("1");
        assert_eq!(playback.follow_active(Some(&channel("d"))), Effect::None);
        assert_eq!(playback.follow_active(None), Effect::None);
        assert!(playback.is_vod());
        assert_eq!(playback.select(&channel("d")), live("d", true));
    }
}
