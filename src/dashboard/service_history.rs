//! Heartbeat strips for the Services summary and monitor rows.

use gpui::{Div, Hsla, ParentElement as _, Styled as _, div, relative};
use time::Duration;

use crate::metrics::{ServiceHealth, ServiceState};

use super::theme::{Scale, StatusTheme};

pub(super) const HISTORY_SLOTS: usize = 24;

/// Width of one bar and its gap, in design pixels.
const SLOT_WIDTH: f32 = 7.;

pub(super) fn service_state_color(theme: StatusTheme, state: ServiceState) -> Hsla {
    match state {
        ServiceState::Up => theme.ok(),
        ServiceState::Down => theme.bad(),
        ServiceState::Pending => theme.warn(),
        ServiceState::Maintenance => theme.info(),
        ServiceState::Unknown => theme.track(),
    }
}

/// A compact strip of recent check results for one monitor, with `slots` bars.
pub(super) fn service_history_strip(
    s: Scale,
    theme: StatusTheme,
    service: &ServiceHealth,
    slots: usize,
    dim: bool,
) -> Div {
    let recent = &service.heartbeats[service.heartbeats.len().saturating_sub(slots)..];
    let mut states = vec![ServiceState::Unknown; slots - recent.len()];
    states.extend(recent.iter().map(|beat| beat.state));
    heartbeat_strip(s, theme, &states, dim)
}

/// A compact strip that shows the worst known monitor result of each minute.
pub(super) fn service_summary_strip(
    s: Scale,
    theme: StatusTheme,
    services: &[ServiceHealth],
    dim: bool,
) -> Div {
    heartbeat_strip(s, theme, &summary_history(services), dim)
}

/// Fewer bars make a shorter strip. Each bar keeps its width.
fn heartbeat_strip(s: Scale, theme: StatusTheme, states: &[ServiceState], dim: bool) -> Div {
    let slots = states.len() as f32;
    div()
        .flex_none()
        .w(relative(0.42 * slots / HISTORY_SLOTS as f32))
        .max_w(s(slots * SLOT_WIDTH))
        .h(s(10.))
        .flex()
        .gap(s(1.5))
        .children(states.iter().map(|&state| {
            let color = if dim && state != ServiceState::Unknown {
                theme.faint()
            } else {
                service_state_color(theme, state)
            };
            div().flex_1().min_w_0().h_full().rounded(s(2.)).bg(color)
        }))
}

fn summary_history(services: &[ServiceHealth]) -> [ServiceState; HISTORY_SLOTS] {
    let latest = services
        .iter()
        .flat_map(|service| &service.heartbeats)
        .filter_map(|beat| beat.time)
        .max();
    let Some(latest) = latest else {
        return [ServiceState::Unknown; HISTORY_SLOTS];
    };

    // A minute stays unknown only when no monitor has a result for it, so one
    // paused or new monitor does not hide the others.
    let mut summary = [ServiceState::Unknown; HISTORY_SLOTS];
    for service in services {
        let mut minutes = [None; HISTORY_SLOTS];
        // Carry a result only until the next expected check. Never fill
        // minutes before the first observation or hide a missed check.
        let mut intervals: Vec<_> = service
            .heartbeats
            .windows(2)
            .filter_map(|pair| {
                let gap = pair[1].time? - pair[0].time?;
                (gap > Duration::ZERO).then_some(gap)
            })
            .collect();
        let middle = intervals.len().saturating_sub(1) / 2;
        let cadence = if intervals.is_empty() {
            Duration::MINUTE
        } else {
            *intervals.select_nth_unstable(middle).1
        };
        let mut carried = [None; HISTORY_SLOTS];
        for beat in &service.heartbeats {
            let Some(at) = beat.time else { continue };
            let age = latest - at;
            let minutes_ago = age.whole_minutes() as usize;
            // At minute i, the reading is valid if age - i * 60 < cadence.
            let first = if age < cadence {
                0
            } else {
                ((age - cadence).whole_minutes() + 1) as usize
            };
            if first < HISTORY_SLOTS && first < minutes_ago {
                let start = HISTORY_SLOTS.saturating_sub(minutes_ago);
                carried[start..HISTORY_SLOTS - first].fill(Some(beat.state));
            }
            if minutes_ago < HISTORY_SLOTS {
                let slot = &mut minutes[HISTORY_SLOTS - 1 - minutes_ago];
                *slot = Some(slot.map_or(beat.state, |state| worst_state(state, beat.state)));
            }
        }
        for ((state, minute), prior) in summary.iter_mut().zip(minutes).zip(carried) {
            *state = worst_state(*state, minute.or(prior).unwrap_or(ServiceState::Unknown));
        }
    }
    summary
}

fn worst_state(left: ServiceState, right: ServiceState) -> ServiceState {
    std::cmp::max_by_key(left, right, |state| match state {
        ServiceState::Down => 4,
        ServiceState::Pending => 3,
        ServiceState::Maintenance => 2,
        ServiceState::Up => 1,
        ServiceState::Unknown => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ServiceHeartbeat;
    use time::macros::datetime;

    #[test]
    fn summary_aligns_checks_by_minute_and_marks_missing_data() {
        use ServiceState::{Down, Maintenance, Unknown, Up};

        let newest = datetime!(2026-11-25 10:00:00 UTC);
        let service = |checks: &[(i64, ServiceState)]| {
            let heartbeats = checks
                .iter()
                .map(|&(milliseconds_ago, state)| ServiceHeartbeat {
                    state,
                    time: Some(newest - Duration::milliseconds(milliseconds_ago)),
                })
                .collect();
            ServiceHealth::new(1, String::new(), heartbeats)
        };
        let history = summary_history(&[
            service(&[(195_000, Up), (135_000, Up), (75_000, Down), (0, Up)]),
            service(&[(200_000, Up), (150_000, Maintenance), (15_000, Up)]),
        ]);
        assert_eq!(history[..HISTORY_SLOTS - 4], [Unknown; HISTORY_SLOTS - 4]);
        assert_eq!(history[HISTORY_SLOTS - 4..], [Up, Maintenance, Down, Up]);
        let slow = summary_history(&[service(&[(300_000, Up), (0, Up)])]);
        assert_eq!(slow[HISTORY_SLOTS - 6..], [Up; 6]);
        let missed = summary_history(&[service(&[
            (600_000, Up),
            (480_000, Up),
            (360_000, Up),
            (0, Up),
        ])]);
        assert_eq!(
            missed[HISTORY_SLOTS - 7..],
            [Up, Up, Unknown, Unknown, Unknown, Unknown, Up]
        );
        let partial =
            summary_history(&[service(&[(60_000, Up), (0, Up)]), service(&[(20_000, Up)])]);
        assert_eq!(partial[HISTORY_SLOTS - 3..], [Unknown, Up, Up]);

        let paused = service(&[(518_460_000, Up), (518_400_000, Up)]);
        let with_paused = summary_history(&[service(&[(60_000, Down), (0, Up)]), paused]);
        assert_eq!(with_paused[HISTORY_SLOTS - 3..], [Unknown, Down, Up]);

        let fractional =
            summary_history(&[service(&[(120_700, Up), (60_200, Up)]), service(&[(0, Up)])]);
        assert_eq!(fractional[HISTORY_SLOTS - 1], Up);
    }
}
