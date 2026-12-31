//! Glances collector: host metrics from the Glances REST APIs v4 and v5.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context as _;
use serde::Deserialize;

use crate::{
    metrics::collector::{DetailWatch, has_same_http_settings, is_virtual_network_interface},
    metrics::collectors::tailscale::TailnetHostCollector,
    metrics::model::{FeedData, HOST_PROCESS_LIMIT, HostMetrics, HostPresence, HostProcess},
};

use super::glances_uptime::parse_glances_uptime;
use super::request_metrics;

/// Time between two reads of the disk space and the uptime. The app counts the
/// uptime on by itself between them.
const SLOW_READING_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct GlancesCollector {
    pub base_url: String,
    pub agent: ureq::Agent,
    pub use_v5: Arc<AtomicBool>,
    /// Processes, for an open btop window.
    pub processes: DetailWatch,
    /// Core usage, for an expanded card or an open btop window.
    pub cores: DetailWatch,
    /// Readings that change slowly, shared by the poll workers of the host.
    pub slow_readings: Arc<Mutex<SlowGlancesReadings>>,
    /// Whether the host offers the btop view.
    pub show_btop: bool,
    /// Tailscale presence for the card when Glances does not answer.
    pub presence: Option<TailnetHostCollector>,
}

/// Answers from Glances that several polls use. A failed request leaves none, so
/// the next poll asks again.
#[derive(Debug, Default)]
pub struct SlowGlancesReadings {
    disk: Option<SlowReading<Option<DiskSpace>>>,
    uptime_seconds: Option<SlowReading<u64>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskSpace {
    used: u64,
    size: u64,
}

#[derive(Clone, Copy, Debug)]
struct SlowReading<T> {
    value: T,
    read_at: Instant,
}

impl<T: Copy> SlowReading<T> {
    /// The reading in `slot` and its age, after a new read if it is too old.
    fn read_or_reuse(
        slot: &mut Option<Self>,
        now: Instant,
        read: impl FnOnce() -> Option<T>,
    ) -> Option<(T, Duration)> {
        let age = |reading: &Self| now.saturating_duration_since(reading.read_at);
        if slot
            .as_ref()
            .is_none_or(|reading| age(reading) >= SLOW_READING_INTERVAL)
        {
            *slot = read().map(|value| Self {
                value,
                read_at: now,
            });
        }
        slot.as_ref().map(|reading| (reading.value, age(reading)))
    }
}

#[derive(Deserialize)]
struct GlancesCpu {
    total: f32,
}

#[derive(Deserialize)]
struct GlancesCoreCpu {
    cpu_number: usize,
    total: f32,
}

#[derive(Deserialize)]
pub(crate) struct GlancesInterface {
    pub interface_name: String,
    /// Bytes received and sent since Glances started. `bytes_all` counts
    /// only the last update interval, so it changes with each poll.
    pub bytes_all_gauge: u64,
    pub bytes_recv_rate_per_sec: Option<f64>,
    pub bytes_sent_rate_per_sec: Option<f64>,
}

#[derive(Deserialize)]
struct GlancesProcess {
    pid: u32,
    name: String,
    cpu_percent: Option<f32>,
    memory_info: Option<GlancesProcessMemory>,
}

#[derive(Deserialize)]
struct GlancesProcessMemory {
    rss: u64,
}

#[derive(Deserialize)]
struct GlancesMemory {
    total: u64,
    used: u64,
}

#[derive(Deserialize)]
struct GlancesLoad {
    min1: f32,
}

#[derive(Deserialize)]
pub(crate) struct GlancesSensor {
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: f32,
}

#[derive(Deserialize)]
pub(crate) struct GlancesFilesystem {
    /// Device path, such as `/dev/sda1`.
    #[serde(default)]
    pub device_name: String,
    pub size: u64,
    pub used: u64,
}

#[derive(Deserialize)]
struct Rows<T> {
    data: Vec<T>,
}

#[derive(Deserialize)]
struct Uptime {
    seconds: u64,
}

#[derive(Deserialize)]
struct NetworkV5 {
    interface_name: String,
    bytes_recv_cumul: u64,
    bytes_sent_cumul: u64,
    bytes_recv: Option<f64>,
    bytes_sent: Option<f64>,
}

struct Api<'a> {
    collector: &'a GlancesCollector,
    v5: bool,
}

