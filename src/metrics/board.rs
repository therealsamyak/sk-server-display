//! Status board: polls every status feed on the GPUI background executor.
//!
//! The board emits [`StatusFeedUpdated`] when a reading or its freshness
//! changes, so only views that use that feed need to redraw.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::{
    metrics::collector::{DetailWatch, DetailWatchGuard},
    metrics::feed::{FeedId, StatusFeed},
    metrics::feed_spec::StatusFeedSpec,
    metrics::freshness::FeedFreshness,
    metrics::model::FeedData,
    metrics::{StatusCollector, agent_usage::UsageRange},
    startup::{StartupMilestone, log_startup_milestone},
    wallpaper::StatusCarousel,
};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};

/// Event: a feed's reading, history, error, or freshness changed.
#[derive(Clone, Copy, Debug)]
pub struct StatusFeedUpdated {
    pub feed: FeedId,
}

/// Poll state of one feed: when it next becomes due, and the running poll.
struct FeedPoll {
    due_at: Instant,
    task: Option<Task<()>>,
}

/// Status board model: all feeds and the poll loop.
pub struct StatusBoard {
    carousel: Entity<StatusCarousel>,
    feeds: Vec<StatusFeed>,
    polls: HashMap<FeedId, FeedPoll>,
    poll_timer: Option<(Instant, Task<()>)>,
    /// When polls paused, while no one can see the display.
    paused_at: Option<Instant>,
    _wake_subscription: Subscription,
}

impl StatusBoard {
    /// Creates the status board entity and starts the poll loop.
    pub fn start(
        specs: Vec<StatusFeedSpec>,
        carousel: Entity<StatusCarousel>,
        cx: &mut App,
    ) -> Entity<Self> {
        let board = cx.new(|cx: &mut Context<Self>| {
            let wake_subscription = cx.on_system_wake({
                let this = cx.weak_entity();
                move |cx| {
                    this.update(cx, |board, cx| board.refresh_all_feeds(cx))
                        .ok();
                }
            });
            Self {
                carousel,
                feeds: Vec::new(),
                polls: HashMap::new(),
                poll_timer: None,
                paused_at: None,
                _wake_subscription: wake_subscription,
            }
        });
        board.update(cx, |board, cx| board.apply_status_feeds(specs, cx));
        board
    }

    /// Changes the feeds to `specs`. A feed with the same source keeps its state
    /// and poll schedule. New feeds poll now, and polls of removed feeds end.
    pub fn apply_status_feeds(&mut self, mut specs: Vec<StatusFeedSpec>, cx: &mut Context<Self>) {
        for spec in &mut specs {
            if let StatusCollector::Usage(usage) = &mut spec.collector {
                usage.range = self.carousel.read(cx).config.ai_usage.range;
            }
        }
        self.feeds = update_status_feeds(std::mem::take(&mut self.feeds), specs);
        self.polls
            .retain(|id, _| self.feeds.iter().any(|feed| feed.id == *id));
        let now = Instant::now();
        for feed in &self.feeds {
            self.polls.entry(feed.id).or_insert(FeedPoll {
                due_at: now,
                task: None,
            });
        }
        self.poll_feeds(false, cx);
    }

    /// Show and save the usage range that the user selected.
    pub fn choose_usage_range(&mut self, range: UsageRange, cx: &mut Context<Self>) {
        if !self.show_usage_range(range, cx) {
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
    }

    /// Poll another usage range. Returns `false` if the board shows it already.
    pub fn show_usage_range(&mut self, range: UsageRange, cx: &mut Context<Self>) -> bool {
        let usage = self
            .feeds
            .iter_mut()
            .find_map(|feed| match &mut feed.spec.collector {
                StatusCollector::Usage(collector) => Some((feed.id, collector)),
                _ => None,
            });
        let Some((id, collector)) = usage.filter(|(_, collector)| collector.range != range) else {
            return false;
        };
        collector.range = range;
        // Keep the last reading and its freshness until the new range arrives.
        // Cancel the old completion so a slow response cannot replace the selected range.
        if let Some(poll) = self.polls.get_mut(&id) {
            poll.task = None;
        }
        self.refresh_feed(id, cx);
        cx.emit(StatusFeedUpdated { feed: id });
        true
    }

    /// Reads the processes and the core usage of a host while btop is open. The
    /// first sample comes from a poll now, without polling other hosts.
    pub fn watch_btop_samples(
        &mut self,
        id: FeedId,
        cx: &mut Context<Self>,
    ) -> Vec<DetailWatchGuard> {
        let Some(feed) = self.status_feed(id) else {
            return Vec::new();
        };
        let collector = &feed.spec.collector;
        let cores = collector.core_watch().map(DetailWatch::subscribe);
        let watches = collector.watch_processes().into_iter().chain(cores);
        let watches = watches.collect();
        self.refresh_feed(id, cx);
        watches
    }

    /// Reads the core usage of a host while a view shows it. The first view gets
    /// a poll now.
    pub fn watch_cores(&mut self, id: FeedId, cx: &mut Context<Self>) -> Option<DetailWatchGuard> {
        let cores = self.status_feed(id)?.spec.collector.core_watch()?;
        let first = !cores.active();
        let watch = cores.subscribe();
        if first {
            self.refresh_feed(id, cx);
        }
        Some(watch)
    }

    /// Stops the polls while no one can see the display. When they continue, each
    /// feed polls at once. A poll that already runs still ends.
    pub fn set_polls_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        if paused == self.paused_at.is_some() {
            return;
        }
        if paused {
            self.paused_at = Some(Instant::now());
            self.poll_timer = None;
        } else if let Some(paused_at) = self.paused_at.take() {
            for feed in &mut self.feeds {
                feed.resume_feed_polls(paused_at);
            }
            self.refresh_all_feeds(cx);
        }
    }

