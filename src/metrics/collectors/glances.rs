//! Glances collector: host metrics from the Glances REST APIs v4 and v5.

use std::time::{Duration, Instant};

use serde::{Deserialize, de::DeserializeOwned};

use crate::metrics::{
    collector::{HostDetail, TAILNET_POLL_INTERVAL},
    model::{
        FeedData, HOST_PROCESS_LIMIT, HostMetrics, HostPresence, HostProcess, busiest_processes,
    },
};

use super::{MetricsServer, is_virtual_network_interface, tailscale::TailnetHost};

/// Time between two reads of the disk space and the uptime. The app counts the
/// uptime on by itself between them.
const SLOW_READING_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub struct GlancesSource {
    pub server: MetricsServer,
    /// Device to show when Glances does not answer.
    pub fallback: Option<TailnetHost>,
}

#[derive(Default)]
pub struct GlancesState {
    /// The server answered on API v5 before, and not on v4.
    uses_v5: bool,
    slow: Option<SlowReadings>,
}

#[derive(Clone)]
struct SlowReadings {
    read_at: Instant,
    main_disk: Option<Filesystem>,
    uptime_seconds: Option<u64>,
}

/// List of a plugin. API v5 wraps it in an object.
#[derive(Deserialize)]
#[serde(untagged)]
enum Rows<T> {
    V5 { data: Vec<T> },
    V4(Vec<T>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Uptime {
    V5 { seconds: u64 },
    V4(String),
}

#[derive(Deserialize)]
struct Cpu {
    total: f32,
}

#[derive(Deserialize)]
struct Core {
    cpu_number: usize,
    total: f32,
}

#[derive(Deserialize)]
struct Memory {
    total: u64,
    used: u64,
}

#[derive(Deserialize)]
struct Load {
    min1: f32,
}

/// Traffic since Glances started, and the rates. In v4, `bytes_all` and
/// `bytes_recv` count only the last update interval.
#[derive(Deserialize)]
#[serde(untagged)]
enum Interface {
    V5 {
        interface_name: String,
        bytes_recv_cumul: u64,
        bytes_sent_cumul: u64,
        bytes_recv: Option<f64>,
        bytes_sent: Option<f64>,
    },
    V4 {
        interface_name: String,
        bytes_all_gauge: u64,
        bytes_recv_rate_per_sec: Option<f64>,
        bytes_sent_rate_per_sec: Option<f64>,
    },
}

#[derive(Deserialize)]
struct Sensor {
    label: String,
    #[serde(rename = "type")]
    kind: String,
    value: f32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Filesystem {
    /// Device path, such as `/dev/sda1`.
    #[serde(default)]
    pub device_name: String,
    pub size: u64,
    pub used: u64,
}

#[derive(Deserialize)]
struct Process {
    pid: u32,
    name: String,
    cpu_percent: Option<f32>,
    memory_info: Option<ProcessMemory>,
}

#[derive(Deserialize)]
struct ProcessMemory {
    rss: u64,
}

struct Api<'a> {
    server: &'a MetricsServer,
    version: u8,
}

impl<'a> Api<'a> {
    /// Finds the API version that answers, and reads the CPU with it.
    fn connect(server: &'a MetricsServer, uses_v5: &mut bool) -> anyhow::Result<(Self, Cpu)> {
        let api = |uses_v5: bool| Self {
            server,
            version: if uses_v5 { 5 } else { 4 },
        };
        let first = api(*uses_v5);
        match first.get("cpu") {
            Ok(cpu) => Ok((first, cpu)),
            // Only a missing endpoint means another version, not a transport failure.
            Err(error) if matches!(error.downcast_ref(), Some(ureq::Error::StatusCode(404))) => {
                let other = api(!*uses_v5);
                let cpu = other.get("cpu")?;
                *uses_v5 = !*uses_v5;
                Ok((other, cpu))
            }
            Err(error) => Err(error),
        }
    }

    fn get<T: DeserializeOwned>(&self, plugin: &str) -> anyhow::Result<T> {
        let path = format!("/api/{}/{plugin}", self.version);
        let describe = |problem: &str| format!("Glances {problem}: {plugin}");
        self.server.get_json(&path, describe)
    }

    fn rows<T: DeserializeOwned>(&self, plugin: &str) -> anyhow::Result<Vec<T>> {
        Ok(match self.get(plugin)? {
            Rows::V5 { data } | Rows::V4(data) => data,
        })
    }
}

impl GlancesSource {
    /// Reads the host. When Glances does not answer and Tailscale knows the host,
    /// reads its presence instead: a laptop that sleeps is not a failed feed.
    pub fn read_host(
        &self,
        state: &mut GlancesState,
        detail: HostDetail,
    ) -> anyhow::Result<FeedData> {
        let error = match self.read_metrics(state, detail) {
            Ok(metrics) => return Ok(FeedData::Host(metrics)),
            Err(error) => error,
        };
        // The host can restart before it answers again.
        state.slow = None;
        // The age limit shares the runs of the tailnet feed.
        let fallback = self.fallback.as_ref();
        match fallback.map(|host| host.read_device_within(TAILNET_POLL_INTERVAL)) {
            Some(Ok(device)) => Ok(FeedData::HostPresence(HostPresence {
                device,
                metrics_error: Some(format!("{error:#}")),
            })),
            Some(Err(_)) | None => Err(error),
        }
    }

    fn read_metrics(
        &self,
        state: &mut GlancesState,
        detail: HostDetail,
    ) -> anyhow::Result<HostMetrics> {
        let (api, cpu) = Api::connect(&self.server, &mut state.uses_v5)?;
        let memory: Memory = api.get("mem")?;
        let load: Option<Load> = api.get("load").ok();
        let slow = read_slowly(&api, &mut state.slow);
        let mut cores: Vec<Core> = if detail >= HostDetail::Cores {
            api.rows("percpu").unwrap_or_default()
        } else {
            Vec::new()
        };
        cores.sort_by_key(|core| core.cpu_number);
        let processes: Vec<Process> = if detail == HostDetail::Processes {
            let plugin = format!("processlist/top/{HOST_PROCESS_LIMIT}");
            api.rows(&plugin).unwrap_or_default()
        } else {
            Vec::new()
        };
        let (network_receive_rate, network_send_rate) =
            main_network_rates(api.rows("network").unwrap_or_default());
        Ok(HostMetrics {
            cpu_percent: Some(cpu.total),
            core_percents: cores.into_iter().map(|core| core.total).collect(),
            memory_used_bytes: Some(memory.used),
            memory_total_bytes: Some(memory.total),
            disk_used_bytes: slow.main_disk.as_ref().map(|disk| disk.used),
            disk_total_bytes: slow.main_disk.as_ref().map(|disk| disk.size),
            temperature_celsius: cpu_temperature(&api.rows("sensors").unwrap_or_default()),
            load_1m: load.map(|load| load.min1),
            uptime_seconds: slow
                .uptime_seconds
                .map(|seconds| seconds.saturating_add(slow.read_at.elapsed().as_secs())),
            network_receive_rate,
            network_send_rate,
            processes: busiest_processes(processes.into_iter().map(|process| HostProcess {
                pid: process.pid,
                name: process.name,
                cpu_percent: process.cpu_percent.unwrap_or_default(),
                memory_bytes: process.memory_info.map_or(0, |memory| memory.rss),
            })),
        })
    }
}

/// Reads all file systems of a server.
pub fn read_filesystems(
    server: &MetricsServer,
    state: &mut GlancesState,
) -> anyhow::Result<Vec<Filesystem>> {
    let (api, _) = Api::connect(server, &mut state.uses_v5)?;
    Ok(api.rows("fs").unwrap_or_default())
}

/// Reads the main disk and the uptime, or uses recent answers again. After a
/// failed request, the next poll asks again.
fn read_slowly(api: &Api, held: &mut Option<SlowReadings>) -> SlowReadings {
    held.take_if(|slow| slow.read_at.elapsed() >= SLOW_READING_INTERVAL);
    if let Some(slow) = held {
        return slow.clone();
    }
    let filesystems = api.rows("fs");
    let uptime = api.get("uptime");
    let complete = filesystems.is_ok() && uptime.is_ok();
    let slow = SlowReadings {
        read_at: Instant::now(),
        main_disk: main_filesystem(filesystems.unwrap_or_default()),
        uptime_seconds: uptime.ok().and_then(|uptime| match uptime {
            Uptime::V5 { seconds } => Some(seconds),
            Uptime::V4(text) => parse_uptime(&text),
        }),
    };
    *held = complete.then(|| slow.clone());
    slow
}

/// Parses a v4 uptime, such as `2:35:25` or `3 days, 2:35:25`. SNMP uptimes can
/// end in a fraction of a second, which is dropped.
fn parse_uptime(text: &str) -> Option<u64> {
    let (days, clock) = text.split_once(", ").unwrap_or(("0", text));
    let days = days.split_whitespace().next()?;
    let clock = clock.split_once('.').map_or(clock, |(whole, _)| whole);
    let parts: Vec<_> = clock.split(':').map(str::trim).collect();
    let [hours, minutes, seconds] = parts[..] else {
        return None;
    };
    // A garbled reply can have numbers past the range.
    [(days, 86_400), (hours, 3_600), (minutes, 60), (seconds, 1)]
        .into_iter()
        .try_fold(0u64, |total, (number, unit)| {
            total.checked_add(number.parse::<u64>().ok()?.checked_mul(unit)?)
        })
}

/// Rates of the main interface: the physical one with the most traffic.
fn main_network_rates(interfaces: Vec<Interface>) -> (Option<f64>, Option<f64>) {
    interfaces
        .into_iter()
        .map(|interface| match interface {
            Interface::V5 {
                interface_name,
                bytes_recv_cumul,
                bytes_sent_cumul,
                bytes_recv,
                bytes_sent,
            } => {
                let total = bytes_recv_cumul.saturating_add(bytes_sent_cumul);
                (interface_name, total, (bytes_recv, bytes_sent))
            }
            Interface::V4 {
                interface_name,
                bytes_all_gauge,
                bytes_recv_rate_per_sec,
                bytes_sent_rate_per_sec,
            } => {
                let rates = (bytes_recv_rate_per_sec, bytes_sent_rate_per_sec);
                (interface_name, bytes_all_gauge, rates)
            }
        })
        .filter(|(name, ..)| !is_virtual_network_interface(name))
        .max_by_key(|&(_, total, _)| total)
        .map_or((None, None), |(_, _, rates)| rates)
}

/// Picks the largest file system. On macOS, the APFS volumes of one container all
/// report the container size, so the volume with the most used space wins:
/// `/System/Volumes/Data`, where user data lives.
fn main_filesystem(filesystems: Vec<Filesystem>) -> Option<Filesystem> {
    filesystems.into_iter().max_by_key(|fs| (fs.size, fs.used))
}

/// Picks the hottest sensor of the best kind that the host has.
fn cpu_temperature(sensors: &[Sensor]) -> Option<f32> {
    let rank = |sensor: &Sensor| {
        let label = &sensor.label;
        // Zone of an ARM board, such as `cpu_thermal 0`. `gpu_thermal` does not count.
        let zone = label.split(' ').next().unwrap_or_default();
        [
            label.starts_with("Package id"),
            label == "Tctl",
            label.starts_with("Core"),
            zone == "soc_thermal" || (zone.starts_with("cpu") && zone.ends_with("thermal")),
        ]
        .iter()
        .position(|&matches| matches)
    };
    sensors
        .iter()
        .filter(|sensor| sensor.kind == "temperature_core")
        .filter_map(|sensor| Some((rank(sensor)?, sensor.value)))
        .min_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uptime_formats() {
        for (text, seconds) in [
            ("2:35:25", Some(9_325)),
            ("3 days, 2:35:25", Some(268_525)),
            ("1 day, 0:00:01", Some(86_401)),
            ("3 days, 2:35:25.120000", Some(268_525)),
            ("0:00:18446744073709551615", Some(u64::MAX)),
            ("999999999999999 days, 0:00:00", None),
            ("0:01:18446744073709551615", None),
            ("2:35.5:25", None),
            ("2:35", None),
            ("", None),
        ] {
            assert_eq!(parse_uptime(text), seconds, "{text}");
        }
    }

    #[test]
    fn picks_the_busiest_physical_interface() {
        let v4 = r#"[
            {"interface_name":"tailscale0","bytes_all_gauge":800,"bytes_recv_rate_per_sec":1},
            {"interface_name":"eth0","bytes_all_gauge":500,"bytes_recv":9,"bytes_recv_rate_per_sec":2,"bytes_sent_rate_per_sec":3},
            {"interface_name":"wlan0","bytes_all_gauge":100,"bytes_recv_rate_per_sec":4}]"#;
        let v5 = r#"{"data":[
            {"interface_name":"utun4","bytes_recv_cumul":900,"bytes_sent_cumul":1},
            {"interface_name":"en1","bytes_recv_cumul":40,"bytes_sent_cumul":50,"bytes_recv":2,"bytes_sent":3},
            {"interface_name":"en0","bytes_recv_cumul":60,"bytes_sent_cumul":10}]}"#;
        for reply in [v4, v5] {
            let (Rows::V4(rows) | Rows::V5 { data: rows }) = serde_json::from_str(reply).unwrap();
            assert_eq!(main_network_rates(rows), (Some(2.), Some(3.)));
        }
    }

    #[test]
    fn picks_the_apfs_data_volume() {
        // `/`, `/System/Volumes/Data`, and `/System/Volumes/Update/mnt1`.
        let filesystems = [(460, 15), (460, 197), (460, 15), (4, 2)].map(|(size, used)| {
            let device_name = String::new();
            Filesystem {
                device_name,
                size,
                used,
            }
        });
        assert_eq!(main_filesystem(filesystems.into()).unwrap().used, 197);
    }

    #[test]
    fn picks_the_best_temperature_sensor() {
        for (sensors, expected) in [
            (&[("Core 0", 51.), ("Package id 0", 49.)][..], Some(49.)),
            (
                &[("Core 0", 41.), ("Core 1", 52.), ("acpitz 0", 60.)],
                Some(52.),
            ),
            (&[("cpu_thermal 0", 60.), ("Core 0", 41.)], Some(41.)),
            (&[("gpu_thermal 0", 70.), ("cpu_thermal 0", 48.)], Some(48.)),
            (
                &[("gpu_thermal 0", 70.), ("cpu0_thermal 0", 48.)],
                Some(48.),
            ),
            (&[("gpu_thermal 0", 70.), ("soc_thermal 0", 48.)], Some(48.)),
            (
                &[("gpu_thermal 0", 70.), ("Composite", 60.), ("edge", 55.)],
                None,
            ),
        ] {
            let sensor = |&(label, value): &(&str, f32)| Sensor {
                label: label.into(),
                kind: "temperature_core".into(),
                value,
            };
            let rows: Vec<_> = sensors.iter().map(sensor).collect();
            assert_eq!(cpu_temperature(&rows), expected, "{sensors:?}");
        }
    }
}
