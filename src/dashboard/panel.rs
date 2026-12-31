//! Feed panels: one status panel for each feed, drawn as its own GPUI view.
//!
//! Each panel is a cached view, as the Zed panes and docks are. GPUI reuses
//! the last drawing of a panel until the panel is notified: by a new poll
//! result of its feed, or by its redraw timer when its time-based text
//! changes.

use crate::dashboard::format::DisplayFormats;
use crate::dashboard::redraw::StatusRedrawTimer;
use crate::dashboard::theme::{Scale, StatusLayout};
use crate::metrics::{
    DetailWatchGuard, FeedData, FeedFreshness, FeedId, HostDetail, StatusBoard, StatusCollector,
    StatusFeed, StatusFeedUpdated,
};
use crate::platform::{BatteryLabelChanged, LocalBatteryStatus};
use crate::wallpaper::StatusStyle;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, Render, ScrollHandle, Subscription, WeakEntity,
    Window, div,
};
use std::time::Duration;
use time::OffsetDateTime;

mod failing_services;
mod frame;
mod host;
mod layout;
mod lists;
mod metrics;
mod tailnet_rows;
#[cfg(test)]
mod tailnet_tests;
mod usage;

pub(super) use tailnet_rows::CardedTailnetDevices;

use host::{HostSummary, host_panel, presence_panel};
#[cfg(test)]
use layout::list_panel_height;
pub use layout::{MIN_EXPANDED_HEIGHT, expanded_panel_height, side_panel_height};
use lists::{disks_panel, services_panel, tailnet_panel};
use usage::usage_panel;

/// Line height of panel text, as a part of the text size.
pub const PANEL_LINE_HEIGHT: f32 = 1.25;

pub struct FeedPanelView {
    board: Entity<StatusBoard>,
    pub(super) feed: FeedId,
    detail_scroll: Option<ScrollHandle>,
    style: StatusStyle,
    last_live_summary: Option<HostSummary>,
    /// Whether the collapsed card lists its failing services.
    lists_failures: bool,
    battery: Option<Entity<LocalBatteryStatus>>,
    /// Day under the pointer in the expanded usage chart.
    usage_day: Option<usize>,
    redraw: StatusRedrawTimer,
    _subscription: Subscription,
    _battery_subscription: Option<Subscription>,
    /// Core usage of the expanded host card.
    _cores: Option<DetailWatchGuard>,
}

impl FeedPanelView {
    /// Create a collapsed panel for a feed in the board.
    pub fn new(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&board, |this, board, event: &StatusFeedUpdated, cx| {
            if event.feed != this.feed {
                return;
            }
            let board = board.read(cx);
            if let Some(shown) = &this.last_live_summary
                && let Some(feed) = board.status_feed(this.feed)
                && feed.feed_freshness().0 == FeedFreshness::Live
                && let Some(FeedData::Host(host)) = feed.latest_reading()
                && *shown == HostSummary::from_metrics(host)
            {
                return;
            }
            cx.notify();
        });
        let battery_subscription = battery
            .as_ref()
            .map(|battery| cx.subscribe(battery, |_, _, _: &BatteryLabelChanged, cx| cx.notify()));
        Self {
            board,
            feed,
            detail_scroll: None,
            style,
            last_live_summary: None,
            lists_failures: true,
            battery,
            usage_day: None,
            redraw: StatusRedrawTimer::default(),
            _subscription: subscription,
            _battery_subscription: battery_subscription,
            _cores: None,
        }
    }

    /// Set the style that belongs to the wallpaper shown in this window.
    pub fn set_panel_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.style = style;
        cx.notify();
    }

    /// Show the failing services below the header, or only the header.
    pub fn set_lists_failures(&mut self, lists_failures: bool, cx: &mut Context<Self>) {
        if self.lists_failures != lists_failures {
            self.lists_failures = lists_failures;
            cx.notify();
        }
    }

    /// Create an expanded view of a host or service feed.
    pub fn new_expanded_panel(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let cores = board.update(cx, |board, cx| {
            board.watch_host_detail(feed, HostDetail::Cores, cx)
        });
        let mut panel = Self::new(board, feed, style, None, cx);
        panel._cores = cores;
        panel.detail_scroll = Some(ScrollHandle::new());
        panel._battery_subscription = battery
            .as_ref()
            .map(|battery| cx.observe(battery, |_, _, cx| cx.notify()));
        panel.battery = battery;
        panel
    }

    /// Draws the expanded card on the incoming page with its current scroll offset.
    pub fn new_incoming_detail(
        source: &Entity<Self>,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = source.read(cx);
        let offset = source.detail_scroll.as_ref().map(ScrollHandle::offset);
        let panel = Self::new_expanded_panel(
            source.board.clone(),
            source.feed,
            style,
            source.battery.clone(),
            cx,
        );
        if let Some((offset, incoming)) = offset.zip(panel.detail_scroll.as_ref()) {
            incoming.set_offset(offset);
        }
        panel
    }
}

