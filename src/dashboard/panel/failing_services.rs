//! Failing services: the rows that the collapsed Services card shows while
//! a service is down, and the offline time of a service.

use std::time::Duration;

use gpui::{Div, Role, Stateful, div, prelude::*};

use super::frame::list_row;
use super::layout::LIST_ROW_HEIGHT;
use super::{FeedView, lists::LIST_ROW_GAP};
use crate::dashboard::elements::{end_cell, status_column, status_text};
use crate::dashboard::format::OutageTime;
use crate::dashboard::service_history::{service_history_strip, service_state_color};
use crate::dashboard::theme::{Scale, StatusTheme};
use crate::metrics::{FeedData, FeedFreshness, ServiceHealth, ServiceState, StatusFeed};

/// Most lines below the header of the collapsed card. More failing services
/// share the last line, so the other cards stay on the screen.
const FAILING_LINES: usize = 5;

/// Recent checks in a row of the collapsed card. Fewer bars than in the full
/// list leave room for the name on narrow cards.
const FAILING_BARS: usize = 16;

/// Room for the widest timer, `99:59+`, in the panel font.
const OUTAGE_TIMER_WIDTH: f32 = 6. * 14. * 0.6;

/// Failing services of a reading, longest outage first. A new failure goes to
/// the end, so the rows on the screen keep their place. Services with an
/// unknown start come last.
fn failing_services(services: &[ServiceHealth]) -> Vec<&ServiceHealth> {
    let mut failing: Vec<_> = services
        .iter()
        .filter(|service| service.state() == ServiceState::Down)
        .collect();
    failing.sort_by_key(|service| {
        let start = service.outage_start.map(|start| start.at);
        (start.is_none(), start)
    });
    failing
}

/// Number of service rows, and of services that only the last line counts.
fn failing_line_split(failing: usize) -> (usize, usize) {
    if failing <= FAILING_LINES {
        (failing, 0)
    } else {
        (FAILING_LINES - 1, failing - (FAILING_LINES - 1))
    }
}

/// Height that the failing services add to the collapsed card, in design pixels.
/// An offline feed shows no reading, so it adds none.
pub(super) fn failing_services_height(feed: &StatusFeed, freshness: FeedFreshness) -> f32 {
    let failing = match feed.latest_reading() {
        Some(FeedData::Services(services)) if freshness != FeedFreshness::Offline => {
            failing_services(services).len()
        }
        _ => 0,
    };
    failing.min(FAILING_LINES) as f32 * (LIST_ROW_HEIGHT + LIST_ROW_GAP)
}

/// Rows of the failing services, or `None` when no service is down.
pub(super) fn failing_service_rows(
    s: Scale,
    view: &FeedView,
    services: &[ServiceHealth],
) -> Option<Div> {
    let failing = failing_services(services);
    if failing.is_empty() {
        return None;
    }
    let theme = StatusTheme(view.style.palette);
    let (rows, more) = failing_line_split(failing.len());
    Some(
        status_column()
            .gap(s(LIST_ROW_GAP))
            .children(
                failing[..rows]
                    .iter()
                    .enumerate()
                    .map(|(index, service)| service_row(s, view, service, index, FAILING_BARS)),
            )
            .children((more > 0).then(|| {
                status_text(s(14.), theme.muted())
                    .pl(s(18.))
                    .child(format!("+{more} more"))
            })),
    )
}

/// List row of one service: state, name, offline time, and `bars` recent checks.
pub(super) fn service_row(
    s: Scale,
    view: &FeedView,
    service: &ServiceHealth,
    index: usize,
    bars: usize,
) -> Stateful<Div> {
    let theme = StatusTheme(view.style.palette);
    let color = if view.dim() {
        theme.faint()
    } else {
        service_state_color(theme, service.state())
    };
    let offline = (service.state() == ServiceState::Down).then(|| offline_time(view, service));
    let label = match offline {
        Some(Some(time)) => format!("{}, {}", service.name, time.offline_words()),
        Some(None) => format!("{}, offline", service.name),
        None => service.name.clone(),
    };
    list_row(s, color, service.name.clone(), None)
        .children(offline.map(|time| outage_timer(s, theme, view, time)))
        .child(service_history_strip(s, theme, service, bars, view.dim()))
        .id(("service", index))
        .role(Role::ListItem)
        .aria_label(label)
}

/// Offline time of a failing service, if its checks have a time. A stale
/// reading does not show if the outage goes on, so its time stops at the last
/// good poll.
fn offline_time(view: &FeedView, service: &ServiceHealth) -> Option<OutageTime> {
    let start = service.outage_start?;
    let read_at = match view.freshness {
        FeedFreshness::Live => view.now,
        _ => view.now - view.feed.last_success_age().unwrap_or_default(),
    };
    // The clock of the server can be ahead of this one.
    let length = Duration::try_from(read_at - start.at).unwrap_or_default();
    Some(OutageTime::new(length, start.may_be_earlier))
}