impl Api<'_> {
    fn rows<T: serde::de::DeserializeOwned>(&self, plugin: &str) -> Vec<T> {
        self.try_rows(plugin).unwrap_or_default()
    }

    fn try_rows<T: serde::de::DeserializeOwned>(&self, plugin: &str) -> anyhow::Result<Vec<T>> {
        if self.v5 {
            self.get::<Rows<T>>(plugin).map(|rows| rows.data)
        } else {
            self.get(plugin)
        }
    }

    fn uptime_seconds(&self) -> Option<u64> {
        if self.v5 {
            self.get::<Uptime>("uptime").ok().map(|u| u.seconds)
        } else {
            self.get::<String>("uptime")
                .ok()
                .and_then(|text| parse_glances_uptime(&text))
        }
    }

    fn disk_space(&self) -> Option<Option<DiskSpace>> {
        let filesystems = self.try_rows("fs").ok()?;
        Some(main_filesystem(&filesystems).map(|fs| DiskSpace {
            used: fs.used,
            size: fs.size,
        }))
    }

    fn interfaces(&self) -> Vec<GlancesInterface> {
        if !self.v5 {
            return self.rows("network");
        }
        self.rows::<NetworkV5>("network")
            .into_iter()
            .map(|row| GlancesInterface {
                interface_name: row.interface_name,
                bytes_all_gauge: row.bytes_recv_cumul.saturating_add(row.bytes_sent_cumul),
                bytes_recv_rate_per_sec: row.bytes_recv,
                bytes_sent_rate_per_sec: row.bytes_sent,
            })
            .collect()
    }

    fn get<T: serde::de::DeserializeOwned>(&self, plugin: &str) -> anyhow::Result<T> {
        let version = if self.v5 { 5 } else { 4 };
        let url = format!("{}/api/{version}/{plugin}", self.collector.base_url);
        request_metrics(&self.collector.agent, &url)
            .with_context(|| format!("Glances request failed: {plugin}"))?
            .body_mut()
            .read_json()
            .with_context(|| format!("Glances response is not valid: {plugin}"))
    }
}

impl GlancesCollector {
    /// Whether both read the same server and fallback device. See `reads_same_source`.
    pub fn reads_same_glances(&self, other: &Self) -> bool {
        self.base_url == other.base_url
            && has_same_http_settings(&self.agent, &other.agent)
            && match (&self.presence, &other.presence) {
                (Some(a), Some(b)) => a.reads_same_device(b),
                (a, b) => a.is_none() && b.is_none(),
            }
    }

    /// Reads host metrics. When Glances does not answer and Tailscale knows
    /// the host, reads its presence instead: a laptop that sleeps, or a host
    /// without Glances yet, is a normal state and not a failed feed. This
    /// call blocks; run it on a background thread.
    pub fn fetch_glances_reading(&self) -> anyhow::Result<FeedData> {
        let error = match self.fetch_glances_metrics() {
            Ok(metrics) => return Ok(FeedData::Host(metrics)),
            Err(error) => error,
        };
        // The host can restart before it answers again.
        *self.slow_readings() = SlowGlancesReadings::default();
        match self
            .presence
            .as_ref()
            .and_then(|presence| presence.fetch_fallback_presence().ok())
        {
            Some(device) => Ok(FeedData::HostPresence(HostPresence {
                device,
                metrics_error: Some(format!("{error:#}")),
            })),
            None => Err(error),
        }
    }

    /// Reads all file systems. This call blocks; run it on a background thread.
    pub(crate) fn fetch_glances_filesystems(&self) -> anyhow::Result<Vec<GlancesFilesystem>> {
        let (api, _) = self.detect_api_version()?;
        Ok(api.rows("fs"))
    }

