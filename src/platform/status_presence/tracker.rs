use std::time::{Duration, Instant};

/// A point in time for the absence timer. The app uses [`Instant`]. The Kani
/// proofs in `proofs/` use a counter, because Kani cannot read the clock.
pub(super) trait PresenceTime: Copy {
    /// Time from `earlier` to `self`, or zero if `earlier` is later.
    fn saturating_duration_since(self, earlier: Self) -> Duration;
}

impl PresenceTime for Instant {
    fn saturating_duration_since(self, earlier: Self) -> Duration {
        Instant::saturating_duration_since(&self, earlier)
    }
}

/// Display command from the absence timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PresenceDisplayCommand {
    Sleep,
    Wake,
}

/// Absence timer: decides when the display sleeps and wakes.
#[derive(Clone, Copy, Debug)]
pub(super) struct PresenceTracker<T = Instant> {
    pub(super) timeout: Duration,
    last_seen: T,
    pub(super) asleep: bool,
}

impl<T: PresenceTime> PresenceTracker<T> {
    /// Starts the timer as if a person was seen now.
    pub(super) fn new_presence_tracker(timeout: Duration, now: T) -> Self {
        Self {
            timeout,
            last_seen: now,
            asleep: false,
        }
    }

    /// Records one checked frame.
    pub(super) fn observe_frame(&mut self, person: bool, now: T) -> Option<PresenceDisplayCommand> {
        if person {
            self.last_seen = now;
            return std::mem::take(&mut self.asleep).then_some(PresenceDisplayCommand::Wake);
        }
        self.check_absence(now)
    }

    /// Time left before the display sleeps with no person.
    pub(super) fn time_until_sleep(&self, now: T) -> Duration {
        self.timeout
            .saturating_sub(now.saturating_duration_since(self.last_seen))
    }

    /// Sleeps the display after the timeout with no person.
    fn check_absence(&mut self, now: T) -> Option<PresenceDisplayCommand> {
        if !self.asleep && now.saturating_duration_since(self.last_seen) >= self.timeout {
            self.asleep = true;
            return Some(PresenceDisplayCommand::Sleep);
        }
        None
    }

    /// Keeps the display on and starts a new absence period.
    pub(super) fn cancel_sleep(&mut self, now: T) {
        self.asleep = false;
        self.last_seen = now;
    }
}

/// Time left as minutes and seconds, such as `4:05`.
pub(super) fn presence_countdown_text(left: Duration) -> String {
    let seconds = left.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::{
        Duration, Instant, PresenceDisplayCommand, PresenceTracker, presence_countdown_text,
    };

    const TIMEOUT: Duration = Duration::from_secs(30);

    #[test]
    fn camera_check_counts_down_to_sleep() {
        let start = Instant::now();
        let tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        for (elapsed, remaining) in [(0, TIMEOUT.as_secs()), (25, 5), (TIMEOUT.as_secs() * 2, 0)] {
            assert_eq!(
                tracker.time_until_sleep(start + Duration::from_secs(elapsed)),
                Duration::from_secs(remaining)
            );
        }
        assert_eq!(presence_countdown_text(Duration::from_secs(245)), "4:05");
        assert_eq!(presence_countdown_text(Duration::ZERO), "0:00");
    }

    #[test]
    fn display_sleeps_after_the_absence_timeout() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        assert_eq!(
            tracker.observe_frame(false, start + Duration::from_secs(29)),
            None
        );
        assert_eq!(
            tracker.check_absence(start + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        assert_eq!(tracker.check_absence(start + TIMEOUT * 2), None);
        assert!(tracker.asleep);
    }

    #[test]
    fn a_person_resets_the_timer_and_wakes_the_display() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        let seen = start + Duration::from_secs(20);
        assert_eq!(tracker.observe_frame(true, seen), None);
        assert_eq!(tracker.check_absence(start + TIMEOUT), None);
        assert_eq!(
            tracker.check_absence(seen + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        assert_eq!(tracker.observe_frame(false, seen + TIMEOUT * 2), None);
        assert_eq!(
            tracker.observe_frame(true, seen + TIMEOUT * 3),
            Some(PresenceDisplayCommand::Wake)
        );
        assert_eq!(tracker.observe_frame(true, seen + TIMEOUT * 3), None);
    }

    #[test]
    fn cancelled_sleep_starts_a_new_absence_period() {
        let start = Instant::now();
        let mut tracker = PresenceTracker::new_presence_tracker(TIMEOUT, start);
        assert_eq!(
            tracker.check_absence(start + TIMEOUT),
            Some(PresenceDisplayCommand::Sleep)
        );
        tracker.cancel_sleep(start + TIMEOUT);
        assert!(!tracker.asleep);
        assert_eq!(
            tracker.check_absence(start + TIMEOUT * 2 - Duration::from_secs(1)),
            None
        );
        assert_eq!(
            tracker.check_absence(start + TIMEOUT * 2),
            Some(PresenceDisplayCommand::Sleep)
        );
    }
}
