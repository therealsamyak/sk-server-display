//! Feed panels: one status panel for each feed, drawn as its own GPUI view.
//!
//! Each panel is a cached view, as the Zed panes and docks are. GPUI reuses
//! the last drawing of a panel until the panel is notified: by a new poll
//! result of its feed, or by its redraw timer when its time-based text
//! changes.

use std::time::Duration;

use time::OffsetDateTime;

use crate::dashboard::status_elements::{
    centered_row, end_cell, outlined_panel_button, panel_button, status_column, status_meter,
    status_text,
};
use crate::{
    dashboard::status_format::{
        format_status_bytes, format_status_uptime, format_status_usage, status_percent_text,
        status_rate_text,
    },
    dashboard::status_graph::{cpu_graph, network_graph},
    dashboard::status_redraw::StatusRedrawTimer,
    dashboard::status_service_history::{
        service_history_strip, service_state_color, service_summary_strip,
    },
    dashboard::status_theme::{
        HOST_CARD_HEIGHT, Scale, StatusLayout, StatusTheme, threshold_color,
    },
    metrics::FeedFreshness,
    metrics::StatusCollector,
    metrics::{
        DiskHealth, DiskState, FeedData, HostMetrics, HostPresence, ServiceHealth, ServiceState,
        TailnetDevice,
    },
    metrics::{HostHistory, StatusFeed},
    metrics::{StatusBoard, StatusFeedUpdated},
    platform::{BatteryLabelChanged, BatteryReading, LocalBatteryStatus},
    wallpaper::StatusStyle,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FontWeight, Hsla, IntoElement,
    Render, ScrollHandle, Subscription, WeakEntity, Window, div, prelude::*, relative,
};

mod status_tailnet_rows;
#[cfg(test)]
mod status_tailnet_tests;

pub(super) use status_tailnet_rows::CardedTailnetDevices;

/// Feed panel view: the status panel of one feed.
pub struct FeedPanelView {
    board: Entity<StatusBoard>,
    index: usize,
    detail_scroll: Option<ScrollHandle>,
    style: StatusStyle,
    /// Devices with their own host card. The tailnet panel leaves them out.
    carded: CardedTailnetDevices,
    last_live_summary: Option<HostSummary>,
    battery: Option<Entity<LocalBatteryStatus>>,
    redraw: StatusRedrawTimer,
    _subscription: Subscription,
    _battery_subscription: Option<Subscription>,
}

impl FeedPanelView {
    /// Create a collapsed panel for a feed in the board.
    pub fn new_feed_panel(
        board: Entity<StatusBoard>,
        index: usize,
        style: StatusStyle,
        carded: CardedTailnetDevices,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&board, |this, board, event: &StatusFeedUpdated, cx| {
            if event.index != this.index {
                return;
            }
            let board = board.read(cx);
            let feed = &board.status_feeds()[this.index];
            if let Some(shown) = &this.last_live_summary
                && board.feed_freshness(feed) == FeedFreshness::Live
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
            index,
            detail_scroll: None,
            style,
            carded,
            last_live_summary: None,
            battery,
            redraw: StatusRedrawTimer::default(),
            _subscription: subscription,
            _battery_subscription: battery_subscription,
        }
    }

    /// Set the style that belongs to the wallpaper shown in this window.
    pub fn set_panel_style(&mut self, style: StatusStyle, cx: &mut Context<Self>) {
        self.style = style;
        cx.notify();
    }

