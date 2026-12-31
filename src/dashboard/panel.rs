//! Feed panels: one status panel for each feed, drawn as its own GPUI view.
//!
//! Each panel is a cached view, as the Zed panes and docks are. GPUI reuses
//! the last drawing of a panel until the panel is notified: by a new poll
//! result of its feed, or by its redraw timer when its time-based text
//! changes.

use crate::dashboard::format::DisplayFormats;
use crate::dashboard::redraw::StatusRedrawTimer;
use crate::dashboard::theme::{Scale, StatusLayout, StatusTheme};
use crate::metrics::agent_usage::UsageRange;
use crate::metrics::{
    DetailWatchGuard, FeedData, FeedFreshness, FeedId, HostDetail, StatusBoard, StatusCollector,
    StatusFeed, StatusFeedUpdated,
};
use crate::platform::LocalBatteryStatus;
use crate::wallpaper::StatusStyle;
use gpui::{
    App, Context, Div, Entity, EventEmitter, Render, ScrollHandle, Subscription, WeakEntity,
    Window, div, prelude::*, px,
};
use std::time::Duration;
use time::OffsetDateTime;

mod disks;
mod frame;
mod host;
mod layout;
mod services;
mod tailnet;
mod usage;

pub(super) use host::{memory_and_disk, network_rates};
pub use layout::{MIN_EXPANDED_HEIGHT, expanded_panel_height, side_panel_height};

/// Line height of panel text, as a part of the text size.
pub const PANEL_LINE_HEIGHT: f32 = 1.25;

pub struct FeedPanelView {
    board: Entity<StatusBoard>,
    pub(super) feed: FeedId,
    mode: PanelMode,
    style: StatusStyle,
    battery: Option<Entity<LocalBatteryStatus>>,
    redraw: StatusRedrawTimer,
    _subscriptions: Vec<Subscription>,
}

enum PanelMode {
    /// The card in its column. It can list its failing services.
    Card {
        lists_failures: bool,
    },
    Expanded(ExpandedPanel),
}

struct ExpandedPanel {
    scroll: ScrollHandle,
    /// Day under the pointer in the usage chart.
    usage_day: Option<usize>,
    /// Keeps the core usage of a host up to date.
    _cores: Option<DetailWatchGuard>,
}

impl FeedPanelView {
    pub fn new(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions =
            vec![
                cx.subscribe(&board, |this, _, event: &StatusFeedUpdated, cx| {
                    if event.feed == this.feed {
                        cx.notify();
                    }
                }),
            ];
        subscriptions.extend(
            battery
                .as_ref()
                .map(|battery| cx.observe(battery, |_, _, cx| cx.notify())),
        );
        Self {
            board,
            feed,
            mode: PanelMode::Card {
                lists_failures: true,
            },
            style,
            battery,
            redraw: StatusRedrawTimer::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn new_expanded_panel(
        board: Entity<StatusBoard>,
        feed: FeedId,
        style: StatusStyle,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = PanelMode::Expanded(ExpandedPanel {
            scroll: ScrollHandle::new(),
            usage_day: None,
            _cores: board.update(cx, |board, cx| {
                board.watch_host_detail(feed, HostDetail::Cores, cx)
            }),
        });
        Self {
            mode,
            ..Self::new(board, feed, style, battery, cx)
        }
    }

    /// Draws the expanded card on the incoming page with its current scroll offset.
    pub fn new_incoming_detail(
        source: &Entity<Self>,
        style: StatusStyle,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = source.read(cx);
        let offset = source.expanded().map(|expanded| expanded.scroll.offset());
        let (board, battery) = (source.board.clone(), source.battery.clone());
        let panel = Self::new_expanded_panel(board, source.feed, style, battery, cx);
        if let Some((expanded, offset)) = panel.expanded().zip(offset) {
            expanded.scroll.set_offset(offset);
        }
        panel
    }

    fn expanded(&self) -> Option<&ExpandedPanel> {
        match &self.mode {
            PanelMode::Card { .. } => None,
            PanelMode::Expanded(expanded) => Some(expanded),
        }
    }

    /// Whether the expanded content is between its two scroll ends.
    pub fn detail_scrolls_further(&self) -> bool {
        self.expanded().is_some_and(|expanded| {
            let y = expanded.scroll.offset().y;
            y < px(0.) && y > -expanded.scroll.max_offset().y
        })
    }

    pub fn set_panel_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.style = style;
        cx.notify();
    }

    /// Show the failing services below the header, or only the header.
    pub fn set_lists_failures(&mut self, lists: bool, cx: &mut Context<Self>) {
        if let PanelMode::Card { lists_failures } = &mut self.mode
            && *lists_failures != lists
        {
            *lists_failures = lists;
            cx.notify();
        }
    }

    fn select_usage_day(&mut self, day: Option<usize>, cx: &mut Context<Self>) {
        if let PanelMode::Expanded(expanded) = &mut self.mode
            && expanded.usage_day != day
        {
            expanded.usage_day = day;
            cx.notify();
        }
    }
}

/// The user closed the expanded feed card.
pub struct FeedDetailsClosed;

impl EventEmitter<FeedDetailsClosed> for FeedPanelView {}

/// The user asked for the btop window of the expanded host card.
pub struct FeedBtopRequested;

impl EventEmitter<FeedBtopRequested> for FeedPanelView {}

impl Render for FeedPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = StatusLayout::from_status_window(window);
        let board = self.board.read(cx);
        // The view drops this panel right after its feed goes away.
        let Some(feed) = board.status_feed(self.feed) else {
            return div();
        };
        let (freshness, next_change) = feed.feed_freshness();
        if let Some(change) = next_change {
            self.redraw.redraw_after(change);
        }
        let theme = StatusTheme(self.style.palette);
        let stale = freshness == FeedFreshness::Stale;
        let card = FeedView {
            s: &|value| layout.scale(value),
            style: self.style,
            theme,
            values: if stale { theme.dimmed() } else { theme },
            feeds: board.status_feeds(),
            usage_range: board.usage_range(cx),
            feed,
            freshness,
            mode: &self.mode,
            battery: self.battery.as_ref().map(|battery| battery.read(cx)),
            redraw: &self.redraw,
            formats: *cx.global(),
            now: OffsetDateTime::now_utc(),
            panel: cx.weak_entity(),
        }
        .feed_card();
        self.redraw.schedule_status_redraw(cx);
        card
    }
}