    /// Finds the API version that answers, and returns the CPU reading of the probe.
    fn detect_api_version(&self) -> anyhow::Result<(Api<'_>, GlancesCpu)> {
        // Remember the working version across poll-worker clones. Only a missing
        // CPU endpoint signals a version change, not auth or transport failures.
        let mut api = Api {
            collector: self,
            v5: self.use_v5.load(Ordering::Relaxed),
        };
        let cpu: GlancesCpu = match api.get("cpu") {
            Err(err)
                if matches!(
                    err.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::StatusCode(404))
                ) =>
            {
                api.v5 = !api.v5;
                let cpu = api.get("cpu")?;
                self.use_v5.store(api.v5, Ordering::Relaxed);
                cpu
            }
            result => result?,
        };
        Ok((api, cpu))
    }

    fn slow_readings(&self) -> MutexGuard<'_, SlowGlancesReadings> {
        self.slow_readings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the main disk and the uptime, or reuses recent answers.
    fn slow_metrics(&self, api: &Api) -> (Option<DiskSpace>, Option<u64>) {
        let now = Instant::now();
        let mut slow = self.slow_readings();
        let disk = SlowReading::read_or_reuse(&mut slow.disk, now, || api.disk_space());
        let uptime =
            SlowReading::read_or_reuse(&mut slow.uptime_seconds, now, || api.uptime_seconds());
        (
            disk.and_then(|(disk, _)| disk),
            uptime.map(|(seconds, age)| seconds.saturating_add(age.as_secs())),
        )
    }

    fn fetch_glances_metrics(&self) -> anyhow::Result<HostMetrics> {
        let (api, cpu) = self.detect_api_version()?;
        let memory: GlancesMemory = api.get("mem")?;
        let load: Option<GlancesLoad> = api.get("load").ok();
        let sensors = api.rows("sensors");
        let (disk, uptime_seconds) = self.slow_metrics(&api);
        let mut cores = if self.cores.active() {
            api.rows::<GlancesCoreCpu>("percpu")
        } else {
            Vec::new()
        };
        cores.sort_by_key(|core| core.cpu_number);
        let interfaces = api.interfaces();
        let interface = main_network_interface(&interfaces);
        // Glances caps this sample using its own process sort order. The
        // CPU sort below only ranks those returned rows.
        let mut processes: Vec<HostProcess> = if self.processes.active() {
            api.get::<Vec<GlancesProcess>>(&format!("processlist/top/{HOST_PROCESS_LIMIT}"))
                .unwrap_or_default()
                .into_iter()
                .map(|process| HostProcess {
                    pid: process.pid,
                    name: process.name,
                    cpu_percent: process.cpu_percent.unwrap_or_default(),
                    memory_bytes: process.memory_info.map_or(0, |memory| memory.rss),
                })
                .collect()
        } else {
            Vec::new()
        };
        processes.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then(b.memory_bytes.cmp(&a.memory_bytes))
        });
        processes.truncate(HOST_PROCESS_LIMIT);

        Ok(HostMetrics {
            cpu_percent: Some(cpu.total),
            core_percents: cores.into_iter().map(|core| core.total).collect(),
            memory_used_bytes: Some(memory.used),
            memory_total_bytes: Some(memory.total),
            disk_used_bytes: disk.map(|fs| fs.used),
            disk_total_bytes: disk.map(|fs| fs.size),
            temperature_celsius: cpu_temperature(&sensors),
            load_1m: load.map(|load| load.min1),
            uptime_seconds,
            network_receive_rate: interface.and_then(|i| i.bytes_recv_rate_per_sec),
            network_send_rate: interface.and_then(|i| i.bytes_sent_rate_per_sec),
            processes,
        })
    }
}

/// Picks the main network interface: the physical one with the most traffic.
pub(crate) fn main_network_interface(interfaces: &[GlancesInterface]) -> Option<&GlancesInterface> {
    interfaces
        .iter()
        .filter(|i| !is_virtual_network_interface(&i.interface_name))
        .max_by_key(|i| i.bytes_all_gauge)
}

/// Picks the main filesystem: the largest one. On macOS, the APFS volumes
/// of one container all report the container size, so the volume with the
/// most used space wins: `/System/Volumes/Data`, where user data lives.
pub(crate) fn main_filesystem(filesystems: &[GlancesFilesystem]) -> Option<&GlancesFilesystem> {
    filesystems.iter().max_by_key(|fs| (fs.size, fs.used))
}

/// Picks the CPU temperature from Glances sensors: the CPU package sensor,
/// then the AMD `Tctl` sensor, then the hottest core sensor, then the hottest
/// CPU or SoC thermal zone of an ARM board, such as `cpu_thermal 0`.
pub(crate) fn cpu_temperature(sensors: &[GlancesSensor]) -> Option<f32> {
    let cores = || sensors.iter().filter(|s| s.kind == "temperature_core");
    cores()
        .find(|s| s.label.starts_with("Package id"))
        .or_else(|| cores().find(|s| s.label == "Tctl"))
        .map(|s| s.value)
        .or_else(|| {
            cores()
                .filter(|s| s.label.starts_with("Core"))
                .map(|s| s.value)
                .reduce(f32::max)
        })
        .or_else(|| {
            cores()
                .filter(|s| is_arm_cpu_thermal_zone(&s.label))
                .map(|s| s.value)
                .reduce(f32::max)
        })
}

