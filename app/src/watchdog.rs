//! Rate-limited background playback watchdog for automatic stream recovery.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartDecision {
    Allow {
        attempt_in_window: usize,
        max_in_window: usize,
    },
    Throttled {
        wait_secs: u64,
        reason: &'static str,
    },
}

/// Guards automatic playback restarts with a minimum cooldown and a sliding-window cap
/// so transient errors recover automatically without causing rapid restart loops.
#[derive(Debug)]
pub struct PlaybackWatchdog {
    min_cooldown: Duration,
    window: Duration,
    max_restarts_in_window: usize,
    history: VecDeque<Instant>,
    total_allowed: u64,
    total_throttled: u64,
    suppressed_throttle_logs: u64,
    last_throttle_log: Option<Instant>,
}

/// Minimum spacing between throttle log lines so a long outage cannot flood the log.
const THROTTLE_LOG_INTERVAL: Duration = Duration::from_secs(60);

impl Default for PlaybackWatchdog {
    fn default() -> Self {
        Self::new(Duration::from_secs(25), Duration::from_secs(300), 3)
    }
}

impl PlaybackWatchdog {
    pub fn new(min_cooldown: Duration, window: Duration, max_restarts_in_window: usize) -> Self {
        Self {
            min_cooldown,
            window,
            max_restarts_in_window: max_restarts_in_window.max(1),
            history: VecDeque::new(),
            total_allowed: 0,
            total_throttled: 0,
            suppressed_throttle_logs: 0,
            last_throttle_log: None,
        }
    }

    /// Resets restart history (for example, when the user switches to a different channel).
    /// Lifetime totals are kept. Returns how many in-window restarts were cleared.
    pub fn reset(&mut self) -> usize {
        let cleared = self.history.len();
        self.history.clear();
        cleared
    }

    /// Lifetime `(allowed, throttled)` decision counts since the app started.
    pub fn totals(&self) -> (u64, u64) {
        (self.total_allowed, self.total_throttled)
    }

    /// Returns `Some(suppressed)` when a throttle decision should be logged now, where
    /// `suppressed` is how many throttle log lines were skipped since the last one.
    /// Returns `None` while inside the log interval (the skip is counted).
    pub fn take_throttle_log(&mut self, now: Instant) -> Option<u64> {
        let due = self
            .last_throttle_log
            .is_none_or(|last| now.saturating_duration_since(last) >= THROTTLE_LOG_INTERVAL);
        if due {
            self.last_throttle_log = Some(now);
            Some(std::mem::take(&mut self.suppressed_throttle_logs))
        } else {
            self.suppressed_throttle_logs += 1;
            None
        }
    }

    /// Evaluates whether an automatic restart should proceed at `now`, recording it if allowed.
    pub fn request_restart(&mut self, now: Instant) -> RestartDecision {
        let decision = self.decide(now);
        match decision {
            RestartDecision::Allow { .. } => self.total_allowed += 1,
            RestartDecision::Throttled { .. } => self.total_throttled += 1,
        }
        decision
    }

    fn decide(&mut self, now: Instant) -> RestartDecision {
        while let Some(&oldest) = self.history.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.history.pop_front();
            } else {
                break;
            }
        }

        if let Some(&last) = self.history.back() {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < self.min_cooldown {
                let remaining = self.min_cooldown.saturating_sub(elapsed);
                return RestartDecision::Throttled {
                    wait_secs: remaining.as_secs().max(1),
                    reason: "cooldown",
                };
            }
        }

        if self.history.len() >= self.max_restarts_in_window
            && let Some(&oldest) = self.history.front()
        {
            let remaining = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            return RestartDecision::Throttled {
                wait_secs: remaining.as_secs().max(1),
                reason: "window_cap",
            };
        }

        self.history.push_back(now);
        RestartDecision::Allow {
            attempt_in_window: self.history.len(),
            max_in_window: self.max_restarts_in_window,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_cooldown_and_sliding_window_cap() {
        let mut wd = PlaybackWatchdog::new(Duration::from_secs(20), Duration::from_secs(300), 3);
        let t0 = Instant::now();

        assert_eq!(
            wd.request_restart(t0),
            RestartDecision::Allow {
                attempt_in_window: 1,
                max_in_window: 3
            }
        );

        // Within 20s cooldown -> throttled.
        assert!(matches!(
            wd.request_restart(t0 + Duration::from_secs(10)),
            RestartDecision::Throttled {
                reason: "cooldown",
                ..
            }
        ));

        // 25s later -> attempt 2 allowed.
        assert_eq!(
            wd.request_restart(t0 + Duration::from_secs(25)),
            RestartDecision::Allow {
                attempt_in_window: 2,
                max_in_window: 3
            }
        );

        // 50s later -> attempt 3 allowed.
        assert_eq!(
            wd.request_restart(t0 + Duration::from_secs(50)),
            RestartDecision::Allow {
                attempt_in_window: 3,
                max_in_window: 3
            }
        );

        // 80s later (past cooldown, but 3 restarts already in 5m window) -> throttled by window_cap.
        assert!(matches!(
            wd.request_restart(t0 + Duration::from_secs(80)),
            RestartDecision::Throttled {
                reason: "window_cap",
                ..
            }
        ));

        // After window expires (301s), oldest ages out -> allowed again.
        assert_eq!(
            wd.request_restart(t0 + Duration::from_secs(301)),
            RestartDecision::Allow {
                attempt_in_window: 3,
                max_in_window: 3
            }
        );

        // Reset clears history and reports how much it cleared.
        assert_eq!(wd.reset(), 3);
        assert_eq!(
            wd.request_restart(t0 + Duration::from_secs(302)),
            RestartDecision::Allow {
                attempt_in_window: 1,
                max_in_window: 3
            }
        );
    }

    #[test]
    fn counts_totals_and_rate_limits_throttle_logs() {
        let mut wd = PlaybackWatchdog::new(Duration::from_secs(20), Duration::from_secs(300), 3);
        let t0 = Instant::now();
        wd.request_restart(t0);
        wd.request_restart(t0 + Duration::from_secs(5));
        wd.request_restart(t0 + Duration::from_secs(6));
        assert_eq!(wd.totals(), (1, 2));

        // First throttle log is due immediately with nothing suppressed.
        assert_eq!(wd.take_throttle_log(t0 + Duration::from_secs(5)), Some(0));
        // Inside the interval the log is skipped and counted.
        assert_eq!(wd.take_throttle_log(t0 + Duration::from_secs(25)), None);
        assert_eq!(wd.take_throttle_log(t0 + Duration::from_secs(45)), None);
        // After the interval it reports how many lines were skipped.
        assert_eq!(wd.take_throttle_log(t0 + Duration::from_secs(70)), Some(2));
    }
}