    /// Create an expanded view of a host or service feed.
    pub fn new_expanded_panel(
        board: Entity<StatusBoard>,
        index: usize,
        style: StatusStyle,
        battery: Option<Entity<LocalBatteryStatus>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self::new_feed_panel(
            board,
            index,
            style,
            CardedTailnetDevices::default(),
            None,
            cx,
        );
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
            source.index,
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
            let feed = &board.status_feeds()[self.index];
            if let Some(change) = board.next_freshness_change(feed) {
                self.redraw.redraw_after(change);
            }
            let view = FeedView {
                feed,
                style: self.style,
                freshness: board.feed_freshness(feed),
                redraw: &self.redraw,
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
                StatusCollector::Glances(_) | StatusCollector::Local(_) => {
                    let battery = self
                        .battery
                        .as_ref()
                        .map(|battery| battery.read(cx).battery_reading());
                    host_panel(s, &view, battery)
                }
                // The card of a Tailscale host is always one collapsed
                // host card high, in each arrangement.
                StatusCollector::TailnetHost(_) => presence_panel(s, &view, true),
                StatusCollector::Kuma(_) => services_panel(s, &view),
                StatusCollector::Scrutiny(_) => disks_panel(s, &view),
                StatusCollector::Tailscale(_) => tailnet_panel(s, &view, &self.carded),
            }
        };
        self.redraw.schedule_status_redraw(cx);
        panel
    }
}

/// Line height of panel text, as a part of the text size.
pub const PANEL_LINE_HEIGHT: f32 = 1.25;

/// Height of the card title row. Header buttons match it, so a button
/// does not make the row taller than its title text.
const TITLE_ROW_HEIGHT: f32 = 17. * PANEL_LINE_HEIGHT;

/// Height of the collapsed Services header, including the inline history strip.
const SERVICE_SUMMARY_HEIGHT: f32 = 56.;
const DETAIL_FRAME_PADDING: f32 = 16.;
const DETAIL_FRAME_GAP: f32 = 12.;
const HOST_DETAIL_GAP: f32 = 8.;
const HOST_LABEL_SIZE: f32 = 13.;
const HOST_METRIC_SIZE: f32 = 14.;
const HOST_CPU_HISTORY_HEIGHT: f32 = 40.;
const HOST_NETWORK_HISTORY_HEIGHT: f32 = 48.;
const CORE_GRID_ROW_GAP: f32 = 6.;
// Frame, title, two chart labels and plots, then the memory and disk rows.
const HOST_DETAIL_BASE_HEIGHT: f32 = 2.
    + 2. * DETAIL_FRAME_PADDING
    + TITLE_ROW_HEIGHT
    + DETAIL_FRAME_GAP
    + 2. * HOST_LABEL_SIZE * PANEL_LINE_HEIGHT
    + HOST_CPU_HISTORY_HEIGHT
    + HOST_NETWORK_HISTORY_HEIGHT
    + 2. * HOST_METRIC_SIZE * PANEL_LINE_HEIGHT
    + 5. * HOST_DETAIL_GAP;

/// Height of an expanded feed card within its column.
pub fn expanded_panel_height(feed: &StatusFeed, layout: StatusLayout) -> f32 {
    let height = match (&feed.spec.collector, feed.latest_reading()) {
        (StatusCollector::Kuma(_), Some(FeedData::Services(services))) => {
            list_panel_height(services.len())
        }
        (StatusCollector::Kuma(_), _) => 144.,
        (
            collector @ (StatusCollector::Local(_) | StatusCollector::Glances(_)),
            Some(FeedData::Host(host)),
        ) => {
            let core_rows = host
                .core_percents
                .len()
                .div_ceil(core_grid_columns(&host.core_percents));
            let core_height = if core_rows > 0 {
                HOST_DETAIL_GAP
                    + core_rows as f32 * HOST_LABEL_SIZE * PANEL_LINE_HEIGHT
                    + (core_rows - 1) as f32 * CORE_GRID_ROW_GAP
            } else {
                0.
            };
            let battery_height = if matches!(collector, StatusCollector::Local(_)) {
                HOST_DETAIL_GAP + HOST_LABEL_SIZE * PANEL_LINE_HEIGHT
            } else {
                0.
            };
            HOST_DETAIL_BASE_HEIGHT + battery_height + core_height
        }
        _ => 368.,
    };
    height.min(layout.panel_area)
}

