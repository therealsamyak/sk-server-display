//! Minute buckets for the compact Services card.

use time::Duration;

use super::{ServiceHealth, ServiceState};

pub(crate) const HISTORY_SLOTS: usize = 24;

/// Checks of one service, oldest first, with their age at the newest check of
/// all services.
struct ServiceChecks {
    checks: Vec<(Duration, ServiceState)>,
    /// Usual time between two checks.
    cadence: Duration,
}

impl ServiceChecks {
    fn new(checks: Vec<(Duration, ServiceState)>) -> Self {
        let mut gaps: Vec<_> = checks
            .windows(2)
            .map(|pair| pair[0].0 - pair[1].0)
            .filter(|gap| gap.is_positive())
            .collect();
        gaps.sort();
        let median = gaps.get(gaps.len().saturating_sub(1) / 2);
        Self {
            cadence: median.copied().unwrap_or(Duration::MINUTE),
            checks,
        }
    }

    /// Worst result of a minute, or else the result before it until the next check
    /// is due. A missed check stays unknown.
    fn state_at(&self, minutes_ago: i64) -> ServiceState {
        let minute = Duration::minutes(minutes_ago);
        let in_minute = self
            .checks
            .iter()
            .filter(|(age, _)| age.whole_minutes() == minutes_ago)
            .map(|&(_, state)| state)
            .reduce(ServiceState::worst);
        let before = || {
            let (age, state) = self
                .checks
                .iter()
                .rfind(|(age, _)| age.whole_minutes() > minutes_ago)?;
            (*age - minute < self.cadence).then_some(*state)
        };
        in_minute.or_else(before).unwrap_or(ServiceState::Unknown)
    }
}

/// Worst state of each recent minute. A minute is unknown only when no service
/// has a result for it, so one paused or new service does not hide the others.
pub(super) fn summary_history(services: &[ServiceHealth]) -> [ServiceState; HISTORY_SLOTS] {
    let times = services.iter().flat_map(|service| &service.heartbeats);
    let Some(latest) = times.filter_map(|beat| beat.time).max() else {
        return [ServiceState::Unknown; HISTORY_SLOTS];
    };
    let services: Vec<_> = services
        .iter()
        .map(|service| {
            let beats = service.heartbeats.iter();
            let checks = beats.filter_map(|beat| Some((latest - beat.time?, beat.state)));
            ServiceChecks::new(checks.collect())
        })
        .collect();
    std::array::from_fn(|slot| {
        let minutes_ago = (HISTORY_SLOTS - 1 - slot) as i64;
        services
            .iter()
            .map(|service| service.state_at(minutes_ago))
            .fold(ServiceState::Unknown, ServiceState::worst)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::ServiceHeartbeat;
    use ServiceState::{Down, Maintenance, Unknown, Up};
    use time::macros::datetime;

    #[test]
    fn summary_aligns_checks_by_minute_and_marks_missing_data() {
        let newest = datetime!(2026-11-25 10:00:00 UTC);
        let service = |checks: &[(i64, ServiceState)]| {
            let beat = |&(milliseconds_ago, state)| ServiceHeartbeat {
                state,
                time: Some(newest - Duration::milliseconds(milliseconds_ago)),
            };
            ServiceHealth::new(1, String::new(), checks.iter().map(beat).collect())
        };
        let missed = [(600_000, Up), (480_000, Up), (360_000, Up), (0, Up)];
        for (name, services, expected) in [
            (
                "worst result of each minute",
                vec![
                    service(&[(195_000, Up), (135_000, Up), (75_000, Down), (0, Up)]),
                    service(&[(200_000, Up), (150_000, Maintenance), (15_000, Up)]),
                ],
                &[Unknown, Up, Maintenance, Down, Up][..],
            ),
            (
                "slow checks",
                vec![service(&[(300_000, Up), (0, Up)])],
                &[Up; 6],
            ),
            (
                "missed checks",
                vec![service(&missed)],
                &[Up, Up, Unknown, Unknown, Unknown, Unknown, Up],
            ),
            (
                "new service",
                vec![service(&[(60_000, Up), (0, Up)]), service(&[(20_000, Up)])],
                &[Unknown, Up, Up],
            ),
            (
                "paused service",
                vec![
                    service(&[(60_000, Down), (0, Up)]),
                    service(&[(518_460_000, Up), (518_400_000, Up)]),
                ],
                &[Unknown, Down, Up],
            ),
            (
                "fractions of a second",
                vec![service(&[(120_700, Up), (60_200, Up)]), service(&[(0, Up)])],
                &[Up],
            ),
        ] {
            let history = summary_history(&services);
            assert!(history.ends_with(expected), "{name}: {history:?}");
        }
    }
}
