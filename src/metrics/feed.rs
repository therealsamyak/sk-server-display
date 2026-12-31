//! Status feed: the latest reading of one source, its history and its poll errors.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::Task;

use super::{
    collector::{CollectorState, HostDetail, StatusCollector, StatusFeedSpec},
    model::{FeedData, HostMetrics, ServiceState},
    service_history::{HISTORY_SLOTS, summary_history},
};

/// Number of host samples that the CPU and network graphs show. At the
/// 2-second host poll interval this is 3 minutes.
pub const HOST_HISTORY_SAMPLES: usize = 90;

/// Recent host samples for the CPU and network graphs, oldest first.
#[derive(Default)]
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
        let [receive, send] = [host.network_receive_rate, host.network_send_rate];
        push(&mut self.network_receive_rate, receive.unwrap_or_default());
        push(&mut self.network_send_rate, send.unwrap_or_default());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedFreshness {
    /// No reading yet.
    Waiting,
    Live,
    /// Three polls gave no reading.
    Stale,
    /// 15 polls gave no reading, for at least 30 seconds.
    Offline,
}

fn stale_after(poll_interval: Duration) -> Duration {
    poll_interval * 3
}

fn offline_after(poll_interval: Duration) -> Duration {
    (poll_interval * 15).max(Duration::from_secs(30))
}

/// Freshness after a silence of `silent_for`, and the time until it changes
/// without a poll.
fn freshness_after(
    poll_interval: Duration,
    has_reading: bool,
    silent_for: Duration,
) -> (FeedFreshness, Option<Duration>) {
    let [stale, offline] = [stale_after(poll_interval), offline_after(poll_interval)];
    let (freshness, limit) = if silent_for >= offline {
        return (FeedFreshness::Offline, None);
    } else if !has_reading {
        (FeedFreshness::Waiting, offline)
    } else if silent_for < stale {
        (FeedFreshness::Live, stale)
    } else {
        (FeedFreshness::Stale, offline)
    };
    (freshness, Some(limit - silent_for))
}

/// Identity of a feed. It stays the same when the feed moves in the list, and no
/// other feed gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FeedId(pub u64);

/// Keeps extra samples of a host active until it drops.
pub type DetailWatchGuard = Weak<()>;

struct GoodReading {
    data: FeedData,
    read_at: Instant,
}

pub struct StatusFeed {
    pub id: FeedId,
    pub spec: StatusFeedSpec,
    last_good: Option<GoodReading>,
    /// Error of the last poll, cleared by the next good reading.
    last_error: Option<String>,
    history: HostHistory,
    /// Start of the silence that counts for the freshness.
    silent_since: Instant,
    pub(super) state: Arc<Mutex<CollectorState>>,
    /// One weak reference for each view that shows the cores or the processes.
    cores: Arc<()>,
    processes: Arc<()>,
    /// The poll loop of the board. It ends with the feed.
    pub(super) polls: Option<Task<()>>,
    pub(super) reading: bool,
}