/// Height of a list panel with `rows` rows, in design pixels: border,
/// padding, title row, gap, rows, and the gaps between rows.
fn list_panel_height(rows: usize) -> f32 {
    let title = 17. * PANEL_LINE_HEIGHT;
    let body = if rows == 0 {
        40.
    } else {
        rows as f32 * 14. * PANEL_LINE_HEIGHT + (rows - 1) as f32 * 8.
    };
    2. + 2. * 16. + title + 12. + body + 4.
}

/// Height of the panel of `feed` in a side column, in design pixels.
/// `carded` lists the devices that the tailnet panel leaves out.
pub fn side_panel_height(feed: &StatusFeed, carded: &CardedTailnetDevices) -> f32 {
    let rows = match (&feed.spec.collector, feed.latest_reading()) {
        (collector, _) if collector.is_host_collector() => return HOST_CARD_HEIGHT,
        (StatusCollector::Kuma(_), _) => return SERVICE_SUMMARY_HEIGHT,
        (_, Some(FeedData::Disks(disks))) => disks.len(),
        (_, Some(FeedData::Tailnet(devices))) => carded.visible_devices(devices).count(),
        _ => 0,
    };
    list_panel_height(rows)
}

/// What a feed panel shows, with the feed's freshness applied.
struct FeedView<'a> {
    feed: &'a StatusFeed,
    style: StatusStyle,
    freshness: FeedFreshness,
    /// Redraw timer of the panel. Age text asks it for a redraw.
    redraw: &'a StatusRedrawTimer,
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