/// The user closed the expanded feed card.
#[derive(Clone, Copy)]
pub struct FeedDetailsClosed;

impl EventEmitter<FeedDetailsClosed> for FeedPanelView {}

/// The user asked for the btop window of the expanded host card.
#[derive(Clone, Copy)]
pub struct FeedBtopRequested;

impl EventEmitter<FeedBtopRequested> for FeedPanelView {}

impl Render for FeedPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let s: Scale = &|value| layout.scale(value);
        let expanded = self.detail_scroll.is_some();
        let close_details = expanded.then(|| cx.weak_entity());
        let panel = {
            let board = self.board.read(cx);
            // The view drops this panel right after its feed goes away.
            let Some(feed) = board.status_feed(self.feed) else {
                return div();
            };
            let (freshness, next_change) = feed.feed_freshness();
            if let Some(change) = next_change {
                self.redraw.redraw_after(change);
            }
            let view = FeedView {
                feed,
                style: self.style,
                freshness,
                redraw: &self.redraw,
                formats: *cx.global(),
                now: OffsetDateTime::now_utc(),
                close_details,
                detail_scroll: self.detail_scroll.as_ref(),
            };
            self.last_live_summary = match view.reading() {
                Some(FeedData::Host(host))
                    if !expanded && view.freshness == FeedFreshness::Live =>
                {
                    Some(HostSummary::from_metrics(host))
                }
                _ => None,
            };
            match &feed.spec.collector {
                StatusCollector::Glances(_) | StatusCollector::Local => {
                    let battery = self
                        .battery
                        .as_ref()
                        .map(|battery| battery.read(cx).battery_reading());
                    host_panel(s, &view, battery)
                }
                // The card of a Tailscale host is always one collapsed
                // host card high, in each arrangement.
                StatusCollector::TailnetHost(_) => presence_panel(s, &view, true),
                StatusCollector::Kuma(_) => services_panel(s, &view, self.lists_failures),
                StatusCollector::Scrutiny(_) => disks_panel(s, &view),
                StatusCollector::Tailscale(_) => {
                    let carded = CardedTailnetDevices::from_status_feeds(board.status_feeds());
                    tailnet_panel(s, &view, &carded)
                }
                StatusCollector::Usage(_) => {
                    usage_panel(s, &view, board.usage_range(cx), self.usage_day)
                }
            }
        };
        self.redraw.schedule_status_redraw(cx);
        panel
    }
}

/// What a feed panel shows, with the feed's freshness applied.
struct FeedView<'a> {
    feed: &'a StatusFeed,
    style: StatusStyle,
    freshness: FeedFreshness,
    /// Redraw timer of the panel. Age text asks it for a redraw.
    redraw: &'a StatusRedrawTimer,
    formats: DisplayFormats,
    now: OffsetDateTime,
    close_details: Option<WeakEntity<FeedPanelView>>,
    detail_scroll: Option<&'a ScrollHandle>,
}

impl FeedView<'_> {
    /// `true` when the panel must show values in gray.
    fn dim(&self) -> bool {
        matches!(
            self.freshness,
            FeedFreshness::Stale | FeedFreshness::Offline
        )
    }

    /// The reading to show. Offline feeds show none.
    fn reading(&self) -> Option<&FeedData> {
        match self.freshness {
            FeedFreshness::Offline => None,
            _ => self.feed.latest_reading(),
        }
    }

    /// Age of a wall-clock time, such as `4s ago`.
    fn ago(&self, at: OffsetDateTime) -> String {
        let age = Duration::try_from(self.now - at).unwrap_or_default();
        format!("{} ago", self.redraw.status_age_text(age))
    }
}