impl StatusFeed {
    pub fn new(spec: StatusFeedSpec) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            id: FeedId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            spec,
            last_good: None,
            last_error: None,
            history: HostHistory::default(),
            silent_since: Instant::now(),
            state: Arc::default(),
            cores: Arc::default(),
            processes: Arc::default(),
            polls: None,
            reading: false,
        }
    }

    /// `true` after the first poll result, data or error.
    pub fn has_poll_result(&self) -> bool {
        self.last_good.is_some() || self.last_error.is_some()
    }

    /// Stores a poll result and reports whether the panel must change.
    pub fn record_feed_poll(&mut self, result: anyhow::Result<FeedData>) -> bool {
        let mut data = match result {
            Ok(data) => data,
            Err(error) => {
                let error = Some(format!("{error:#}"));
                let changed = self.last_error != error;
                if changed {
                    let error = error.as_deref().unwrap_or_default();
                    log::warn!("{} poll failed: {error}", self.spec.title);
                }
                self.last_error = error;
                return changed;
            }
        };
        let freshness = self.feed_freshness().0;
        let previous = self.latest_reading();
        if let (FeedData::Services(services), Some(FeedData::Services(previous))) =
            (&mut data, previous)
        {
            for service in services {
                if let Some(previous) = previous.iter().find(|old| old.id == service.id) {
                    service.keep_outage_start(previous);
                }
            }
        }
        // The graphs of a host move with each sample.
        let mut changed = matches!(data, FeedData::Host(_)) || previous != Some(&data);
        if let FeedData::Host(host) = &data {
            self.history.record_host_sample(host);
        }
        let read_at = Instant::now();
        self.last_good = Some(GoodReading { data, read_at });
        self.silent_since = read_at;
        changed |= self.last_error.take().is_some();
        changed || freshness != self.feed_freshness().0
    }

    /// Latest good reading, if any poll has succeeded.
    pub fn latest_reading(&self) -> Option<&FeedData> {
        self.last_good.as_ref().map(|good| &good.data)
    }

    /// Worst service state of each recent minute.
    pub fn service_summary(&self) -> Option<[ServiceState; HISTORY_SLOTS]> {
        match self.latest_reading()? {
            FeedData::Services(services) if !services.is_empty() => Some(summary_history(services)),
            FeedData::Services(_)
            | FeedData::Host(_)
            | FeedData::Disks(_)
            | FeedData::Tailnet(_)
            | FeedData::HostPresence(_)
            | FeedData::Usage(_) => None,
        }
    }

    /// Recent CPU and network samples. Empty for feeds without host metrics.
    pub fn host_history(&self) -> &HostHistory {
        &self.history
    }

    pub fn last_success_age(&self) -> Option<Duration> {
        self.last_good.as_ref().map(|good| good.read_at.elapsed())
    }

    pub fn last_poll_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Current freshness and the time until it changes without a poll.
    pub fn feed_freshness(&self) -> (FeedFreshness, Option<Duration>) {
        self.freshness_at(Instant::now())
    }

    fn freshness_at(&self, now: Instant) -> (FeedFreshness, Option<Duration>) {
        let silent_for = now.saturating_duration_since(self.silent_since);
        freshness_after(
            self.spec.poll_interval,
            self.last_good.is_some(),
            silent_for,
        )
    }

    /// Continues after polls paused at `paused_at`. The missed polls do not make
    /// the feed offline: an old reading is stale until the next poll answers.
    pub(super) fn resume_after_pause(&mut self, paused_at: Instant) {
        if self.freshness_at(paused_at).0 == FeedFreshness::Offline {
            return;
        }
        let interval = self.spec.poll_interval;
        let now = Instant::now();
        let grace = if self.last_good.is_some() {
            stale_after(interval)
        } else {
            Duration::ZERO
        };
        if let Some(resumed_at) = now.checked_sub(grace) {
            self.silent_since = self.silent_since.max(resumed_at);
        }
        // The graphs have no time axis. Do not join samples across a long gap.
        if now.saturating_duration_since(paused_at) >= interval * HOST_HISTORY_SAMPLES as u32 {
            self.history = HostHistory::default();
        }
    }

    /// What the open views need from the next reading.
    pub(super) fn host_detail(&self) -> HostDetail {
        let [cores, processes] = [&self.cores, &self.processes].map(Arc::weak_count);
        if processes > 0 {
            HostDetail::Processes
        } else if cores > 0 {
            HostDetail::Cores
        } else {
            HostDetail::Summary
        }
    }

    /// Asks for `detail` until the guard drops, if polls do not read it anyway.
    pub(super) fn watch_host_detail(&self, detail: HostDetail) -> Option<DetailWatchGuard> {
        let (watch, on_demand) = match detail {
            HostDetail::Summary => return None,
            HostDetail::Cores => (
                &self.cores,
                matches!(self.spec.collector, StatusCollector::Glances(_)),
            ),
            HostDetail::Processes => (&self.processes, self.spec.show_btop),
        };
        on_demand.then(|| Arc::downgrade(watch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::StatusConfig, metrics::build_status_feeds};

    fn host_feed() -> StatusFeed {
        let mut specs = build_status_feeds(&StatusConfig::default());
        StatusFeed::new(specs.remove(0))
    }

    fn host_reading(cpu: f32) -> FeedData {
        FeedData::Host(HostMetrics {
            cpu_percent: Some(cpu),
            ..HostMetrics::default()
        })
    }

    #[test]
    fn freshness_follows_the_poll_interval() {
        use FeedFreshness::{Live, Offline, Stale, Waiting};
        for (interval, has_reading, silent, state, remaining) in [
            (2, false, 1, Waiting, Some(29)),
            (2, false, 31, Offline, None),
            (2, true, 1, Live, Some(5)),
            (2, true, 6, Stale, Some(24)),
            (2, true, 30, Offline, None),
            (300, true, 899, Live, Some(1)),
            (300, true, 900, Stale, Some(3600)),
            (300, true, 4500, Offline, None),
        ] {
            let [interval, silent] = [interval, silent].map(Duration::from_secs);
            assert_eq!(
                freshness_after(interval, has_reading, silent),
                (state, remaining.map(Duration::from_secs)),
                "{interval:?}, {silent:?}"
            );
        }
    }

    #[test]
    fn keeps_the_last_reading_after_a_failed_poll() {
        let mut feed = host_feed();
        assert!(feed.record_feed_poll(Ok(host_reading(12.))));
        assert!(feed.record_feed_poll(Err(anyhow::anyhow!("no answer"))));
        assert!(!feed.record_feed_poll(Err(anyhow::anyhow!("no answer"))));
        assert_eq!(feed.latest_reading(), Some(&host_reading(12.)));
        assert_eq!(feed.last_poll_error(), Some("no answer"));
        assert_eq!(feed.feed_freshness().0, FeedFreshness::Live);
    }

    #[test]
    fn an_equal_reading_changes_the_panel_only_if_the_feed_was_not_live() {
        let mut feed = host_feed();
        let mut poll = |silent: Duration| {
            feed.silent_since -= silent;
            feed.record_feed_poll(Ok(FeedData::Tailnet(Vec::new())))
        };
        let results = [0, 1, 10].map(|silent| poll(Duration::from_secs(silent)));
        assert_eq!(results, [true, false, true]);
    }

    #[test]
    fn host_history_keeps_the_newest_samples() {
        let mut feed = host_feed();
        for index in 0..HOST_HISTORY_SAMPLES + 5 {
            feed.record_feed_poll(Ok(host_reading(index as f32)));
        }
        let cpu = &feed.host_history().cpu_percent;
        assert_eq!((cpu.len(), cpu.front()), (HOST_HISTORY_SAMPLES, Some(&5.)));
    }

    #[test]
    fn a_pause_does_not_make_a_feed_offline() {
        use FeedFreshness::{Live, Offline, Stale, Waiting};
        for (has_reading, silent_before, pause, expected, keeps_history) in [
            (true, 0, 600, Stale, false),
            (true, 0, 0, Live, true),
            (true, 40, 600, Offline, true),
            (false, 0, 600, Waiting, false),
            (false, 40, 600, Offline, false),
        ] {
            let [silent_before, pause] = [silent_before, pause].map(Duration::from_secs);
            let mut feed = host_feed();
            if has_reading {
                feed.record_feed_poll(Ok(host_reading(12.)));
            }
            let paused_at = Instant::now() - pause;
            feed.silent_since = paused_at - silent_before;
            feed.resume_after_pause(paused_at);
            assert_eq!(feed.feed_freshness().0, expected, "{silent_before:?}");
            assert_eq!(!feed.history.cpu_percent.is_empty(), keeps_history);
            if expected == Waiting {
                let remaining = feed.feed_freshness().1.unwrap();
                assert!(
                    remaining > offline_after(feed.spec.poll_interval) - Duration::from_secs(1)
                );
            }
            // The server does not answer after the pause.
            feed.silent_since -= offline_after(feed.spec.poll_interval);
            assert_eq!(feed.feed_freshness().0, Offline);
        }
    }
}