/// Panel frame: title, one header fact or the freshness state, and body.
fn feed_panel(
    s: Scale,
    view: &FeedView,
    header_fact: Option<String>,
    body: AnyElement,
    compact: bool,
) -> Div {
    let theme = StatusTheme(view.style.palette);
    let (padding, gap) = if compact {
        (12., 8.)
    } else {
        (DETAIL_FRAME_PADDING, DETAIL_FRAME_GAP)
    };
    let (state_text, state_color) = match view.freshness {
        FeedFreshness::Waiting => (Some("connecting".to_string()), theme.info()),
        FeedFreshness::Live => (header_fact, theme.muted()),
        FeedFreshness::Stale => (
            view.feed
                .last_success_age()
                .map(|age| format!("stale {}", view.redraw.status_age_text(age))),
            theme.warn(),
        ),
        FeedFreshness::Offline => (Some("offline".to_string()), theme.bad()),
    };
    let kind = view.style.kind;
    let border = match view.freshness {
        FeedFreshness::Stale => theme.warn().opacity(0.7),
        FeedFreshness::Offline => theme.bad().opacity(0.7),
        _ => theme.panel_border(),
    };
    let spec = &view.feed.spec;
    let show_source =
        view.close_details.is_some() && !matches!(spec.collector, StatusCollector::Kuma(_));
    let history = match view.reading() {
        Some(FeedData::Services(services)) if compact && !services.is_empty() => {
            Some(service_summary_strip(s, theme, services, view.dim()))
        }
        _ => None,
    };
    let open_btop = view
        .close_details
        .as_ref()
        .filter(|_| {
            spec.collector.shows_host_btop() && matches!(view.reading(), Some(FeedData::Host(_)))
        })
        .map(|panel| {
            let button = panel_button(s, "open-btop", TITLE_ROW_HEIGHT);
            outlined_panel_button(button, theme, s(kind.radius))
                .on_click(detail_click(panel.clone(), FeedBtopRequested))
                .child("btop")
        });
    let close = view.close_details.as_ref().map(|panel| {
        panel_button(s, "collapse-feed-card", TITLE_ROW_HEIGHT)
            .justify_center()
            .hover(|button| button.underline())
            .on_click(detail_click(panel.clone(), FeedDetailsClosed))
            .child("Done")
    });
    let header = centered_row()
        .gap(s(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(kind.title_family)
                .text_size(s(17.))
                .when(kind.title_semibold, |title| {
                    title.font_weight(FontWeight::SEMIBOLD)
                })
                .truncate()
                .child(spec.title.clone()),
        )
        .children(show_source.then(|| {
            status_text(s(13.), theme.muted())
                .flex_none()
                .child(spec.source)
        }))
        .children(history)
        .children(state_text.map(|text| {
            status_text(s(14.), state_color)
                .min_w_0()
                .truncate()
                .child(text)
        }))
        .children(open_btop)
        .children(close);
    let mut background = theme.panel();
    if view.close_details.is_some() {
        background.a = 1.;
    }
    status_column()
        .size_full()
        .gap(s(gap))
        .p(s(padding))
        .rounded(s(kind.radius))
        .bg(background)
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(header)
        .child(body)
}

fn detail_click<E: Clone + 'static>(
    panel: WeakEntity<FeedPanelView>,
    event: E,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static
where
    FeedPanelView: EventEmitter<E>,
{
    move |_, _, cx| {
        if let Err(error) = panel.update(cx, |_, cx| cx.emit(event.clone())) {
            log::debug!("feed details already closed: {error:#}");
        }
    }
}

/// Body for a feed without data: waiting, or offline with the error.
/// A compact card has room for one line under its title, and its header
/// already says connecting or offline, so it shows only the poll error.
fn empty_body(s: Scale, view: &FeedView, compact: bool) -> AnyElement {
    let theme = StatusTheme(view.style.palette);
    if compact && let Some(error) = compact_poll_error(s, view) {
        return error.into_any_element();
    }
    let text = match view.freshness {
        FeedFreshness::Offline => "No data",
        _ => "Waiting for data",
    };
    status_column()
        .flex_1()
        .justify_center()
        .gap(s(4.))
        .child(status_text(s(16.), theme.muted()).child(text))
        .children(
            view.feed
                .last_poll_error()
                .map(|error| status_text(s(13.), theme.faint()).child(error.to_string())),
        )
        .into_any_element()
}

/// Last poll error of a compact card without data, on one line. The line
/// cuts the start of a long error, as the end names the cause.
fn compact_poll_error(s: Scale, view: &FeedView) -> Option<Div> {
    let theme = StatusTheme(view.style.palette);
    view.feed.last_poll_error().map(|error| {
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_start()
            .text_size(s(13.))
            .text_color(theme.muted())
            .child(error.split_whitespace().collect::<Vec<_>>().join(" "))
    })
}

fn value_color(theme: StatusTheme, dim: bool) -> Hsla {
    if dim { theme.muted() } else { theme.text() }
}

fn meter(theme: StatusTheme, s: Scale, fraction: Option<f32>, height: f32, dim: bool) -> Div {
    let fraction = fraction.map(|f| f.clamp(0.0, 1.0));
    let color = match (fraction, dim) {
        (_, true) | (None, _) => theme.faint(),
        (Some(fraction), false) => threshold_color(theme, fraction),
    };
    status_meter(theme, s(height), fraction.unwrap_or(0.0), color)
}

fn metric_row(
    theme: StatusTheme,
    s: Scale,
    label: &str,
    fraction: Option<f32>,
    value: String,
    dim: bool,
) -> Div {
    centered_row()
        .gap(s(12.))
        .text_size(s(HOST_METRIC_SIZE))
        .child(
            div()
                .w(s(48.))
                .flex_none()
                .text_color(theme.muted())
                .child(label.to_string()),
        )
        .child(meter(theme, s, fraction, 6., dim))
        .child(
            end_cell(s(152.))
                .flex_none()
                .text_color(value_color(theme, dim))
                .child(value),
        )
}

/// Per-core usage in a grid of small meters.
fn core_grid_columns(cores: &[f32]) -> usize {
    if cores.len() > 8 { 4 } else { 2 }
}

fn core_grid(theme: StatusTheme, s: Scale, cores: &[f32], dim: bool) -> Div {
    div()
        .grid()
        .grid_cols(core_grid_columns(cores) as u16)
        .gap_x(s(12.))
        .gap_y(s(CORE_GRID_ROW_GAP))
        .text_size(s(HOST_LABEL_SIZE))
        .children(cores.iter().enumerate().map(|(index, percent)| {
            centered_row()
                .gap(s(4.))
                .child(
                    div()
                        .w(s(16.))
                        .flex_none()
                        .text_color(theme.faint())
                        .child(index.to_string()),
                )
                .child(meter(theme, s, Some(percent / 100.0), 4., dim))
                .child(
                    end_cell(s(34.))
                        .flex_none()
                        .text_color(theme.muted())
                        .child(format!("{percent:.0}%")),
                )
        }))
}

fn host_panel(s: Scale, view: &FeedView, battery: Option<Option<&BatteryReading>>) -> Div {
    let detail = view.detail_scroll.is_some();
    let theme = StatusTheme(view.style.palette);
    let battery_label = battery
        .flatten()
        .filter(|_| !detail)
        .map(|reading| host_battery_label(s, theme, reading));
    let host = match view.reading() {
        Some(FeedData::Host(host)) => host,
        Some(FeedData::HostPresence(_)) => return presence_panel(s, view, !detail),
        _ => {
            let (body, empty) = match (detail, battery_label) {
                (true, _) => (empty_body(s, view, false), false),
                (false, Some(label)) => (label.into_any_element(), false),
                (false, None) => match compact_poll_error(s, view) {
                    Some(error) => (error.into_any_element(), false),
                    None => (div().into_any_element(), true),
                },
            };
            return feed_panel(s, view, None, body, !detail)
                .when(empty, |panel| panel.justify_center().gap_0());
        }
    };
    if let Some(scroll) = view.detail_scroll {
        let body = host_body(
            theme,
            s,
            host,
            view.feed.host_history(),
            view.dim(),
            battery,
            scroll,
        );
        return feed_panel(s, view, None, body.into_any_element(), false);
    }
    let HostSummary { uptime, values } = HostSummary::from_metrics(host);
    let status = if battery.is_some() {
        battery_label
    } else {
        (view.freshness == FeedFreshness::Live).then(|| {
            centered_row()
                .gap(s(10.))
                .text_color(theme.text())
                .child(status_dot(s, theme.ok()))
                .child("online")
        })
    };
    let body = host_summary(theme, s, status, values, view.dim());
    feed_panel(s, view, uptime, body.into_any_element(), true)
}

fn host_battery_label(s: Scale, theme: StatusTheme, reading: &BatteryReading) -> Div {
    div()
        .truncate()
        .text_size(s(13.))
        .text_color(theme.text())
        .child(reading.label.clone())
}

fn battery_details(s: Scale, theme: StatusTheme, reading: Option<&BatteryReading>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(s(12.))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("Battery"))
        .child(reading.map_or_else(|| "Unavailable".into(), |battery| battery.label.clone()))
        .children(reading.and_then(|battery| battery.net_watts).map(|watts| {
            div()
                .whitespace_nowrap()
                .child(format!("Net {watts:+.1} W"))
        }))
        .children(reading.filter(|battery| battery.on_battery).map(|battery| {
            let estimate = battery.remaining_seconds.map_or_else(
                || "Estimate unavailable".into(),
                |seconds| {
                    if seconds < 60 {
                        "<1m left".into()
                    } else {
                        format!("{} left", format_status_uptime(seconds))
                    }
                },
            );
            div().whitespace_nowrap().child(estimate)
        }))
}