    fn refresh_feed(&mut self, id: FeedId, cx: &mut Context<Self>) {
        self.start_feed_poll(id, Instant::now(), cx);
        self.schedule_next_poll(cx);
    }

    /// Starts a poll of every feed now, unless one is already running. While
    /// polls are paused, the feeds poll when they continue.
    pub fn refresh_all_feeds(&mut self, cx: &mut Context<Self>) {
        self.poll_feeds(true, cx);
    }

    fn poll_feeds(&mut self, refresh_all: bool, cx: &mut Context<Self>) {
        if self.paused_at.is_some() {
            return;
        }
        let now = Instant::now();
        let due: Vec<_> = self
            .polls
            .iter()
            .filter(|(_, poll)| refresh_all || poll.due_at <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            self.start_feed_poll(id, now, cx);
        }
        self.schedule_next_poll(cx);
    }

    fn schedule_next_poll(&mut self, cx: &mut Context<Self>) {
        if self.paused_at.is_some() {
            return;
        }
        let due = self
            .polls
            .values()
            .filter_map(|poll| poll.task.is_none().then_some(poll.due_at))
            .min();
        if due == self.poll_timer.as_ref().map(|(at, _)| *at) {
            return;
        }
        self.poll_timer = due.map(|at| {
            let timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(at.saturating_duration_since(Instant::now()))
                    .await;
                if let Err(error) = this.update(cx, |board, cx| {
                    board.poll_timer = None;
                    board.poll_feeds(false, cx);
                }) {
                    log::debug!("poll timer ended with its status board: {error}");
                }
            });
            (at, timer)
        });
    }

    fn start_feed_poll(&mut self, id: FeedId, now: Instant, cx: &mut Context<Self>) {
        let feed = self.feeds.iter().find(|feed| feed.id == id);
        let Some((feed, poll)) = feed.zip(self.polls.get_mut(&id)) else {
            return;
        };
        if poll.task.is_some() {
            return;
        }
        poll.due_at = now + feed.spec.poll_interval;
        let collector = feed.spec.collector.clone();
        let fetch = cx.background_spawn(async move { collector.collect_status_reading() });
        poll.task = Some(cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |board, cx| {
                if let Some(poll) = board.polls.get_mut(&id) {
                    poll.task = None;
                }
                if record_feed_reply(&mut board.feeds, id, result) {
                    cx.emit(StatusFeedUpdated { feed: id });
                }
                if board.feeds.iter().all(StatusFeed::has_poll_result) {
                    log_startup_milestone(StartupMilestone::AllFeedsPolled);
                }
                board.schedule_next_poll(cx);
            })
            .ok();
        }));
    }

    /// All feeds in display order.
    pub fn status_feeds(&self) -> &[StatusFeed] {
        &self.feeds
    }

    /// The feed with this identity, or `None` after a configuration change removed it.
    pub fn status_feed(&self, id: FeedId) -> Option<&StatusFeed> {
        self.feeds.iter().find(|feed| feed.id == id)
    }

    /// Current freshness of one feed and the time until it changes without a poll.
    pub fn feed_freshness(&self, feed: &StatusFeed) -> (FeedFreshness, Option<Duration>) {
        feed.feed_freshness(feed.created_at.elapsed())
    }
}

impl EventEmitter<StatusFeedUpdated> for StatusBoard {}

/// Matches feeds to `specs` by source and returns them in the order of `specs`.
/// A matched feed keeps its collector and takes the title and `show_btop`.
fn update_status_feeds(
    mut current: Vec<StatusFeed>,
    mut specs: Vec<StatusFeedSpec>,
) -> Vec<StatusFeed> {
    // New Tailscale feeds share the reader of the feeds that stay.
    let shared_reader = current
        .iter_mut()
        .find_map(|feed| feed.spec.collector.tailscale_reader_mut().cloned());
    for spec in &mut specs {
        if let Some(reader) = spec.collector.tailscale_reader_mut()
            && let Some(shared) = &shared_reader
            && reader.runs_same_command(shared)
        {
            *reader = shared.clone();
        }
    }
    let mut take_feed = |spec: &StatusFeedSpec, same_title: bool| {
        let index = current.iter().position(|feed| {
            feed.spec.collector.reads_same_source(&spec.collector)
                && (!same_title || feed.spec.title == spec.title)
        })?;
        Some(current.remove(index))
    };
    // Cards can share a source, so an equal title goes before a renamed card.
    let mut kept: Vec<_> = specs.iter().map(|spec| take_feed(spec, true)).collect();
    for (feed, spec) in kept.iter_mut().zip(&specs) {
        if feed.is_none() {
            *feed = take_feed(spec, false);
        }
    }
    kept.into_iter()
        .zip(specs)
        .map(|(feed, spec)| match feed {
            Some(mut feed) => {
                feed.spec.title = spec.title;
                feed.spec.collector.copy_show_btop(&spec.collector);
                feed
            }
            None => StatusFeed::new(spec),
        })
        .collect()
}

/// Stores a poll result in its feed and reports whether the feed or its freshness
/// changed. A late reply of a removed feed changes nothing.
fn record_feed_reply(
    feeds: &mut [StatusFeed],
    id: FeedId,
    result: anyhow::Result<FeedData>,
) -> bool {
    let Some(feed) = feeds.iter_mut().find(|feed| feed.id == id) else {
        return false;
    };
    let running_for = feed.created_at.elapsed();
    let before = feed.feed_freshness(running_for).0;
    feed.record_feed_poll(result) || before != feed.feed_freshness(running_for).0
}

#[cfg(test)]
mod tests;
