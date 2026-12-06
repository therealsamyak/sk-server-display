//! Feed freshness rules: when a feed's data counts as live, stale, or offline.

use std::time::Duration;

/// Freshness limits derived from a feed's poll interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreshnessPolicy {
    /// Time between two polls.
    pub poll_interval: Duration,
    /// Data older than this is stale.
    pub stale_after: Duration,
    /// Data older than this is offline.
    pub offline_after: Duration,
}

impl FreshnessPolicy {
    /// Builds the freshness policy for one poll interval.
    ///
    /// Stale means three missed polls. Offline means 15 missed polls, and
    /// never less than 30 seconds.
    pub fn from_poll_interval(poll_interval: Duration) -> Self {
        Self {
            poll_interval,
            stale_after: poll_interval * 3,
            offline_after: (poll_interval * 15).max(Duration::from_secs(30)),
        }
    }
}

/// Freshness of one status feed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedFreshness {
    /// No successful poll yet, and the offline limit is not reached.
    Waiting,
    /// The last successful poll is recent.
    Live,
    /// Polls fail, and the last good data is older than `stale_after`.
    Stale,
    /// No good data for longer than `offline_after`.
    Offline,
}

/// Classifies feed freshness and gives the time until the next change.
pub fn feed_freshness(
    policy: &FreshnessPolicy,
    last_success_age: Option<Duration>,
    running_for: Duration,
) -> (FeedFreshness, Option<Duration>) {
    let age = last_success_age.unwrap_or(running_for);
    let before_stale = last_success_age.is_some() && age < policy.stale_after;
    let freshness = match last_success_age {
        _ if age >= policy.offline_after => FeedFreshness::Offline,
        None => FeedFreshness::Waiting,
        Some(_) if before_stale => FeedFreshness::Live,
        Some(_) => FeedFreshness::Stale,
    };
    let limit = if before_stale {
        policy.stale_after
    } else {
        policy.offline_after
    };
    (freshness, (age < limit).then(|| limit - age))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_limits_follow_poll_interval() {
        let fast = FreshnessPolicy::from_poll_interval(Duration::from_secs(2));
        assert_eq!(fast.stale_after, Duration::from_secs(6));
        assert_eq!(fast.offline_after, Duration::from_secs(30));
        let slow = FreshnessPolicy::from_poll_interval(Duration::from_secs(300));
        assert_eq!(slow.stale_after, Duration::from_secs(900));
        assert_eq!(slow.offline_after, Duration::from_secs(4500));
    }

    #[test]
    fn feed_freshness_reports_state_and_next_limit() {
        use FeedFreshness::{Live, Offline, Stale, Waiting};

        let policy = FreshnessPolicy::from_poll_interval(Duration::from_secs(2));
        for (running, age, state, remaining) in [
            (1, None, Waiting, Some(29)),
            (1, Some(1), Live, Some(5)),
            (1, Some(6), Stale, Some(24)),
            (1, Some(10), Stale, Some(20)),
            (1, Some(30), Offline, None),
            (31, None, Offline, None),
        ] {
            assert_eq!(
                feed_freshness(
                    &policy,
                    age.map(Duration::from_secs),
                    Duration::from_secs(running)
                ),
                (state, remaining.map(Duration::from_secs)),
                "running: {running}, age: {age:?}",
            );
        }
    }
}