/// Text shown by the compact host card, independent of its full metric history.
#[derive(PartialEq, Eq)]
struct HostSummary {
    uptime: Option<String>,
    values: [String; 3],
}

impl HostSummary {
    fn from_metrics(host: &HostMetrics) -> Self {
        let percent = |part: Option<u64>, total: Option<u64>| {
            part.zip(total).filter(|(_, total)| *total > 0).map_or_else(
                || "—".into(),
                |(part, total)| format!("{:.0}%", part as f64 / total as f64 * 100.),
            )
        };
        Self {
            uptime: host
                .uptime_seconds
                .map(|up| format!("up {}", format_status_uptime(up))),
            values: [
                status_percent_text(host.cpu_percent),
                percent(host.memory_used_bytes, host.memory_total_bytes),
                percent(host.disk_used_bytes, host.disk_total_bytes),
            ],
        }
    }
}

fn host_summary(
    theme: StatusTheme,
    s: Scale,
    status: Option<Div>,
    values: [String; 3],
    dim: bool,
) -> Div {
    centered_row()
        .gap(s(8.))
        .text_size(s(13.))
        .child(div().flex_1().min_w_0().children(status))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(s(8.))
                .whitespace_nowrap()
                .children(
                    ["CPU", "Mem", "Disk"]
                        .into_iter()
                        .zip(values)
                        .map(|(label, value)| {
                            centered_row()
                                .gap(s(4.))
                                .child(div().text_color(theme.muted()).child(label))
                                .child(div().text_color(value_color(theme, dim)).child(value))
                        }),
                ),
        )
}

