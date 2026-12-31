//! Heights of the panels. A cached view needs its size before it draws.

use super::host::host_detail_height;
use super::services::FAILING_LINES;
use super::tailnet::visible_devices;
use super::usage::USAGE_DETAIL_HEIGHT;
use super::{PANEL_LINE_HEIGHT, PanelMode, shown_reading};
use crate::dashboard::theme::{HOST_CARD_HEIGHT, StatusLayout};
use crate::metrics::{FeedData, FeedFreshness, ServiceState, StatusCollector, StatusFeed};

/// Height of the card title row. Header buttons match it, so a button
/// does not make the row taller than its title text.
pub(super) const TITLE_ROW_HEIGHT: f32 = 17. * PANEL_LINE_HEIGHT;

/// Height of a collapsed Services or Usage card, which has only a header.
const HEADER_CARD_HEIGHT: f32 = 56.;
/// Space above and below the header in a card of that height, inside its border.
pub(super) const HEADER_CARD_PADDING: f32 = (HEADER_CARD_HEIGHT - 2. - TITLE_ROW_HEIGHT) / 2.;
/// Height of a row in a list of services or devices.
pub(super) const LIST_ROW_HEIGHT: f32 = 14. * PANEL_LINE_HEIGHT;
/// Space between two list rows.
pub(super) const LIST_ROW_GAP: f32 = 8.;

/// An expanded card shrinks to this height to leave room for the other cards,
/// before its column starts to scroll. The complete Usage chart needs 257.
pub const MIN_EXPANDED_HEIGHT: f32 = 260.;

/// Padding of a card, and the gap between its header and body.
pub(super) fn frame_spacing(collector: &StatusCollector, mode: &PanelMode) -> (f32, f32) {
    match (collector, mode) {
        (StatusCollector::Usage(_), PanelMode::Expanded(_)) => USAGE_FRAME,
        (StatusCollector::Scrutiny(_) | StatusCollector::Tailscale(_), _)
        | (_, PanelMode::Expanded(_)) => LIST_FRAME,
        (_, PanelMode::Card { .. }) => (12., LIST_ROW_GAP),
    }
}

const LIST_FRAME: (f32, f32) = (16., 12.);
const USAGE_FRAME: (f32, f32) = (12., 6.);

/// Height of a card with this body, including its border.
fn framed_height((padding, gap): (f32, f32), body: f32) -> f32 {
    2. + 2. * padding + TITLE_ROW_HEIGHT + gap + body
}

/// Height of `rows` with a gap between each two.
pub(super) fn stacked_height(rows: usize, row: f32, gap: f32) -> f32 {
    rows as f32 * row + rows.saturating_sub(1) as f32 * gap
}

/// Height of a list panel. An empty one has room for a note.
fn list_panel_height(rows: usize) -> f32 {
    let body = match rows {
        0 => 40.,
        rows => stacked_height(rows, LIST_ROW_HEIGHT, LIST_ROW_GAP),
    };
    framed_height(LIST_FRAME, body + 4.)
}

/// Height of an expanded feed card within its column.
pub fn expanded_panel_height(feed: &StatusFeed, layout: StatusLayout) -> f32 {
    let height = match (&feed.spec.collector, feed.latest_reading()) {
        (_, Some(FeedData::Services(services))) => list_panel_height(services.len()),
        (StatusCollector::Kuma(_), _) => 144.,
        (StatusCollector::Usage(_), _) => framed_height(USAGE_FRAME, USAGE_DETAIL_HEIGHT),
        (collector, Some(FeedData::Host(host))) => {
            let has_battery = matches!(collector, StatusCollector::Local(_));
            framed_height(LIST_FRAME, host_detail_height(host, has_battery))
        }
        _ => 368.,
    };
    height.min(layout.panel_area)
}

