//! Status board: polls every status feed on the GPUI background executor.
//!
//! The board emits [`StatusFeedUpdated`] when a reading or its freshness
//! changes, so only views that use that feed need to redraw.

use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};

use crate::{
    startup::{StartupMilestone, log_startup_milestone},
    wallpaper::StatusCarousel,
};

use super::{
    agent_usage::UsageRange,
    collector::{HostDetail, ReadingRequest, StatusCollector, StatusFeedSpec},
    feed::{DetailWatchGuard, FeedId, StatusFeed},
    model::FeedData,
};

/// Event: a feed's reading, history, error, or freshness changed.
#[derive(Clone, Copy, Debug)]
pub struct StatusFeedUpdated {
    pub feed: FeedId,
}

/// Status board model: all feeds and their poll loops.
pub struct StatusBoard {
    /// Holds the configuration, which has the usage range.
    carousel: Entity<StatusCarousel>,
    feeds: Vec<StatusFeed>,
    /// When polls paused, while no one can see the display.
    paused_at: Option<Instant>,
    _wake_subscription: Subscription,
}

impl StatusBoard {
    pub fn start(
        specs: Vec<StatusFeedSpec>,
        carousel: Entity<StatusCarousel>,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            let this = cx.weak_entity();
            let wake_subscription = cx.on_system_wake(move |cx| {
                this.update(cx, Self::refresh_all_feeds).ok();
            });
            let mut board = Self {
                carousel,
                feeds: Vec::new(),
                paused_at: None,
                _wake_subscription: wake_subscription,
            };
            board.apply_status_feeds(specs, cx);
            board
        })
    }

    /// Changes the feeds to `specs`. A feed with the same source keeps its state
    /// and its polls. New feeds poll now, and polls of removed feeds end.
    pub fn apply_status_feeds(&mut self, specs: Vec<StatusFeedSpec>, cx: &mut Context<Self>) {
        self.feeds = update_status_feeds(std::mem::take(&mut self.feeds), specs);
        self.poll_now(|feed| feed.polls.is_none(), cx);
    }

    pub fn usage_range(&self, cx: &App) -> UsageRange {
        self.carousel.read(cx).config.ai_usage.range
    }

    /// Show and save the usage range that the user selected.
    pub fn choose_usage_range(&mut self, range: UsageRange, cx: &mut Context<Self>) {
        if self.usage_range(cx) == range {
            return;
        }
        self.carousel.update(cx, |carousel, _| {
            if let Err(error) = carousel.change_config(&|config| {
                config.ai_usage.range = range;
                Ok(())
            }) {
                log::warn!("could not save usage range: {error:#}");
                carousel.config.ai_usage.range = range;
            }
        });
        self.refresh_usage(cx);
    }

    /// Polls the usage after its range changed. The last reading stays until the
    /// new one arrives, and a late reply for the old range is dropped.
    pub fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        let is_usage = |feed: &StatusFeed| matches!(feed.spec.collector, StatusCollector::Usage(_));
        self.poll_now(is_usage, cx);
        for feed in self.feeds.iter().filter(|feed| is_usage(feed)) {
            cx.emit(StatusFeedUpdated { feed: feed.id });
        }
    }

    /// Reads more of a host while a view shows it. The first view gets a poll now.
    pub fn watch_host_detail(
        &mut self,
        id: FeedId,
        detail: HostDetail,
        cx: &mut Context<Self>,
    ) -> Option<DetailWatchGuard> {
        let feed = self.status_feed(id)?;
        let is_new = feed.host_detail() < detail;
        let guard = feed.watch_host_detail(detail)?;
        self.poll_now(|feed| is_new && feed.id == id, cx);
        Some(guard)
    }

    /// Stops the polls while no one can see the display. When they continue, each
    /// feed polls at once.
    pub fn set_polls_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        match (paused, self.paused_at) {
            (true, None) => {
                self.paused_at = Some(Instant::now());
                for feed in &mut self.feeds {
                    feed.polls = None;
                    feed.reading = false;
                }
            }
            (false, Some(paused_at)) => {
                self.paused_at = None;
                for feed in &mut self.feeds {
                    feed.resume_after_pause(paused_at);
                }
                self.refresh_all_feeds(cx);
            }
            (true, Some(_)) | (false, None) => {}
        }
    }

    /// Polls every feed now, unless it is being read already.
    pub fn refresh_all_feeds(&mut self, cx: &mut Context<Self>) {
        self.poll_now(|feed| !feed.reading, cx);
    }

    /// Restarts the poll loops of the selected feeds. While polls are paused,
    /// the feeds poll when they continue.
    fn poll_now(&mut self, selects: impl Fn(&StatusFeed) -> bool, cx: &mut Context<Self>) {
        if self.paused_at.is_some() {
            return;
        }
        let selected = self.feeds.iter().filter(|feed| selects(feed));
        for id in selected.map(|feed| feed.id).collect::<Vec<_>>() {
            let polls = self.poll_loop(id, cx);
            if let Some(feed) = self.feeds.iter_mut().find(|feed| feed.id == id) {
                feed.polls = Some(polls);
            }
        }
    }

    /// Starts the first reading at once, also while the window still opens.
    fn poll_loop(&mut self, id: FeedId, cx: &mut Context<Self>) -> Task<()> {
        let mut next = self.start_reading(id, cx);
        cx.spawn(async move |this, cx| {
            while let Some((reading, poll_interval)) = next {
                let started = Instant::now();
                let result = reading.await;
                if this
                    .update(cx, |board, cx| board.record_reading(id, result, cx))
                    .is_err()
                {
                    return;
                }
                let rest = poll_interval.saturating_sub(started.elapsed());
                cx.background_executor().timer(rest).await;
                next = this
                    .update(cx, |board, cx| board.start_reading(id, cx))
                    .ok()
                    .flatten();
            }
        })
    }

    fn start_reading(
        &mut self,
        id: FeedId,
        cx: &mut Context<Self>,
    ) -> Option<(Task<anyhow::Result<FeedData>>, Duration)> {
        let usage_range = self.usage_range(cx);
        let feed = self.feeds.iter_mut().find(|feed| feed.id == id)?;
        feed.reading = true;
        let request = ReadingRequest {
            host_detail: feed.host_detail(),
            usage_range,
        };
        let collector = feed.spec.collector.clone();
        let state = feed.state.clone();
        let reading = cx.background_spawn(async move { collector.read(&state, request) });
        Some((reading, feed.spec.poll_interval))
    }

    fn record_reading(
        &mut self,
        id: FeedId,
        result: anyhow::Result<FeedData>,
        cx: &mut Context<Self>,
    ) {
        let Some(feed) = self.feeds.iter_mut().find(|feed| feed.id == id) else {
            return;
        };
        feed.reading = false;
        if feed.record_feed_poll(result) {
            cx.emit(StatusFeedUpdated { feed: id });
        }
        if self.feeds.iter().all(StatusFeed::has_poll_result) {
            log_startup_milestone(StartupMilestone::AllFeedsPolled);
        }
    }

    /// All feeds in display order.
    pub fn status_feeds(&self) -> &[StatusFeed] {
        &self.feeds
    }

    /// The feed with this identity, or `None` after a configuration change removed it.
    pub fn status_feed(&self, id: FeedId) -> Option<&StatusFeed> {
        self.feeds.iter().find(|feed| feed.id == id)
    }
}