/// Timer of an outage, such as `1:40`, or `1:40+` for at least that time. The
/// colon blinks while the reading is live. Hidden parts keep their place, and
/// the panel font has digits of equal width, so nothing moves.
fn outage_timer(s: Scale, theme: StatusTheme, view: &FeedView, time: Option<OutageTime>) -> Div {
    let part =
        |text: String, visible: bool| div().when(!visible, |part| part.opacity(0.)).child(text);
    let timer = end_cell(s(OUTAGE_TIMER_WIDTH))
        .flex_none()
        .whitespace_nowrap()
        .text_color(if view.dim() {
            theme.muted()
        } else {
            theme.bad()
        });
    let Some(time) = time else {
        return timer.child("—").child(part("+".into(), false));
    };
    let colon_visible =
        view.freshness != FeedFreshness::Live || view.redraw.timer_colon_visible(view.now);
    timer
        .child(time.hours.to_string())
        .child(part(":".into(), colon_visible))
        .child(format!("{:02}", time.minutes))
        .child(part("+".into(), time.at_least))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StatusConfig;
    use crate::dashboard::panel::{CardedTailnetDevices, side_panel_height};
    use crate::metrics::{ServiceHeartbeat, build_status_feeds};
    use ServiceState::{Down, Maintenance, Pending, Unknown, Up};
    use time::macros::datetime;

    /// A service that was up one minute before `state` started.
    fn service(name: &str, minute: i64, state: ServiceState) -> ServiceHealth {
        let time = datetime!(2026-11-25 10:00:00 UTC) + time::Duration::minutes(minute);
        let beat = |state, time| ServiceHeartbeat {
            state,
            time: Some(time),
        };
        let beats = vec![beat(Up, time - time::Duration::MINUTE), beat(state, time)];
        ServiceHealth::new(1, name.into(), beats)
    }

    #[test]
    fn failing_services_start_with_the_longest_outage() {
        let mut unknown = service("No time", 0, Down);
        unknown.outage_start = None;
        let services = [
            unknown,
            service("New", 9, Down),
            service("Up", 0, Up),
            service("Retry", 0, Pending),
            service("Work", 0, Maintenance),
            service("Paused", 0, Unknown),
            service("Old", 2, Down),
        ];
        let names: Vec<_> = failing_services(&services)
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        assert_eq!(names, ["Old", "New", "No time"]);
    }

    #[test]
    fn last_line_counts_the_services_that_do_not_fit() {
        assert_eq!(failing_line_split(5), (5, 0));
        assert_eq!(failing_line_split(6), (4, 2));
        assert_eq!(failing_line_split(30), (4, 26));
    }

    #[test]
    fn collapsed_card_grows_only_while_a_service_fails() {
        let config: StatusConfig =
            toml::from_str("[uptime_kuma]\nurl = 'http://127.0.0.1:1'\nstatus_page = 'example'")
                .unwrap();
        let spec = build_status_feeds(&config)
            .unwrap()
            .into_iter()
            .find(|spec| matches!(spec.collector, crate::metrics::StatusCollector::Kuma(_)))
            .unwrap();
        let mut feed = StatusFeed::new(spec);
        let mut card_height = |states: &[ServiceState], freshness, lists_failures| {
            let services = states.iter().map(|&state| service("A", 0, state)).collect();
            feed.record_feed_poll(Ok(FeedData::Services(services)));
            side_panel_height(
                &feed,
                freshness,
                lists_failures,
                &CardedTailnetDevices::default(),
            )
        };
        let live = FeedFreshness::Live;
        let small = card_height(&[Down; 3], live, false);
        let mut height = |states: &[ServiceState], freshness| card_height(states, freshness, true);
        let summary = height(&[], live);
        assert_eq!(small, summary);
        let row = LIST_ROW_HEIGHT + LIST_ROW_GAP;
        assert_eq!(height(&[Up, Pending, Maintenance, Unknown], live), summary);
        assert_eq!(height(&[Up, Down], live), summary + row);
        assert_eq!(height(&[Down; 5], live), summary + 5. * row);
        assert_eq!(height(&[Down; 20], live), summary + 5. * row);
        assert_eq!(height(&[Down], FeedFreshness::Stale), summary + row);
        assert_eq!(height(&[Down], FeedFreshness::Offline), summary);
        assert_eq!(height(&[Up, Up], live), summary);
    }
}
