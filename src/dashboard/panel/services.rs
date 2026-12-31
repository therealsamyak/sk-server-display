//! Services card: recent checks, and the services that are down.

use std::time::Duration;

use gpui::{Div, Role, Stateful, div, prelude::*, relative};

use super::frame::list_row;
use super::layout::{HEADER_CARD_PADDING, LIST_ROW_GAP};
use super::{FeedView, PanelMode};
use crate::dashboard::elements::{end_cell, scroll_area, status_column, status_text};
use crate::dashboard::format::OutageTime;
use crate::metrics::{FeedFreshness, HISTORY_SLOTS, ServiceHealth, ServiceState};

/// Most lines below the header of the collapsed card. More failing services
/// share the last line, so the other cards stay on the screen.
pub(super) const FAILING_LINES: usize = 5;

/// Recent checks in a row of the collapsed card. Fewer bars than in the full
/// list leave room for the name on narrow cards.
const FAILING_BARS: usize = 16;

/// Room for the widest timer, `99:59+`, in the panel font.
const OUTAGE_TIMER_WIDTH: f32 = 6. * 14. * 0.6;

/// Width of one bar and its gap, in design pixels.
const SLOT_WIDTH: f32 = 7.;

pub(super) fn services_panel(view: &FeedView, services: &[ServiceHealth]) -> Div {
    let s = view.s;
    let up = services
        .iter()
        .filter(|service| service.state() == ServiceState::Up)
        .count();
    let fact = Some(format!("{up}/{} up", services.len()));
    let list = status_column().gap(s(LIST_ROW_GAP));
    match view.mode {
        PanelMode::Card { lists_failures } => {
            let strip = view.feed.service_summary();
            let strip = strip.map(|states| heartbeat_strip(view, &states));
            let failing = failing_services(services);
            if failing.is_empty() || !lists_failures {
                return view.panel_frame(strip, fact, None);
            }
            // The last line counts the services that do not fit.
            let rows = if failing.len() > FAILING_LINES {
                FAILING_LINES - 1
            } else {
                failing.len()
            };
            let more = failing.len() - rows;
            let rows = failing[..rows].iter().enumerate();
            let list = list
                .children(
                    rows.map(|(index, service)| service_row(view, service, index, FAILING_BARS)),
                )
                .when(more > 0, |list| {
                    let more = format!("+{more} more");
                    list.child(
                        status_text(s(14.), view.theme.muted())
                            .pl(s(18.))
                            .child(more),
                    )
                });
            view.panel_frame(strip, fact, Some(list.into_any_element()))
                // The header keeps the place that it has without the rows.
                .py(s(HEADER_CARD_PADDING))
        }
        PanelMode::Expanded(expanded) => {
            let mut services: Vec<_> = services.iter().collect();
            services.sort_by(|a, b| {
                let order = |service: &ServiceHealth| match service.state() {
                    ServiceState::Down => 0,
                    ServiceState::Pending => 1,
                    ServiceState::Unknown => 2,
                    ServiceState::Maintenance => 3,
                    ServiceState::Up => 4,
                };
                (order(a), &a.name).cmp(&(order(b), &b.name))
            });
            let rows = services
                .into_iter()
                .enumerate()
                .map(|(index, service)| service_row(view, service, index, HISTORY_SLOTS));
            let body = scroll_area("expanded-service-list", &expanded.scroll)
                .child(list.children(rows))
                .into_any_element();
            view.panel_frame(None, fact, Some(body))
        }
    }
}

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

/// List row of one service: state, name, offline time, and `bars` recent checks.
fn service_row(
    view: &FeedView,
    service: &ServiceHealth,
    index: usize,
    bars: usize,
) -> Stateful<Div> {
    let offline = service.state() == ServiceState::Down;
    let time = offline.then(|| offline_time(view, service)).flatten();
    let label = match (offline, time) {
        (true, Some(time)) => format!("{}, {}", service.name, time.offline_words()),
        (true, None) => format!("{}, offline", service.name),
        (false, _) => service.name.clone(),
    };
    let beats = service.heartbeats.iter().rev().map(|beat| beat.state);
    let mut states: Vec<_> = beats
        .chain(std::iter::repeat(ServiceState::Unknown))
        .take(bars)
        .collect();
    states.reverse();
    list_row(
        view.s,
        state_color(view, service.state()),
        service.name.clone(),
    )
    .when(offline, |row| row.child(outage_timer(view, time)))
    .child(heartbeat_strip(view, &states))
    .id(("service", index))
    .role(Role::ListItem)
    .aria_label(label)
}

