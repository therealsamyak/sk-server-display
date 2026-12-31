//! Status feed: one collector's latest reading, host history, and poll errors.

use std::{
    cell::OnceCell,
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use crate::{
    metrics::feed_spec::StatusFeedSpec,
    metrics::freshness::{FeedFreshness, FreshnessPolicy, feed_freshness},
    metrics::model::{FeedData, HostMetrics, ServiceState},
    metrics::service_history::{HISTORY_SLOTS, summary_history},
};

/// Number of host samples that the CPU and network graphs show. At the
/// 2-second host poll interval this is 3 minutes.
pub const HOST_HISTORY_SAMPLES: usize = 90;

/// Recent host samples for the CPU and network graphs, oldest first.
#[derive(Debug, Default)]
pub struct HostHistory {
    pub cpu_percent: VecDeque<f32>,
    pub network_receive_rate: VecDeque<f64>,
    pub network_send_rate: VecDeque<f64>,
}

impl HostHistory {
    fn record_host_sample(&mut self, host: &HostMetrics) {
        fn push<T>(samples: &mut VecDeque<T>, value: T) {
            if samples.len() == HOST_HISTORY_SAMPLES {
                samples.pop_front();
            }
            samples.push_back(value);
        }
        if let Some(cpu) = host.cpu_percent {
            push(&mut self.cpu_percent, cpu);
        }
        push(
            &mut self.network_receive_rate,
            host.network_receive_rate.unwrap_or_default(),
        );
        push(
            &mut self.network_send_rate,
            host.network_send_rate.unwrap_or_default(),
        );
    }
}

/// Identity of a feed. It stays the same when the feed moves in the list, and no
/// other feed gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FeedId(pub u64);

impl FeedId {
    fn next_feed_id() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Status feed: one collector, its latest reading, and its last poll error.
#[derive(Debug)]
pub struct StatusFeed {
    pub id: FeedId,
    pub created_at: Instant,
    pub spec: StatusFeedSpec,
    pub policy: FreshnessPolicy,
    data: Option<FeedData>,
    history: HostHistory,
    service_summary: OnceCell<[ServiceState; HISTORY_SLOTS]>,
    last_success_at: Option<Instant>,
    /// When polls continued after a pause, unless the feed was offline before it.
    resumed_at: Option<Instant>,
    last_error: Option<String>,
}

impl StatusFeed {
    /// Creates a status feed with no reading yet.
    pub fn new(spec: StatusFeedSpec) -> Self {
        Self {
            id: FeedId::next_feed_id(),
            created_at: Instant::now(),
            policy: FreshnessPolicy::from_poll_interval(spec.poll_interval),
            spec,
            data: None,
            history: HostHistory::default(),
            service_summary: OnceCell::new(),
            last_success_at: None,
            resumed_at: None,
            last_error: None,
        }
    }

    /// `true` after the first poll result, data or error.
    pub fn has_poll_result(&self) -> bool {
        self.data.is_some() || self.last_error.is_some()
    }

    /// Stores a poll result and reports whether its data, history, or error changed.
    pub fn record_feed_poll(&mut self, result: anyhow::Result<FeedData>) -> bool {
        match result {
            Ok(mut data) => {
                if let (FeedData::Services(services), Some(FeedData::Services(previous))) =
                    (&mut data, &self.data)
                {
                    for service in services {
                        if service
                            .outage_start
                            .is_some_and(|start| start.may_be_earlier)
                            && let Some(previous) = previous.iter().find(|old| old.id == service.id)
                        {
                            service.keep_outage_start(previous);
                        }
                    }
                }
                let changed = if let FeedData::Host(host) = &data {
                    self.history.record_host_sample(host);
                    true
                } else {
                    self.data.as_ref() != Some(&data)
                };
                if changed {
                    self.service_summary.take();
                    self.data = Some(data);
                }
                self.last_success_at = Some(Instant::now());
                self.last_error.take().is_some() || changed
            }
            Err(error) => {
                let error = format!("{error:#}");
                if self.last_error.as_deref() == Some(error.as_str()) {
                    return false;
                }
                log::warn!("{} poll failed: {error}", self.spec.title);
                self.last_error = Some(error);
                true
            }
        }
    }

    /// Latest good reading, if any poll has succeeded.
    pub fn latest_reading(&self) -> Option<&FeedData> {
        self.data.as_ref()
    }

    /// Reuse the same minute buckets until the underlying reading changes.
    pub fn service_summary(&self) -> Option<&[ServiceState; HISTORY_SLOTS]> {
        let FeedData::Services(services) = self.latest_reading()? else {
            return None;
        };
        if services.is_empty() {
            return None;
        }
        Some(
            self.service_summary
                .get_or_init(|| summary_history(services)),
        )
    }

    /// Recent CPU and network samples. Empty for feeds without host metrics.
    pub fn host_history(&self) -> &HostHistory {
        &self.history
    }

    /// Time since the last successful poll.
    pub fn last_success_age(&self) -> Option<Duration> {
        self.last_success_at.map(|at| at.elapsed())
    }

    /// Continues after polls paused at `paused_at`. The missed polls do not make
    /// the feed offline: an old reading shows as stale until the next poll
    /// answers, or until polls fail for the usual time.
    pub fn resume_feed_polls(&mut self, paused_at: Instant) {
        let now = Instant::now();
        let paused_for = now.saturating_duration_since(paused_at);
        let running_before = paused_at.saturating_duration_since(self.created_at);
        if self.feed_freshness_at(paused_at, running_before).0 == FeedFreshness::Offline {
            return;
        }
        self.resumed_at = Some(now);
        // The graphs have no time axis. Do not join samples across a long gap.
        if paused_for >= self.spec.poll_interval * HOST_HISTORY_SAMPLES as u32 {
            self.history = HostHistory::default();
        }
    }

    /// Error text of the last failed poll, cleared by the next success.
    pub fn last_poll_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Current freshness and the time until it changes without a poll.
    /// `running_for` is the time since the feed was created, so a feed that
    /// never answers becomes offline.
    pub fn feed_freshness(&self, running_for: Duration) -> (FeedFreshness, Option<Duration>) {
        self.feed_freshness_at(Instant::now(), running_for)
    }

    fn feed_freshness_at(
        &self,
        now: Instant,
        mut running_for: Duration,
    ) -> (FeedFreshness, Option<Duration>) {
        let mut age = self
            .last_success_at
            .map(|at| now.saturating_duration_since(at));
        if let Some(resumed_at) = self.resumed_at {
            let resumed_for = now.saturating_duration_since(resumed_at);
            age = age.map(|age| age.min(self.policy.stale_after + resumed_for));
            running_for = running_for.min(resumed_for);
        }
        feed_freshness(&self.policy, age, running_for)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{collector::StatusCollector, collectors::local::LocalCollector};

    fn host_feed() -> StatusFeed {
        StatusFeed::new(StatusFeedSpec {
            title: "server".into(),
            source: "local",
            collector: StatusCollector::Local(LocalCollector::new(true)),
            poll_interval: Duration::from_secs(2),
        })
    }

    #[test]
    fn service_summary_lasts_until_the_next_changed_reading() {
        use crate::metrics::{ServiceHealth, ServiceHeartbeat};
        let reading = |state| {
            FeedData::Services(vec![ServiceHealth::new(
                1,
                "API".into(),
                vec![ServiceHeartbeat {
                    state,
                    time: Some(time::OffsetDateTime::UNIX_EPOCH),
                }],
            )])
        };
        let mut feed = host_feed();
        feed.record_feed_poll(Ok(reading(ServiceState::Up)));
        assert_eq!(
            feed.service_summary().unwrap().last(),
            Some(&ServiceState::Up)
        );
        feed.record_feed_poll(Ok(reading(ServiceState::Up)));
        feed.record_feed_poll(Err(anyhow::anyhow!("offline")));
        assert!(feed.service_summary.get().is_some());
        feed.record_feed_poll(Ok(reading(ServiceState::Down)));
        assert!(feed.service_summary.get().is_none());
        assert_eq!(
            feed.service_summary().unwrap().last(),
            Some(&ServiceState::Down)
        );
    }

    #[test]
    fn keeps_last_reading_after_a_failed_poll() {
        let mut feed = host_feed();
        let host = HostMetrics {
            cpu_percent: Some(12.0),
            ..HostMetrics::default()
        };
        feed.record_feed_poll(Ok(FeedData::Host(host.clone())));
        feed.record_feed_poll(Err(anyhow::anyhow!("connection refused")));
        assert_eq!(feed.latest_reading(), Some(&FeedData::Host(host)));
        assert_eq!(feed.last_poll_error(), Some("connection refused"));
        assert_eq!(
            feed.feed_freshness(Duration::from_secs(1)).0,
            FeedFreshness::Live
        );
    }

    #[test]
    fn host_history_keeps_the_newest_samples() {
        let mut feed = host_feed();
        for index in 0..HOST_HISTORY_SAMPLES + 5 {
            let host = HostMetrics {
                cpu_percent: Some(index as f32),
                ..HostMetrics::default()
            };
            feed.record_feed_poll(Ok(FeedData::Host(host)));
        }
        let cpu = &feed.host_history().cpu_percent;
        assert_eq!(cpu.len(), HOST_HISTORY_SAMPLES);
        assert_eq!(cpu.front(), Some(&5.0));
    }

    #[test]
    fn a_pause_does_not_make_a_feed_offline() {
        let pause = Duration::from_secs(600);
        let reading = || {
            FeedData::Host(HostMetrics {
                cpu_percent: Some(12.0),
                ..HostMetrics::default()
            })
        };
        let mut feed = host_feed();
        feed.record_feed_poll(Ok(reading()));
        // The feed was live when a pause of ten minutes began.
        let paused_at = Instant::now() - pause;
        feed.created_at = paused_at;
        feed.last_success_at = Some(paused_at);
        assert_eq!(feed.feed_freshness(pause).0, FeedFreshness::Offline);
        feed.resume_feed_polls(paused_at);
        assert_eq!(feed.feed_freshness(pause).0, FeedFreshness::Stale);
        assert!(feed.last_success_age().unwrap() >= pause);
        assert!(feed.host_history().cpu_percent.is_empty());
        // The server does not answer after the pause.
        feed.resumed_at = Some(Instant::now() - feed.policy.offline_after);
        assert_eq!(feed.feed_freshness(pause).0, FeedFreshness::Offline);
        feed.record_feed_poll(Ok(reading()));
        assert_eq!(feed.feed_freshness(pause).0, FeedFreshness::Live);
    }

    #[test]
    fn a_feed_that_was_offline_before_a_pause_stays_offline() {
        let pause = Duration::from_secs(600);
        let mut feed = host_feed();
        feed.created_at = Instant::now() - pause * 2;
        feed.resume_feed_polls(Instant::now() - pause);
        assert_eq!(feed.feed_freshness(pause * 2).0, FeedFreshness::Offline);
    }

    #[test]
    fn a_feed_with_no_reading_waits_again_after_a_pause() {
        let pause = Duration::from_secs(600);
        let mut feed = host_feed();
        feed.created_at = Instant::now() - pause;
        feed.resume_feed_polls(feed.created_at);
        assert_eq!(feed.feed_freshness(pause).0, FeedFreshness::Waiting);
    }

    #[test]
    fn a_short_pause_keeps_a_live_feed_and_its_history() {
        let mut feed = host_feed();
        feed.record_feed_poll(Ok(FeedData::Host(HostMetrics {
            cpu_percent: Some(12.0),
            ..HostMetrics::default()
        })));
        feed.resume_feed_polls(Instant::now());
        assert_eq!(feed.feed_freshness(Duration::ZERO).0, FeedFreshness::Live);
        assert_eq!(feed.host_history().cpu_percent, [12.0]);
    }

    #[test]
    fn unchanged_reading_keeps_feed_fresh_without_changing_its_content() {
        let mut feed = host_feed();
        let reading = FeedData::Tailnet(Vec::new());
        assert!(feed.record_feed_poll(Ok(reading.clone())));
        feed.last_success_at = Some(Instant::now() - feed.policy.stale_after);
        assert!(!feed.record_feed_poll(Ok(reading)));
        assert_eq!(feed.feed_freshness(Duration::ZERO).0, FeedFreshness::Live);
    }
}
