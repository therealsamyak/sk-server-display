//! Minute buckets for the compact Services card.

use super::{ServiceHealth, ServiceState};
use time::Duration;

pub(crate) const HISTORY_SLOTS: usize = 24;

pub(super) fn summary_history(services: &[ServiceHealth]) -> [ServiceState; HISTORY_SLOTS] {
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
                *slot =
                    Some(slot.map_or(beat.state, |state: ServiceState| state.worst(beat.state)));
            }
        }
        for ((state, minute), prior) in summary.iter_mut().zip(minutes).zip(carried) {
            *state = state.worst(minute.or(prior).unwrap_or(ServiceState::Unknown));
        }
    }
    summary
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
