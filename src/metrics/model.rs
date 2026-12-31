//! Status model: the readings that the status collectors produce.

use time::OffsetDateTime;

use super::agent_usage::UsageSummary;

/// Host metrics from one machine: CPU, memory, disk, temperature, and uptime.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostMetrics {
    pub cpu_percent: Option<f32>,
    /// Usage of each logical CPU core, in core order.
    pub core_percents: Vec<f32>,
    pub memory_used_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    pub disk_used_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub temperature_celsius: Option<f32>,
    pub load_1m: Option<f32>,
    pub uptime_seconds: Option<u64>,
    /// Network receive rate of the main interface, in bytes per second.
    pub network_receive_rate: Option<f64>,
    /// Network send rate of the main interface, in bytes per second.
    pub network_send_rate: Option<f64>,
    /// Server-selected process sample for the btop window, highest CPU use first.
    pub processes: Vec<HostProcess>,
}

/// Number of processes that a host reading keeps for the btop window.
pub const HOST_PROCESS_LIMIT: usize = 16;

/// One running process on a host, for the btop window process list.
#[derive(Clone, Debug, PartialEq)]
pub struct HostProcess {
    pub pid: u32,
    pub name: String,
    /// CPU use, where 100 is one full core.
    pub cpu_percent: f32,
    /// Resident memory, in bytes.
    pub memory_bytes: u64,
}

/// Sorts the processes by CPU use and keeps those that the btop window shows.
pub fn busiest_processes(processes: impl Iterator<Item = HostProcess>) -> Vec<HostProcess> {
    let mut processes: Vec<_> = processes.collect();
    processes.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then(b.memory_bytes.cmp(&a.memory_bytes))
            .then(a.pid.cmp(&b.pid))
    });
    processes.truncate(HOST_PROCESS_LIMIT);
    processes
}

/// Service health state, as Uptime Kuma reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    Up,
    Down,
    Pending,
    Maintenance,
    /// No heartbeat yet.
    Unknown,
}

impl ServiceState {
    /// The state that needs more attention. A known state always wins over an unknown one.
    pub fn worst(self, other: Self) -> Self {
        std::cmp::max_by_key(self, other, |state| match state {
            Self::Down => 4,
            Self::Pending => 3,
            Self::Maintenance => 2,
            Self::Up => 1,
            Self::Unknown => 0,
        })
    }
}

/// One service check, with its timestamp when the source provides a valid time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceHeartbeat {
    pub state: ServiceState,
    pub time: Option<OffsetDateTime>,
}

/// Service health: one application, which is a group on an Uptime Kuma status page.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceHealth {
    /// Group ID in Uptime Kuma. It stays the same when the name changes.
    pub id: u64,
    pub name: String,
    /// Recent service checks, oldest first.
    pub heartbeats: Vec<ServiceHeartbeat>,
    /// Start of the current outage, if the service is down and a check has a time.
    pub outage_start: Option<OutageStart>,
}

/// Start of a service outage, as far as the checks show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutageStart {
    pub at: OffsetDateTime,
    /// The checks do not reach the start, so the outage can be older than `at`.
    pub may_be_earlier: bool,
}

impl OutageStart {
    /// Finds the first check of the failure at the end of `heartbeats`. The
    /// pending retries before the first down result are part of the outage.
    fn from_heartbeats(heartbeats: &[ServiceHeartbeat]) -> Option<Self> {
        if heartbeats.last()?.state != ServiceState::Down {
            return None;
        }
        let before = heartbeats
            .iter()
            .rposition(|beat| !matches!(beat.state, ServiceState::Down | ServiceState::Pending));
        let failing = &heartbeats[before.map_or(0, |index| index + 1)..];
        Some(Self {
            at: failing.iter().find_map(|beat| beat.time)?,
            may_be_earlier: before.is_none() || failing[0].time.is_none(),
        })
    }
}

impl ServiceHealth {
    pub fn new(id: u64, name: String, heartbeats: Vec<ServiceHeartbeat>) -> Self {
        Self {
            id,
            name,
            outage_start: OutageStart::from_heartbeats(&heartbeats),
            heartbeats,
        }
    }

    /// Keeps the outage start of the previous reading after the checks that
    /// show it leave the history. The two histories must overlap: a recovery
    /// in a gap between them would be unknown.
    pub fn keep_outage_start(&mut self, previous: &Self) {
        let (Some(start), Some(known)) = (self.outage_start, previous.outage_start) else {
            return;
        };
        let previous_check = previous.heartbeats.iter().rev().find_map(|beat| beat.time);
        if start.may_be_earlier
            && known.at <= start.at
            && previous_check.is_some_and(|at| at >= start.at)
        {
            self.outage_start = Some(known);
        }
    }

    pub fn state(&self) -> ServiceState {
        self.heartbeats
            .last()
            .map_or(ServiceState::Unknown, |beat| beat.state)
    }
}