fn host_body(
    theme: StatusTheme,
    s: Scale,
    host: &HostMetrics,
    history: &HostHistory,
    dim: bool,
    battery: Option<Option<&BatteryReading>>,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    let temperature_color = match host.temperature_celsius {
        _ if dim => theme.muted(),
        Some(t) if t >= 85.0 => theme.bad(),
        Some(t) if t >= 75.0 => theme.warn(),
        _ => theme.text(),
    };
    let network_header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(s(8.))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("Net"))
        .child(
            div()
                .text_color(if dim { theme.muted() } else { theme.receive() })
                .child(format!("↓ {}", status_rate_text(host.network_receive_rate))),
        )
        .child(
            div()
                .text_color(if dim { theme.muted() } else { theme.send() })
                .child(format!("↑ {}", status_rate_text(host.network_send_rate))),
        );
    let cpu_header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(s(HOST_DETAIL_GAP))
        .text_size(s(HOST_LABEL_SIZE))
        .child(div().text_color(theme.muted()).child("CPU"))
        .child(
            div()
                .text_color(value_color(theme, dim))
                .child(status_percent_text(host.cpu_percent)),
        )
        .child(div().flex_1())
        .children(host.temperature_celsius.map(|t| {
            div()
                .text_color(temperature_color)
                .child(format!("{t:.0}°C"))
        }))
        .children(host.load_1m.map(|load| {
            div()
                .text_color(theme.muted())
                .child(format!("load {load:.2}"))
        }));
    div()
        .id("host-detail-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .gap(s(HOST_DETAIL_GAP))
        .child(cpu_header)
        .child(
            status_column()
                .h(s(HOST_CPU_HISTORY_HEIGHT))
                .flex_none()
                .child(cpu_graph(s, theme, &history.cpu_percent, dim)),
        )
        .child(network_header)
        .child(
            status_column()
                .h(s(HOST_NETWORK_HISTORY_HEIGHT))
                .flex_none()
                .child(network_graph(s, theme, history, dim)),
        )
        .child(
            status_column().gap(s(HOST_DETAIL_GAP)).children(
                [
                    ("Mem", host.memory_used_bytes.zip(host.memory_total_bytes)),
                    ("Disk", host.disk_used_bytes.zip(host.disk_total_bytes)),
                ]
                .map(|(label, usage)| {
                    let fraction = usage
                        .filter(|(_, total)| *total > 0)
                        .map(|(used, total)| used as f32 / total as f32);
                    let text = usage.map_or_else(
                        || "—".into(),
                        |(used, total)| format_status_usage(used, total),
                    );
                    metric_row(theme, s, label, fraction, text, dim)
                }),
            ),
        )
        .children(battery.map(|reading| battery_details(s, theme, reading)))
        .when(!host.core_percents.is_empty(), |body| {
            body.child(core_grid(theme, s, &host.core_percents, dim))
        })
}

