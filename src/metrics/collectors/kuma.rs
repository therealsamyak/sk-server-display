//! Uptime Kuma collector: service health from a public status page.
//!
//! Each group of the status page is one service, named after an application. Its
//! monitors are the parts of that application, such as its containers.
//!
//! It reads the status page API that Uptime Kuma serves without sign-in.
//! It never uses the Kuma dashboard API, so it needs no credentials.

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};
use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};

use crate::metrics::model::{ServiceHealth, ServiceHeartbeat, ServiceState};

use super::MetricsServer;

#[derive(Clone, Debug, PartialEq)]
pub struct KumaSource {
    pub server: MetricsServer,
    pub status_page: String,
    pub poll_interval: Duration,
}

#[derive(Deserialize)]
struct KumaStatusPage {
    #[serde(rename = "publicGroupList")]
    groups: Vec<KumaGroup>,
}

#[derive(Deserialize)]
struct KumaGroup {
    id: u64,
    name: String,
    #[serde(rename = "monitorList")]
    monitors: Vec<KumaMonitor>,
}

#[derive(Deserialize)]
struct KumaMonitor {
    id: u64,
}

#[derive(Deserialize)]
struct KumaHeartbeats {
    /// Checks of each monitor by its ID.
    #[serde(rename = "heartbeatList")]
    heartbeats: HashMap<u64, Vec<KumaHeartbeat>>,
}

#[derive(Deserialize)]
struct KumaHeartbeat {
    status: u8,
    time: String,
}

impl From<&KumaHeartbeat> for ServiceHeartbeat {
    fn from(beat: &KumaHeartbeat) -> Self {
        Self {
            state: match beat.status {
                0 => ServiceState::Down,
                1 => ServiceState::Up,
                2 => ServiceState::Pending,
                3 => ServiceState::Maintenance,
                _ => ServiceState::Unknown,
            },
            time: parse_kuma_time(&beat.time),
        }
    }
}

impl KumaSource {
    fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let path = format!("{path}{}", self.status_page);
        let describe = |problem: &str| format!("Uptime Kuma {problem}");
        self.server.get_json(&path, describe)
    }

    pub fn read_services(&self) -> anyhow::Result<Vec<ServiceHealth>> {
        let page = self.get("/api/status-page/")?;
        let heartbeats = self.get("/api/status-page/heartbeat/")?;
        Ok(merge_kuma_services(page, &heartbeats))
    }
}

/// Joins the groups of the status page with the heartbeat history of their monitors.
fn merge_kuma_services(page: KumaStatusPage, heartbeats: &KumaHeartbeats) -> Vec<ServiceHealth> {
    let history = |monitor: &KumaMonitor| {
        let checks = heartbeats.heartbeats.get(&monitor.id);
        checks.into_iter().flatten().map(Into::into).collect()
    };
    page.groups
        .into_iter()
        .filter(|group| !group.monitors.is_empty())
        .map(|group| {
            let histories = group.monitors.iter().map(history).collect();
            ServiceHealth::new(group.id, group.name, combine_histories(histories))
        })
        .collect()
}

/// Combines the checks of all monitors of a group into one history.
///
/// A round has at most one check of each monitor, so the history has as many
/// checks as its most active monitor. The state of a round is the worst of the
/// latest states, so a group is down while one of its monitors is down.
fn combine_histories(mut histories: Vec<Vec<ServiceHeartbeat>>) -> Vec<ServiceHeartbeat> {
    if histories.len() == 1 {
        return histories.remove(0);
    }
    let mut latest = vec![ServiceState::Unknown; histories.len()];
    let mut checks: Vec<_> = histories
        .iter()
        .enumerate()
        .flat_map(|(monitor, history)| {
            history
                .iter()
                .filter_map(move |beat| Some((beat.time?, monitor, beat.state)))
        })
        .collect();
    checks.sort_by_key(|&(time, monitor, _)| (time, monitor));

    let mut combined = Vec::new();
    let mut rest = checks.as_slice();
    while !rest.is_empty() {
        let mut seen = vec![false; latest.len()];
        let end = rest
            .iter()
            .position(|&(_, monitor, _)| std::mem::replace(&mut seen[monitor], true))
            .unwrap_or(rest.len());
        let (round, later) = rest.split_at(end);
        rest = later;
        for &(_, monitor, state) in round {
            latest[monitor] = state;
        }
        let state = latest
            .iter()
            .copied()
            .fold(ServiceState::Unknown, ServiceState::worst);
        // An outage starts at the check that failed, not at an earlier one of the round.
        let cause = round.iter().find(|check| check.2 == state);
        combined.push(ServiceHeartbeat {
            state,
            time: Some(cause.unwrap_or(&round[0]).0),
        });
    }
    combined
}

