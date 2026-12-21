//! Feed freshness: the state only moves forward as data ages, and the reported
//! wait ends exactly when the state changes.

#[path = "../../src/metrics/status_freshness.rs"]
mod freshness;

#[cfg(kani)]
mod proofs {
    use std::time::Duration;

    use super::freshness::{FeedFreshness, FreshnessPolicy, feed_freshness};

    /// Longest poll interval the proofs cover. The app polls every few minutes at most.
    const MAX_POLL_SECONDS: u64 = 24 * 60 * 60;

    fn rank(freshness: FeedFreshness) -> u8 {
        match freshness {
            FeedFreshness::Waiting | FeedFreshness::Live => 0,
            FeedFreshness::Stale => 1,
            FeedFreshness::Offline => 2,
        }
    }

    fn any_duration(max_seconds: u64) -> Duration {
        let seconds: u64 = kani::any();
        let nanos: u32 = kani::any();
        kani::assume(seconds <= max_seconds && nanos < 1_000_000_000);
        Duration::new(seconds, nanos)
    }

    #[kani::proof]
    fn freshness_changes_exactly_when_the_wait_ends() {
        let poll = any_duration(MAX_POLL_SECONDS);
        kani::assume(!poll.is_zero());
        let policy = FreshnessPolicy::from_poll_interval(poll);
        let limit = MAX_POLL_SECONDS * 16;
        let age = kani::any::<bool>().then(|| any_duration(limit));
        let running = any_duration(limit);
        let (state, wait) = feed_freshness(&policy, age, running);
        let Some(wait) = wait else {
            assert_eq!(state, FeedFreshness::Offline);
            return;
        };
        assert!(!wait.is_zero());
        // Just before the wait ends, the state is the same.
        let later = |by: Duration| feed_freshness(&policy, age.map(|age| age + by), running + by).0;
        assert_eq!(later(wait - Duration::from_nanos(1)), state);
        // When it ends, the state moves forward.
        assert!(rank(later(wait)) > rank(state));
    }
}