impl EventEmitter<StatusFeedUpdated> for StatusBoard {}

/// Returns one feed for each spec. A current feed with an equal source stays.
fn update_status_feeds(
    mut current: Vec<StatusFeed>,
    specs: Vec<StatusFeedSpec>,
) -> Vec<StatusFeed> {
    specs
        .into_iter()
        .map(|spec| {
            let same_source = |feed: &StatusFeed| feed.spec.collector == spec.collector;
            match current.iter().position(same_source) {
                Some(index) => {
                    let mut feed = current.remove(index);
                    feed.spec = spec;
                    feed
                }
                None => StatusFeed::new(spec),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::build_status_feeds;

    const LOCAL: &str = "[[host]]\nname = 'Desk'\nsource = 'local'\n";
    const ALPHA: &str =
        "[[host]]\nname = 'Alpha'\nsource = 'glances'\nurl = 'http://127.0.0.1:1'\n";
    const LAPTOP: &str = "[[host]]\nname = 'Laptop'\nsource = 'glances'\n\
        url = 'http://127.0.0.1:3'\nfallback_device = 'laptop'\n";
    const PHONE: &str = "[[host]]\nname = 'Phone'\nsource = 'tailscale'\ndevice = 'phone'\n";
    const SERVICES: &str = "[uptime_kuma]\nurl = 'http://127.0.0.1:4'\nstatus_page = 'example'\n\
        [scrutiny]\nurl = 'http://127.0.0.1:5'\n[tailscale]\nshow_devices = true\n";

    fn edit_feeds(feeds: Vec<StatusFeed>, config: &str) -> Vec<StatusFeed> {
        let config = toml::from_str(config).unwrap();
        update_status_feeds(feeds, build_status_feeds(&config))
    }

    #[test]
    fn a_config_edit_restarts_only_the_feeds_with_another_source() {
        let config = format!("{LOCAL}{ALPHA}{LAPTOP}{PHONE}{SERVICES}");
        let all = [
            "Desk", "Alpha", "Laptop", "Phone", "Services", "AI Usage", "Disks", "Tailnet",
        ];
        let edited = |from: &str, to: &str| config.replace(from, to);
        for (edited, titles, fresh) in [
            (config.clone(), &all[..], &[][..]),
            (
                format!("{PHONE}{ALPHA}{LOCAL}"),
                &["Phone", "Alpha", "Desk", "AI Usage"],
                &[],
            ),
            (edited("127.0.0.1:1'", "127.0.0.1:10'"), &all, &["Alpha"]),
            (edited("'example'", "'other'"), &all, &["Services"]),
            (
                edited("'example'", "'example'\npoll_interval_seconds = 120"),
                &all,
                &["Services"],
            ),
            (
                format!("direct_metrics_http = true\n{config}"),
                &all,
                &["Alpha", "Laptop", "Services", "Disks"],
            ),
            (
                format!("{config}command = 'other-tailscale'\n"),
                &all,
                &["Laptop", "Phone", "Tailnet"],
            ),
            (
                format!("{config}[ai_usage.proxy]\nurl = 'http://127.0.0.1:6/usage'\n"),
                &all,
                &["AI Usage"],
            ),
        ] {
            let mut before = edit_feeds(Vec::new(), &config);
            for feed in &mut before {
                feed.record_feed_poll(Err(anyhow::anyhow!("no answer")));
            }
            let feeds = edit_feeds(before, &edited);
            let title = |feed: &StatusFeed| feed.spec.title.clone();
            assert_eq!(feeds.iter().map(title).collect::<Vec<_>>(), titles);
            let restarted = feeds.iter().filter(|feed| !feed.has_poll_result());
            assert_eq!(restarted.map(title).collect::<Vec<_>>(), fresh, "{edited}");
        }
    }

    #[test]
    fn title_and_show_btop_change_in_place() {
        let feeds = edit_feeds(Vec::new(), &format!("{LOCAL}{ALPHA}"));
        let ids = |feeds: &[StatusFeed]| feeds.iter().map(|feed| feed.id).collect::<Vec<_>>();
        let before = ids(&feeds);
        let config = format!("{LOCAL}show_btop = false\n{ALPHA}show_btop = true\n");
        let feeds = edit_feeds(feeds, &config.replace("Alpha", "Renamed"));
        assert_eq!(ids(&feeds), before);
        assert_eq!(feeds[1].spec.title, "Renamed");
        assert_eq!(
            [0, 1].map(|index| feeds[index].spec.show_btop),
            [false, true]
        );
    }
}
