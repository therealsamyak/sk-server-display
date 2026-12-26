use super::usage::usage_detail_height;
use super::{CardedTailnetDevices, PANEL_LINE_HEIGHT};
use crate::dashboard::theme::{HOST_CARD_HEIGHT, StatusLayout};
use crate::metrics::agent_usage::UsageSource;
use crate::metrics::{FeedData, StatusCollector, StatusFeed};

/// Height of the card title row. Header buttons match it, so a button
/// does not make the row taller than its title text.
pub(super) const TITLE_ROW_HEIGHT: f32 = 17. * PANEL_LINE_HEIGHT;

/// Height of the collapsed Services and Usage headers, including the inline graph.
const SERVICE_SUMMARY_HEIGHT: f32 = 56.;
pub(super) const DETAIL_FRAME_PADDING: f32 = 16.;
pub(super) const DETAIL_FRAME_GAP: f32 = 12.;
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

/// Height of an expanded feed card within its column.
pub fn expanded_panel_height(
    feed: &StatusFeed,
    usage_source: Option<UsageSource>,
    layout: StatusLayout,
) -> f32 {
    let height = match (&feed.spec.collector, feed.latest_reading()) {
        (StatusCollector::Kuma(_), Some(FeedData::Services(services))) => {
            list_panel_height(services.len())
        }
        (StatusCollector::Kuma(_), _) => 144.,
        (StatusCollector::Usage(_), Some(FeedData::Usage(reading))) => {
            2. + 2. * DETAIL_FRAME_PADDING
                + TITLE_ROW_HEIGHT
                + DETAIL_FRAME_GAP
                + usage_detail_height(reading, usage_source)
        }
        (StatusCollector::Usage(_), _) => 144.,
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
        rows as f32 * 14. * PANEL_LINE_HEIGHT + (rows - 1) as f32 * 8.
    };
    2. + 2. * DETAIL_FRAME_PADDING + TITLE_ROW_HEIGHT + DETAIL_FRAME_GAP + body + 4.
}

/// Height of the panel of `feed` in a side column, in design pixels.
/// `carded` lists the devices that the tailnet panel leaves out.
pub fn side_panel_height(feed: &StatusFeed, carded: &CardedTailnetDevices) -> f32 {
    let rows = match (&feed.spec.collector, feed.latest_reading()) {
        (collector, _) if collector.is_host_collector() => return HOST_CARD_HEIGHT,
        (StatusCollector::Kuma(_) | StatusCollector::Usage(_), _) => {
            return SERVICE_SUMMARY_HEIGHT;
        }
        (_, Some(FeedData::Disks(disks))) => disks.len(),
        (_, Some(FeedData::Tailnet(devices))) => carded.visible_devices(devices).count(),
        _ => 0,
    };
    list_panel_height(rows)
}

/// Per-core usage in a grid of small meters.
pub(super) fn core_grid_columns(cores: &[f32]) -> usize {
    if cores.len() > 8 { 4 } else { 2 }
}