fn state_color(view: &FeedView, state: ServiceState) -> gpui::Hsla {
    match state {
        ServiceState::Up => view.values.ok(),
        ServiceState::Down => view.values.bad(),
        ServiceState::Pending => view.values.warn(),
        ServiceState::Maintenance => view.values.info(),
        ServiceState::Unknown => view.values.track(),
    }
}

/// One bar for each state. Fewer bars make a shorter strip of equal bars.
fn heartbeat_strip(view: &FeedView, states: &[ServiceState]) -> Div {
    let s = view.s;
    let slots = states.len() as f32;
    div()
        .flex_none()
        .w(relative(0.42 * slots / HISTORY_SLOTS as f32))
        .max_w(s(slots * SLOT_WIDTH))
        .h(s(10.))
        .flex()
        .gap(s(1.5))
        .children(states.iter().map(|&state| {
            let bar = div().flex_1().min_w_0().h_full().rounded(s(2.));
            bar.bg(state_color(view, state))
        }))
}

/// Offline time of a failing service, if its checks have a time. A stale
/// reading does not show if the outage goes on, so its time stops at the last
/// good poll.
fn offline_time(view: &FeedView, service: &ServiceHealth) -> Option<OutageTime> {
    let start = service.outage_start?;
    let read_at = match view.freshness {
        FeedFreshness::Live => view.now,
        FeedFreshness::Waiting | FeedFreshness::Stale | FeedFreshness::Offline => {
            view.now - view.feed.last_success_age().unwrap_or_default()
        }
    };
    // The clock of the server can be ahead of this one.
    let length = Duration::try_from(read_at - start.at).unwrap_or_default();
    Some(OutageTime::new(length, start.may_be_earlier))
}

/// Timer of an outage, such as `1:40`, or `1:40+` for at least that time. The
/// colon blinks while the reading is live. Hidden parts keep their place, and
/// the panel font has digits of equal width, so nothing moves.
fn outage_timer(view: &FeedView, time: Option<OutageTime>) -> Div {
    let part = |text: &'static str, visible: bool| {
        let part = div().child(text);
        if visible { part } else { part.opacity(0.) }
    };
    let timer = end_cell((view.s)(OUTAGE_TIMER_WIDTH))
        .whitespace_nowrap()
        .text_color(view.value_text(view.theme.bad()));
    let Some(time) = time else {
        return timer.child("—").child(part("+", false));
    };
    let colon_visible =
        view.freshness != FeedFreshness::Live || view.redraw.timer_colon_visible(view.now);
    timer
        .child(time.hours.to_string())
        .child(part(":", colon_visible))
        .child(format!("{:02}", time.minutes))
        .child(part("+", time.at_least))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ServiceHeartbeat;
    use time::OffsetDateTime;

    #[test]
    fn failing_services_start_with_the_longest_outage() {
        use ServiceState::{Down, Pending, Up};
        let service = |(name, state, minute): (&str, _, Option<i64>)| {
            let time =
                minute.map(|minute| OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(minute));
            let beats = vec![ServiceHeartbeat { state, time }];
            ServiceHealth::new(1, name.into(), beats)
        };
        let services = [
            ("No time", Down, None),
            ("New", Down, Some(9)),
            ("Up", Up, None),
            ("Retry", Pending, None),
            ("Old", Down, Some(2)),
        ]
        .map(service);
        let failing = failing_services(&services);
        let names: Vec<_> = failing.iter().map(|service| &service.name).collect();
        assert_eq!(names, ["Old", "New", "No time"]);
    }
}
