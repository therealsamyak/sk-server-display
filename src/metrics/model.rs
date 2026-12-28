//! Status model: the readings that the status collectors produce.

use time::OffsetDateTime;

use super::agent_usage::UsageReading;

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

/// One service check, with its timestamp when the source provides a valid time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceHeartbeat {
    pub state: ServiceState,
    pub time: Option<OffsetDateTime>,
}

/// Service health: one Uptime Kuma monitor on a status page.
#[derive(Clone, Debug, PartialEq)]
pub struct ServiceHealth {
    pub name: String,
    /// Recent service checks in the status page's oldest-to-newest order.
    pub heartbeats: Vec<ServiceHeartbeat>,
}

impl ServiceHealth {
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

/// Disk volume: one drive, or the drives of one RAID 1 mirror with their shared space.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskVolume {
    /// Label of the mirror. `None` for one drive.
    pub mirror_name: Option<String>,
    pub drives: Vec<DiskHealth>,
    pub used_bytes: Option<u64>,
    pub capacity_bytes: Option<u64>,
}

impl From<DiskHealth> for DiskVolume {
    fn from(drive: DiskHealth) -> Self {
        Self {
            mirror_name: None,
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
    /// Coding agent tokens of the last seven days.
    Usage(Box<UsageReading>),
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