fn status_dot(s: Scale, color: Hsla) -> Div {
    div().flex_none().size(s(8.)).rounded(s(4.)).bg(color)
}

/// List row with a state dot and a name that leaves room for trailing details.
fn list_row(s: Scale, color: Hsla, name: String, text_color: Option<Hsla>) -> Div {
    centered_row()
        .gap(s(10.))
        .text_size(s(14.))
        .child(status_dot(s, color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when_some(text_color, |text, color| text.text_color(color))
                .child(name),
        )
}

fn list_body(s: Scale, rows: impl IntoIterator<Item = Div>) -> AnyElement {
    status_column().gap(s(8.)).children(rows).into_any_element()
}

fn services_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let reading = match view.reading() {
        Some(FeedData::Services(services)) => Some(services),
        _ => None,
    };
    let summary = reading.map(|services| {
        let up = services
            .iter()
            .filter(|service| service.state == ServiceState::Up)
            .count();
        format!("{up}/{} up", services.len())
    });
    let Some(scroll) = view.detail_scroll else {
        return feed_panel(s, view, summary, div().into_any_element(), true)
            .justify_center()
            .gap_0();
    };
    let Some(services) = reading else {
        return feed_panel(s, view, summary, empty_body(s, view, false), false);
    };
    let mut services: Vec<&ServiceHealth> = services.iter().collect();
    let rank = |state: ServiceState| match state {
        ServiceState::Down => 0,
        ServiceState::Pending => 1,
        ServiceState::Unknown => 2,
        ServiceState::Maintenance => 3,
        ServiceState::Up => 4,
    };
    services.sort_by(|a, b| rank(a.state).cmp(&rank(b.state)).then(a.name.cmp(&b.name)));
    let rows = services.into_iter().map(|service| {
        let color = if view.dim() {
            theme.faint()
        } else {
            service_state_color(theme, service.state)
        };
        list_row(s, color, service.name.clone(), None).child(service_history_strip(
            s,
            theme,
            service,
            view.dim(),
        ))
    });
    let body = div()
        .id("expanded-service-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(list_body(s, rows));
    feed_panel(s, view, summary, body.into_any_element(), false)
}

fn disks_panel(s: Scale, view: &FeedView) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Disks(disks)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let dim = view.dim();
    let passed = disks
        .iter()
        .filter(|d| d.state == DiskState::Passed)
        .count();
    let rows = disks.iter().map(|disk: &DiskHealth| {
        let (color, state) = match disk.state {
            DiskState::Passed => (theme.ok(), ""),
            DiskState::FailedSmart => (theme.bad(), "SMART failed"),
            DiskState::FailedScrutiny => (theme.warn(), "threshold"),
            DiskState::FailedBoth => (theme.bad(), "failed"),
        };
        let color = if dim { theme.faint() } else { color };
        list_row(s, color, disk.device.clone(), None).children(
            [
                (
                    disk.temperature_celsius
                        .map_or(String::new(), |t| format!("{t:.0}°C")),
                    40.,
                    theme.muted(),
                ),
                (format_status_bytes(disk.capacity_bytes), 64., theme.muted()),
                (state.to_string(), 80., color),
            ]
            .into_iter()
            .map(|(text, width, color)| {
                end_cell(s(width)).flex_none().text_color(color).child(text)
            }),
        )
    });
    feed_panel(
        s,
        view,
        Some(format!("{passed}/{} passed", disks.len())),
        list_body(s, rows),
        false,
    )
}

