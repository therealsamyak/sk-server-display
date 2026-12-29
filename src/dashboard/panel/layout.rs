use super::failing_services::failing_services_height;
use super::lists::LIST_ROW_GAP;
use super::usage::USAGE_DETAIL_HEIGHT;
use super::{CardedTailnetDevices, FeedPanelView, PANEL_LINE_HEIGHT};
use crate::dashboard::theme::{HOST_CARD_HEIGHT, StatusLayout};
use crate::metrics::{FeedData, FeedFreshness, StatusCollector, StatusFeed};
use gpui::px;

/// Height of the card title row. Header buttons match it, so a button
/// does not make the row taller than its title text.
pub(super) const TITLE_ROW_HEIGHT: f32 = 17. * PANEL_LINE_HEIGHT;

/// Height of the collapsed Services and Usage headers, including the inline graph.
const SERVICE_SUMMARY_HEIGHT: f32 = 56.;
/// Space above and below the header in a card of that height, inside its border.
pub(super) const SERVICE_SUMMARY_PADDING: f32 =
    (SERVICE_SUMMARY_HEIGHT - 2. - TITLE_ROW_HEIGHT) / 2.;
/// Height of a row in a list of services or devices.
pub(super) const LIST_ROW_HEIGHT: f32 = 14. * PANEL_LINE_HEIGHT;
pub(super) const DETAIL_FRAME_PADDING: f32 = 16.;
pub(super) const DETAIL_FRAME_GAP: f32 = 12.;
pub(super) const USAGE_FRAME_PADDING: f32 = 12.;
pub(super) const USAGE_FRAME_GAP: f32 = 6.;
pub(super) const HOST_DETAIL_GAP: f32 = 8.;
pub(super) const HOST_LABEL_SIZE: f32 = 13.;
pub(super) const HOST_METRIC_SIZE: f32 = 14.;
pub(super) const HOST_CPU_HISTORY_HEIGHT: f32 = 40.;
pub(super) const HOST_NETWORK_HISTORY_HEIGHT: f32 = 48.;
pub(super) const CORE_GRID_ROW_GAP: f32 = 6.;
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

/// An expanded card shrinks to this height to leave room for the other cards,
/// before its column starts to scroll. The complete Usage chart needs 257.
pub const MIN_EXPANDED_HEIGHT: f32 = 260.;

impl FeedPanelView {
    /// Whether the expanded content is between its two scroll ends.
    pub fn detail_scrolls_further(&self) -> bool {
        self.detail_scroll.as_ref().is_some_and(|scroll| {
            let y = scroll.offset().y;
            y < px(0.) && y > -scroll.max_offset().y
        })
    }
}

/// Height of an expanded feed card within its column.
pub fn expanded_panel_height(feed: &StatusFeed, layout: StatusLayout) -> f32 {
    let height = match (&feed.spec.collector, feed.latest_reading()) {
        (StatusCollector::Kuma(_), Some(FeedData::Services(services))) => {
            list_panel_height(services.len())
        }
        (StatusCollector::Kuma(_), _) => 144.,
        (StatusCollector::Usage(_), _) => {
            2. + 2. * USAGE_FRAME_PADDING + TITLE_ROW_HEIGHT + USAGE_FRAME_GAP + USAGE_DETAIL_HEIGHT
        }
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
pub(super) fn list_panel_height(rows: usize) -> f32 {
    let body = if rows == 0 {
        40.
    } else {
        rows as f32 * LIST_ROW_HEIGHT + (rows - 1) as f32 * LIST_ROW_GAP
    };
    2. + 2. * DETAIL_FRAME_PADDING + TITLE_ROW_HEIGHT + DETAIL_FRAME_GAP + body + 4.
}

/// Height of the panel of `feed` in a side column, in design pixels.
/// `carded` lists the devices that the tailnet panel leaves out.
/// `lists_failures` adds the failing services to a Services card.
pub fn side_panel_height(
    feed: &StatusFeed,
    freshness: FeedFreshness,
    lists_failures: bool,
    carded: &CardedTailnetDevices,
) -> f32 {
    let rows = match (&feed.spec.collector, feed.latest_reading()) {
        (collector, _) if collector.is_host_collector() => return HOST_CARD_HEIGHT,
        (StatusCollector::Kuma(_), _) if lists_failures => {
            return SERVICE_SUMMARY_HEIGHT + failing_services_height(feed, freshness);
        }
        (StatusCollector::Kuma(_) | StatusCollector::Usage(_), _) => {
            return SERVICE_SUMMARY_HEIGHT;
        }
        (_, Some(FeedData::Disks(volumes))) => {
            volumes.iter().map(|volume| volume.drives.len()).sum()
        }
        (_, Some(FeedData::Tailnet(devices))) => carded.visible_devices(devices).count(),
        _ => 0,
    };
    list_panel_height(rows)
}

/// Per-core usage in a grid of small meters.
pub(super) fn core_grid_columns(cores: &[f32]) -> usize {
    if cores.len() > 8 { 4 } else { 2 }
}