/// Disk health state, as Scrutiny reports it. Ordered from best to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiskState {
    Passed,
    Unknown,
    /// A SMART attribute crossed a Scrutiny failure threshold.
    FailedScrutiny,
    /// The drive's own SMART check failed.
    FailedSmart,
    /// Both checks failed.
    FailedBoth,
}

/// Disk health: SMART status of one drive.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskHealth {
    pub device: String,
    /// Used space of the file systems on the disk, if known.
    pub used_bytes: Option<u64>,
    /// Size of those file systems, or of the drive when `used_bytes` is `None`.
    pub capacity_bytes: Option<u64>,
    pub state: DiskState,
    pub temperature_celsius: Option<f32>,
}

/// Disk volume: one drive, or the drives of one RAID array with their shared space.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskVolume {
    /// `None` for one drive.
    pub raid_level: Option<u8>,
    pub drives: Vec<DiskHealth>,
    pub used_bytes: Option<u64>,
    pub capacity_bytes: Option<u64>,
}

impl From<DiskHealth> for DiskVolume {
    fn from(drive: DiskHealth) -> Self {
        Self {
            raid_level: None,
            used_bytes: drive.used_bytes,
            capacity_bytes: drive.capacity_bytes,
            drives: vec![drive],
        }
    }
}

/// Tailnet device: one machine in the Tailscale network.
#[derive(Clone, Debug, PartialEq)]
pub struct TailnetDevice {
    pub name: String,
    pub os: String,
    pub online: bool,
    /// `true` for the machine that runs the status display.
    pub is_self: bool,
    pub last_seen: Option<OffsetDateTime>,
}

/// One reading from one status collector.
#[derive(Clone, Debug, PartialEq)]
pub enum FeedData {
    Host(HostMetrics),
    Services(Vec<ServiceHealth>),
    Disks(Vec<DiskVolume>),
    Tailnet(Vec<TailnetDevice>),
    /// One host card without metrics: its Tailscale presence.
    HostPresence(HostPresence),
    /// Coding agent tokens, or why the source gave none. The card shows both.
    Usage(Result<Box<UsageSummary>, &'static str>),
}

/// Host presence: a host card from Tailscale, for a host that gives no
/// metrics now.
#[derive(Clone, Debug, PartialEq)]
pub struct HostPresence {
    pub device: TailnetDevice,
    /// Why the metrics are missing, such as a failed Glances request. `None`
    /// for a host without a metrics server.
    pub metrics_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ServiceState::{Down, Maintenance, Pending, Unknown, Up};
    use time::{Duration, macros::datetime};

    const FIRST_CHECK: OffsetDateTime = datetime!(2026-11-25 10:00:00 UTC);

    /// A service with one check each minute, from minute `first`.
    fn service(first: i64, states: &[ServiceState]) -> ServiceHealth {
        let heartbeats = (first..)
            .zip(states)
            .map(|(minute, &state)| ServiceHeartbeat {
                state,
                time: Some(FIRST_CHECK + Duration::minutes(minute)),
            })
            .collect();
        ServiceHealth::new(1, "Example".into(), heartbeats)
    }

    /// Minute of the outage start, and whether it may be earlier.
    fn outage(service: &ServiceHealth) -> Option<(i64, bool)> {
        let start = service.outage_start?;
        Some((
            (start.at - FIRST_CHECK).whole_minutes(),
            start.may_be_earlier,
        ))
    }

    #[test]
    fn outage_starts_at_the_first_failed_check_of_the_last_run() {
        for (states, expected) in [
            (&[Up, Down, Up, Down, Down][..], Some((3, false))),
            (&[Up, Pending, Pending, Down], Some((1, false))),
            (&[Down, Maintenance, Down], Some((2, false))),
            (&[Pending, Down, Down], Some((0, true))),
            (&[Down, Down, Up], None),
            (&[Up, Pending], None),
            (&[Down, Maintenance], None),
            (&[Down, Unknown], None),
            (&[], None),
        ] {
            assert_eq!(outage(&service(0, states)), expected, "{states:?}");
        }
    }

    #[test]
    fn outage_start_does_not_invent_a_missing_check_time() {
        let mut beats = service(0, &[Up, Down, Down]).heartbeats;
        beats[1].time = None;
        let outage = |beats| outage(&ServiceHealth::new(1, String::new(), beats));
        assert_eq!(outage(beats.clone()), Some((2, true)));
        beats[2].time = None;
        assert_eq!(outage(beats), None);
    }

    #[test]
    fn known_outage_start_stays_after_its_checks_leave_the_history() {
        let known = service(0, &[Up, Down, Down, Down]);
        let next = |first, states| {
            let mut service = service(first, states);
            service.keep_outage_start(&known);
            outage(&service)
        };
        assert_eq!(next(1, &[Down, Down, Down]), Some((1, false)));
        assert_eq!(next(3, &[Down, Down, Down]), Some((1, false)));
        // The service can recover and fail again between two separate histories.
        assert_eq!(next(4, &[Down, Down]), Some((4, true)));
        assert_eq!(next(2, &[Down, Up, Down]), Some((4, false)));
        assert_eq!(next(2, &[Down, Down, Up]), None);
    }
}