/// Parses a Kuma heartbeat time, such as `2026-11-23 19:36:12.660`, in UTC.
fn parse_kuma_time(text: &str) -> Option<OffsetDateTime> {
    let format = format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second][optional [.[subsecond]]]"
    );
    PrimitiveDateTime::parse(text, format)
        .ok()
        .map(PrimitiveDateTime::assume_utc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn merges_status_page_with_heartbeats() {
        let page = serde_json::from_str(
            r#"{"publicGroupList": [
                {"id": 1, "name": "Media", "monitorList": [{"id": 7, "name": "Media server"}]},
                {"id": 2, "name": "Backup", "monitorList": [{"id": 9, "name": "Backup"}]},
                {"id": 3, "name": "New", "monitorList": [{"id": 12, "name": "New"}]},
                {"id": 4, "name": "Empty", "monitorList": []}
            ]}"#,
        );
        let heartbeats = serde_json::from_str(
            r#"{"heartbeatList": {
                "7": [{"status": 0, "time": "2026-11-23 19:35:12.100", "msg": "old"},
                      {"status": 1, "time": "2026-11-23 19:36:12.660", "msg": ""}],
                "9": [{"status": 0, "time": "2026-11-23 19:36:00", "msg": "timeout"}]
            }, "uptimeList": {"7_24": 1, "9_24": 0.875}}"#,
        );
        let beat = |state, time| ServiceHeartbeat {
            state,
            time: Some(time),
        };
        let media = vec![
            beat(ServiceState::Down, datetime!(2026-11-23 19:35:12.1 UTC)),
            beat(ServiceState::Up, datetime!(2026-11-23 19:36:12.66 UTC)),
        ];
        let backup = vec![beat(ServiceState::Down, datetime!(2026-11-23 19:36 UTC))];
        assert_eq!(
            merge_kuma_services(page.unwrap(), &heartbeats.unwrap()),
            [
                ServiceHealth::new(1, "Media".into(), media),
                ServiceHealth::new(2, "Backup".into(), backup),
                ServiceHealth::new(3, "New".into(), Vec::new()),
            ]
        );
    }

    /// Checks of one monitor: the second of each check, and its state.
    fn history(checks: &[(i64, ServiceState)]) -> Vec<ServiceHeartbeat> {
        checks
            .iter()
            .map(|&(second, state)| ServiceHeartbeat {
                state,
                time: Some(datetime!(2026-11-23 19:00 UTC) + time::Duration::seconds(second)),
            })
            .collect()
    }

    #[test]
    fn a_group_is_down_while_one_monitor_is_down() {
        use ServiceState::{Down, Pending, Up};
        let web = history(&[(0, Up), (60, Up), (120, Up), (180, Up), (240, Up)]);
        let database = history(&[(1, Up), (61, Pending), (121, Down), (181, Down), (241, Up)]);
        let combined = combine_histories(vec![web, database]);
        // A failed round has the time of the check that failed.
        let expected = [(0, Up), (61, Pending), (121, Down), (181, Down), (240, Up)];
        assert_eq!(combined, history(&expected));

        let service = ServiceHealth::new(1, "Shop".into(), combined[..4].to_vec());
        assert_eq!(service.state(), Down);
        let start = service.outage_start.unwrap();
        assert_eq!(start.at, datetime!(2026-11-23 19:01:01 UTC));
        assert!(!start.may_be_earlier);
    }

    #[test]
    fn a_group_keeps_the_state_of_a_slower_monitor() {
        use ServiceState::{Down, Up};
        let fast = history(&[(0, Up), (20, Up), (40, Up), (60, Up)]);
        let slow = history(&[(10, Down), (55, Up)]);
        let combined = combine_histories(vec![fast, slow, Vec::new()]);
        let expected = [(10, Down), (20, Down), (40, Up), (60, Up)];
        assert_eq!(combined, history(&expected));
        assert!(combine_histories(vec![Vec::new(), Vec::new()]).is_empty());
    }
}