/// Height of the panel of `feed` in a side column, in design pixels.
/// `lists_failures` adds the failing services to a Services card.
pub fn side_panel_height(
    feeds: &[StatusFeed],
    feed: &StatusFeed,
    freshness: FeedFreshness,
    lists_failures: bool,
) -> f32 {
    match (&feed.spec.collector, feed.latest_reading()) {
        (
            StatusCollector::Glances(_)
            | StatusCollector::Local(_)
            | StatusCollector::TailnetHost(_),
            _,
        ) => HOST_CARD_HEIGHT,
        (StatusCollector::Kuma(_), _) if lists_failures => {
            let failing = match shown_reading(feed, freshness) {
                Some(FeedData::Services(services)) => services
                    .iter()
                    .filter(|service| service.state() == ServiceState::Down)
                    .count(),
                _ => 0,
            };
            let lines = failing.min(FAILING_LINES) as f32;
            HEADER_CARD_HEIGHT + lines * (LIST_ROW_HEIGHT + LIST_ROW_GAP)
        }
        (StatusCollector::Kuma(_) | StatusCollector::Usage(_), _) => HEADER_CARD_HEIGHT,
        (_, Some(FeedData::Disks(volumes))) => {
            list_panel_height(volumes.iter().map(|volume| volume.drives.len()).sum())
        }
        (_, Some(FeedData::Tailnet(devices))) => {
            list_panel_height(visible_devices(feeds, devices).len())
        }
        (StatusCollector::Scrutiny(_) | StatusCollector::Tailscale(_), _) => list_panel_height(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{ServiceHealth, ServiceHeartbeat, TailnetDevice, build_status_feeds};
    use FeedFreshness::{Live, Offline, Stale};
    use ServiceState::{Down, Maintenance, Pending, Unknown, Up};

    fn feeds(config: &str) -> Vec<StatusFeed> {
        let specs = build_status_feeds(&toml::from_str(config).unwrap()).unwrap();
        specs.into_iter().map(StatusFeed::new).collect()
    }

    #[test]
    fn services_card_grows_only_while_a_service_fails() {
        let mut feeds = feeds("[uptime_kuma]\nurl = 'http://127.0.0.1:1'\nstatus_page = 'example'");
        let index = feeds
            .iter()
            .position(|feed| matches!(feed.spec.collector, StatusCollector::Kuma(_)))
            .unwrap();
        for (states, freshness, lists_failures, lines) in [
            (&[][..], Live, true, 0.),
            (&[Up, Pending, Maintenance, Unknown], Live, true, 0.),
            (&[Up, Down], Live, true, 1.),
            (&[Down; 5], Live, true, 5.),
            (&[Down; 20], Live, true, 5.),
            (&[Down], Stale, true, 1.),
            (&[Down], Offline, true, 0.),
            (&[Down; 3], Live, false, 0.),
        ] {
            let service = |&state| {
                let beat = ServiceHeartbeat { state, time: None };
                ServiceHealth::new(1, "A".into(), vec![beat])
            };
            let services = states.iter().map(service).collect();
            feeds[index].record_feed_poll(Ok(FeedData::Services(services)));
            assert_eq!(
                side_panel_height(&feeds, &feeds[index], freshness, lists_failures),
                HEADER_CARD_HEIGHT + lines * (LIST_ROW_HEIGHT + LIST_ROW_GAP)
            );
        }
    }

    #[test]
    fn tailnet_panel_leaves_out_the_devices_with_a_host_card() {
        let local = "[[host]]\nname = 'remote'\nsource = 'local'\n";
        for (local, named, visible) in [
            (local, "CARDED", &["remote"][..]),
            ("", "CARDED", &["self", "remote"]),
            ("", "SELF", &["remote", "carded"]),
        ] {
            let mut feeds = feeds(&format!(
                "{local}[[host]]\nname = 'Card'\nsource = 'tailscale'\ndevice = '{named}'\n\
                 [tailscale]\nshow_devices = true"
            ));
            let devices = ["self", "remote", "carded"].map(|name| TailnetDevice {
                name: name.into(),
                os: "Windows".into(),
                online: true,
                is_self: name == "self",
                last_seen: None,
            });
            let tailnet = feeds.last_mut().unwrap();
            tailnet.record_feed_poll(Ok(FeedData::Tailnet(devices.to_vec())));
            let names: Vec<_> = visible_devices(&feeds, &devices)
                .into_iter()
                .map(|device| device.name.as_str())
                .collect();
            assert_eq!(names, visible);
            assert_eq!(
                side_panel_height(&feeds, feeds.last().unwrap(), Live, true),
                list_panel_height(visible.len())
            );
        }
    }
}