/// Matches Linux thermal zone names by their CPU or SoC prefix. Other zones,
/// such as `gpu_thermal`, do not match.
fn is_arm_cpu_thermal_zone(label: &str) -> bool {
    let zone = label.split(' ').next().unwrap_or_default();
    zone == "soc_thermal" || (zone.starts_with("cpu") && zone.ends_with("thermal"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{collectors::tailscale::TailscaleStatusReader, model::TailnetDevice};

    #[test]
    fn glances_falls_back_to_tailscale_presence() {
        let asleep = TailnetDevice {
            name: "laptop".into(),
            os: "macOS".into(),
            online: false,
            is_self: false,
            last_seen: None,
        };
        let collector = |presence| GlancesCollector {
            show_btop: false,
            processes: Default::default(),
            cores: Default::default(),
            slow_readings: Default::default(),
            use_v5: Default::default(),
            // Port 9 on the loopback address refuses the connection.
            base_url: "http://127.0.0.1:9".into(),
            agent: ureq::Agent::new_with_defaults(),
            presence,
        };
        let device = TailnetHostCollector {
            name: "laptop".into(),
            reader: TailscaleStatusReader::tailscale_reader_with_devices(vec![asleep.clone()]),
        };
        let Ok(FeedData::HostPresence(presence)) = collector(Some(device)).fetch_glances_reading()
        else {
            panic!("expected the Tailscale presence of the host");
        };
        assert_eq!(presence.device, asleep);
        assert!(presence.metrics_error.is_some());
        // A host without a configured fallback keeps the Glances error.
        assert!(collector(None).fetch_glances_reading().is_err());
    }

    fn sensor(label: &str, value: f32) -> GlancesSensor {
        GlancesSensor {
            label: label.into(),
            kind: "temperature_core".into(),
            value,
        }
    }

    fn interface(name: &str, bytes_all_gauge: u64) -> GlancesInterface {
        GlancesInterface {
            interface_name: name.into(),
            bytes_all_gauge,
            bytes_recv_rate_per_sec: Some(1.0),
            bytes_sent_rate_per_sec: Some(2.0),
        }
    }

    #[test]
    fn slow_reading_is_reused_until_the_interval_ends() {
        let start = Instant::now();
        let mut slot = None;
        let mut read = |after: Duration, answer| {
            SlowReading::read_or_reuse(&mut slot, start + after, || answer)
        };
        // A failed request does not count as a reading.
        assert_eq!(read(Duration::ZERO, None), None);
        assert_eq!(read(Duration::ZERO, Some(1)), Some((1, Duration::ZERO)));
        let almost = SLOW_READING_INTERVAL - Duration::from_secs(1);
        assert_eq!(read(almost, Some(2)), Some((1, almost)));
        assert_eq!(
            read(SLOW_READING_INTERVAL, Some(3)),
            Some((3, Duration::ZERO))
        );
        assert_eq!(read(SLOW_READING_INTERVAL * 2, None), None);
    }

    #[test]
    fn picks_busiest_physical_interface() {
        let interfaces = [
            interface("lo", 900),
            interface("tailscale0", 800),
            interface("docker0", 700),
            interface("eth0", 500),
            interface("wlan0", 100),
        ];
        let main = main_network_interface(&interfaces).unwrap();
        assert_eq!(main.interface_name, "eth0");
        // macOS: Tailscale and Apple wireless links are not physical.
        let interfaces = [
            interface("utun4", 900),
            interface("awdl0", 800),
            interface("llw0", 700),
            interface("en1", 500),
        ];
        let main = main_network_interface(&interfaces).unwrap();
        assert_eq!(main.interface_name, "en1");
    }

    #[test]
    fn picks_the_apfs_data_volume() {
        let fs = |size: u64, used: u64| GlancesFilesystem {
            device_name: String::new(),
            size,
            used,
        };
        // `/`, `/System/Volumes/Data`, and `/System/Volumes/Update/mnt1`.
        let filesystems = [fs(460, 15), fs(460, 197), fs(460, 15), fs(4, 2)];
        assert_eq!(main_filesystem(&filesystems).unwrap().used, 197);
    }

    #[test]
    fn prefers_package_temperature() {
        let sensors = [sensor("Core 0", 41.0), sensor("Package id 0", 49.0)];
        assert_eq!(cpu_temperature(&sensors), Some(49.0));
        let cores = [
            sensor("Core 0", 41.0),
            sensor("Core 1", 52.0),
            sensor("acpitz 0", 27.0),
        ];
        assert_eq!(cpu_temperature(&cores), Some(52.0));
        assert_eq!(cpu_temperature(&[sensor("acpitz 0", 27.0)]), None);
    }

    #[test]
    fn falls_back_to_arm_cpu_thermal_zones() {
        let others = [
            sensor("gpu_thermal 0", 70.0),
            sensor("rp1_adc 0", 65.0),
            sensor("Composite", 60.0),
            sensor("edge", 55.0),
        ];
        assert_eq!(cpu_temperature(&others), None);
        for label in ["cpu_thermal 0", "cpu0_thermal 0", "soc_thermal 0"] {
            let sensors = [sensor("gpu_thermal 0", 70.0), sensor(label, 48.0)];
            assert_eq!(cpu_temperature(&sensors), Some(48.0), "{label}");
        }
        let cores = [sensor("cpu_thermal 0", 60.0), sensor("Core 0", 41.0)];
        assert_eq!(cpu_temperature(&cores), Some(41.0));
    }
}