fn tailnet_panel(s: Scale, view: &FeedView, carded: &CardedTailnetDevices) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::Tailnet(devices)) = view.reading() else {
        return feed_panel(s, view, None, empty_body(s, view, false), false);
    };
    let devices: Vec<_> = carded.visible_devices(devices).collect();
    let dim = view.dim();
    let online = devices.iter().filter(|d| d.online).count();
    let rows = devices.iter().map(|device| {
        let color = match (dim, device.online) {
            (true, _) | (_, false) => theme.faint(),
            (_, true) => theme.ok(),
        };
        let offline = (!device.online).then(|| {
            device
                .last_seen
                .map_or_else(|| "offline".into(), |at| view.ago(at))
        });
        list_row(s, color, device.name.clone(), None)
            .when(!device.online, |row| row.text_color(theme.muted()))
            .when(!device.os.is_empty() || offline.is_some(), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .max_w(relative(0.6))
                        .items_center()
                        .gap(s(10.))
                        .text_color(theme.muted())
                        .when(!device.os.is_empty(), |details| {
                            details.child(div().min_w_0().truncate().child(device.os.clone()))
                        })
                        .children(
                            offline.map(|text| div().flex_none().whitespace_nowrap().child(text)),
                        ),
                )
            })
    });
    feed_panel(
        s,
        view,
        Some(format!("{online}/{} online", devices.len())),
        list_body(s, rows),
        false,
    )
}

/// Host card for a host without metrics now: its Tailscale presence.
fn presence_panel(s: Scale, view: &FeedView, compact: bool) -> Div {
    let theme = StatusTheme(view.style.palette);
    let Some(FeedData::HostPresence(HostPresence {
        device,
        metrics_error,
    })) = view.reading()
    else {
        return feed_panel(s, view, None, empty_body(s, view, compact), compact);
    };
    let dim = view.dim();
    let (dot, state) = if device.online {
        (theme.ok(), "online".to_string())
    } else {
        let seen = device
            .last_seen
            .map(|at| format!("offline, seen {}", view.ago(at)))
            .unwrap_or_else(|| "offline".into());
        (theme.faint(), seen)
    };
    let dot = if dim { theme.faint() } else { dot };
    let state_color = if device.online && !dim {
        theme.text()
    } else {
        theme.muted()
    };
    let state_row = list_row(s, dot, state, Some(state_color));
    let Some(error) = metrics_error.as_ref().filter(|_| !compact) else {
        // Keep the state and OS on one line in the collapsed host card.
        let row = state_row.child(div().flex_none().text_color(theme.muted()).child(
            if device.online && metrics_error.is_some() {
                "No metrics".into()
            } else {
                device.os.clone()
            },
        ));
        return feed_panel(s, view, None, row.into_any_element(), true);
    };
    let body = status_column()
        .gap(s(6.))
        .text_size(s(14.))
        .child(state_row)
        .child(div().text_color(theme.muted()).child(device.os.clone()))
        .child(presence_note(theme, s, device, error, dim));
    feed_panel(s, view, None, body.into_any_element(), compact)
}

/// Note under the presence card of a Glances host: why the card shows no
/// metrics. A host that is offline is a normal state, so its note is gray.
/// An online host whose Glances does not answer gets an amber note with the
/// error.
fn presence_note(
    theme: StatusTheme,
    s: Scale,
    device: &TailnetDevice,
    metrics_error: &str,
    dim: bool,
) -> Div {
    let note = status_column().gap(s(2.)).text_size(s(13.));
    match metrics_error {
        _ if !device.online => note
            .text_color(theme.faint())
            .child("Metrics show again when the host is online."),
        error => note
            .child(
                div()
                    .text_color(if dim { theme.muted() } else { theme.warn() })
                    .child("Glances does not answer."),
            )
            .child(
                div()
                    .text_color(theme.faint())
                    .truncate()
                    .child(error.to_string()),
            ),
    }
}