/// What a feed panel shows, with the feed's freshness applied.
struct FeedView<'a> {
    s: Scale<'a>,
    style: StatusStyle,
    theme: StatusTheme,
    /// Colors of the readings. They are gray while the feed is stale.
    values: StatusTheme,
    feeds: &'a [StatusFeed],
    usage_range: UsageRange,
    feed: &'a StatusFeed,
    freshness: FeedFreshness,
    mode: &'a PanelMode,
    /// Battery of this computer, on its own host card.
    battery: Option<&'a LocalBatteryStatus>,
    /// Redraw timer of the panel. Age text asks it for a redraw.
    redraw: &'a StatusRedrawTimer,
    formats: DisplayFormats,
    now: OffsetDateTime,
    panel: WeakEntity<FeedPanelView>,
}

impl FeedView<'_> {
    fn feed_card(&self) -> Div {
        match (&self.feed.spec.collector, self.reading()) {
            (StatusCollector::Usage(_), Some(FeedData::Usage(reading))) => {
                usage::usage_panel(self, Some(reading))
            }
            (StatusCollector::Usage(_), _) => usage::usage_panel(self, None),
            (_, Some(FeedData::Host(host))) => host::host_panel(self, host),
            (_, Some(FeedData::HostPresence(host))) => host::presence_panel(self, host),
            (_, Some(FeedData::Services(services))) => services::services_panel(self, services),
            (_, Some(FeedData::Disks(volumes))) => disks::disks_panel(self, volumes),
            (_, Some(FeedData::Tailnet(devices))) => tailnet::tailnet_panel(self, devices),
            (_, Some(FeedData::Usage(_)) | None) => self.panel_without_data(),
        }
    }

    /// The reading to show. Offline feeds show none.
    fn reading(&self) -> Option<&FeedData> {
        shown_reading(self.feed, self.freshness)
    }

    /// Color of a value in a text. Marks of an old reading are fainter.
    fn value_text(&self, color: gpui::Hsla) -> gpui::Hsla {
        if self.freshness == FeedFreshness::Stale {
            self.theme.muted()
        } else {
            color
        }
    }

    /// Age of a wall-clock time, such as `4s ago`.
    fn ago(&self, at: OffsetDateTime) -> String {
        let age = Duration::try_from(self.now - at).unwrap_or_default();
        format!("{} ago", self.redraw.status_age_text(age))
    }

    /// Event handler that changes the panel.
    fn on_panel<E: 'static, F>(&self, change: F) -> impl Fn(&E, &mut Window, &mut App) + use<E, F>
    where
        F: Fn(&mut FeedPanelView, &E, &mut Context<FeedPanelView>) + 'static,
    {
        let panel = self.panel.clone();
        move |event, _, cx| {
            // An error means that the card is closed.
            panel.update(cx, |panel, cx| change(panel, event, cx)).ok();
        }
    }
}

/// The latest reading of a feed that is not offline.
pub(super) fn shown_reading(feed: &StatusFeed, freshness: FeedFreshness) -> Option<&FeedData> {
    feed.latest_reading()
        .filter(|_| freshness != FeedFreshness::Offline)
}
