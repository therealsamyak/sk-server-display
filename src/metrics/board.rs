//! Status board: polls every status feed on the GPUI background executor.
//!
//! The board emits [`StatusFeedUpdated`] when a reading or its freshness
//! changes, so only views that use that feed need to redraw.

use std::time::{Duration, Instant};

use crate::{
    metrics::agent_usage::UsageSource,
    metrics::config::StatusFeedSpec,
    metrics::feed::StatusFeed,
    metrics::freshness::FeedFreshness,
    startup::{StartupMilestone, log_startup_milestone},
};
use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Subscription, Task};

/// Event: a feed's reading, history, error, or freshness changed.
#[derive(Clone, Copy, Debug)]
pub struct StatusFeedUpdated {
    /// Index of the feed in [`StatusBoard::status_feeds`].
    pub index: usize,
}

/// Poll state of one feed: when it next becomes due, and the running poll.
struct FeedPoll {
    due_at: Instant,
    task: Option<Task<()>>,
}

/// Status board model: all feeds and the poll loop.
pub struct StatusBoard {
    feeds: Vec<StatusFeed>,
    polls: Vec<FeedPoll>,
    started_at: Instant,
    poll_timer: Option<(Instant, Task<()>)>,
    usage_source: Option<UsageSource>,
    _wake_subscription: Subscription,
}

impl StatusBoard {
    /// Creates the status board entity and starts the poll loop.
    pub fn start(
        specs: Vec<StatusFeedSpec>,
        usage_source: Option<UsageSource>,
        cx: &mut App,
    ) -> Entity<Self> {
        let board = cx.new(|cx: &mut Context<Self>| {
            let started_at = Instant::now();
            let wake_subscription = cx.on_system_wake({
                let this = cx.weak_entity();
                move |cx| {
                    this.update(cx, |board, cx| board.refresh_all_feeds(cx))
                        .ok();
                }
            });
            Self {
                polls: specs
                    .iter()
                    .map(|_| FeedPoll {
                        due_at: started_at,
                        task: None,
                    })
                    .collect(),
                feeds: specs.into_iter().map(StatusFeed::new).collect(),
                started_at,
                poll_timer: None,
                usage_source,
                _wake_subscription: wake_subscription,
            }
        });
        board.update(cx, |board, cx| board.poll_feeds(false, cx));
        board
    }

    /// Starts a poll of every feed now, unless one is already running.
    pub fn refresh_all_feeds(&mut self, cx: &mut Context<Self>) {
        self.poll_feeds(true, cx);
    }

    fn poll_feeds(&mut self, refresh_all: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        for index in 0..self.polls.len() {
            if refresh_all || self.polls[index].due_at <= now {
                self.start_feed_poll(index, now, cx);
            }
        }
        self.schedule_next_poll(cx);
    }

    fn schedule_next_poll(&mut self, cx: &mut Context<Self>) {
        let due = self
            .polls
            .iter()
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

    fn start_feed_poll(&mut self, index: usize, now: Instant, cx: &mut Context<Self>) {
        let poll = &mut self.polls[index];
        if poll.task.is_some() {
            return;
        }
        poll.due_at = now + self.feeds[index].spec.poll_interval;
        let collector = self.feeds[index].spec.collector.clone();
        let fetch = cx.background_spawn(async move { collector.collect_status_reading() });
        poll.task = Some(cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |board, cx| {
                board.polls[index].task = None;
                let feed = &mut board.feeds[index];
                let running_for = board.started_at.elapsed();
                let before = feed.feed_freshness(running_for).0;
                let changed = feed.record_feed_poll(result);
                if changed || before != feed.feed_freshness(running_for).0 {
                    cx.emit(StatusFeedUpdated { index });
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

    /// Usage source that the user chose on the card at `index`, on every page and window.
    pub fn choose_usage_source(
        &mut self,
        index: usize,
        source: UsageSource,
        cx: &mut Context<Self>,
    ) {
        self.usage_source = Some(source);
        cx.emit(StatusFeedUpdated { index });
    }

    pub fn chosen_usage_source(&self) -> Option<UsageSource> {
        self.usage_source
    }

    /// Current freshness of one feed and the time until it changes without a poll.
    pub fn feed_freshness(&self, feed: &StatusFeed) -> (FeedFreshness, Option<Duration>) {
        feed.feed_freshness(self.started_at.elapsed())
    }
}

impl EventEmitter<StatusFeedUpdated> for StatusBoard {}
