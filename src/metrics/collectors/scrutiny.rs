//! Scrutiny collector: SMART disk health from the Scrutiny summary API.

use std::collections::{HashMap, HashSet};

use anyhow::Context as _;
use serde::Deserialize;

use crate::metrics::{
    config::Raid1Config,
    model::{DiskHealth, DiskState, DiskVolume},
};

use super::glances::{GlancesCollector, GlancesFilesystem};
use super::request_metrics;

#[derive(Clone, Debug)]
pub struct ScrutinyCollector {
    pub base_url: String,
    pub agent: ureq::Agent,
    /// Source of used space, which Scrutiny does not report.
    pub glances: Option<GlancesCollector>,
    pub raid1: Vec<Raid1Config>,
}

#[derive(Deserialize)]
pub(crate) struct ScrutinySummaryResponse {
    pub data: ScrutinySummaryData,
}

#[derive(Deserialize)]
pub(crate) struct ScrutinySummaryData {
    pub summary: HashMap<String, ScrutinyDeviceSummary>,
}

#[derive(Deserialize)]
pub(crate) struct ScrutinyDeviceSummary {
    pub device: ScrutinyDevice,
    pub smart: Option<ScrutinySmart>,
}

#[derive(Deserialize)]
pub(crate) struct ScrutinyDevice {
    pub device_name: String,
    pub capacity: Option<u64>,
    pub device_status: Option<u8>,
}

#[derive(Deserialize)]
pub(crate) struct ScrutinySmart {
    pub temp: Option<f32>,
}

impl ScrutinyCollector {
    /// Reads disk health. This call blocks; run it on a background thread.
    pub fn fetch_scrutiny_disks(&self) -> anyhow::Result<Vec<DiskVolume>> {
        let url = format!("{}/api/summary", self.base_url);
        let mut disks = request_metrics(&self.agent, &url)
            .context("Scrutiny request failed")?
            .body_mut()
            .read_json()
            .map(scrutiny_disks)
            .context("Scrutiny response is not valid")?;
        if let Some(glances) = &self.glances {
            match glances.fetch_glances_filesystems() {
                Ok(filesystems) => add_used_space(&mut disks, &filesystems),
                Err(error) => log::warn!("no used space for the disks: {error:#}"),
            }
        }
        Ok(combine_raid1_mirrors(disks, &self.raid1))
    }
}

/// Checks whether a file system device, such as `/dev/sda1`, is the disk or
/// one of its partitions.
fn is_on_disk(filesystem_device: &str, disk: &str) -> bool {
    let is_digit = |c: char| c.is_ascii_digit();
    let Some(rest) = filesystem_device
        .strip_prefix("/dev/")
        .and_then(|device| device.strip_prefix(disk))
    else {
        return false;
    };
    if !disk.ends_with(is_digit) {
        return rest.chars().all(is_digit);
    }
    // Scrutiny omits the NVMe namespace: `nvme0` holds `nvme0n1p2`.
    let rest = rest
        .strip_prefix('n')
        .map_or(rest, |namespace| namespace.trim_start_matches(is_digit));
    rest.is_empty()
        || rest
            .strip_prefix('p')
            .is_some_and(|partition| partition.chars().all(is_digit))
}

/// Replaces the drive capacity with the used space and size of its file systems.
fn add_used_space(disks: &mut [DiskHealth], filesystems: &[GlancesFilesystem]) {
    let mut names = HashMap::<String, usize>::new();
    for disk in disks.iter() {
        *names.entry(disk.device.clone()).or_default() += 1;
    }
    // With several hosts in Scrutiny, a repeated name does not identify one disk.
    for disk in disks.iter_mut().filter(|disk| names[&disk.device] == 1) {
        let mut counted = HashSet::new();
        let (used, size) = filesystems
            .iter()
            .filter(|fs| is_on_disk(&fs.device_name, &disk.device))
            .filter(|fs| counted.insert(&fs.device_name))
            .fold((0u64, 0u64), |(used, size), fs| {
                (used.saturating_add(fs.used), size.saturating_add(fs.size))
            });
        if size > 0 {
            disk.used_bytes = Some(used);
            disk.capacity_bytes = Some(size);
        }
    }
}

/// Groups the drives of each mirror, and sorts the volumes by their first drive.
fn combine_raid1_mirrors(mut disks: Vec<DiskHealth>, mirrors: &[Raid1Config]) -> Vec<DiskVolume> {
    let mut volumes = Vec::new();
    for mirror in mirrors {
        let (mut drives, others): (Vec<_>, Vec<_>) = disks
            .into_iter()
            .partition(|disk| mirror.devices.contains(&disk.device));
        disks = others;
        // The same name on several hosts: keep the drives apart instead of guessing.
        let mut names = HashSet::new();
        if !drives.iter().all(|drive| names.insert(&drive.device)) {
            volumes.extend(drives.into_iter().map(DiskVolume::from));
            continue;
        }
        // A btrfs mirror is listed under one drive. Another drive can still
        // hold a small boot partition, so use the largest.
        let filesystem = drives
            .iter()
            .filter(|drive| drive.used_bytes.is_some())
            .max_by_key(|drive| drive.capacity_bytes);
        let used_bytes = filesystem.and_then(|drive| drive.used_bytes);
        let capacity_bytes = match filesystem {
            Some(drive) => drive.capacity_bytes,
            None => drives.iter().filter_map(|drive| drive.capacity_bytes).min(),
        };
        // A drive that Scrutiny does not report stays visible as unknown.
        for device in &mirror.devices {
            if !drives.iter().any(|drive| drive.device == *device) {
                drives.push(DiskHealth {
                    device: device.clone(),
                    used_bytes: None,
                    capacity_bytes: None,
                    state: DiskState::Unknown,
                    temperature_celsius: None,
                });
            }
        }
        drives.sort_by(|a, b| a.device.cmp(&b.device));
        volumes.push(DiskVolume {
            mirror_name: Some(mirror.name.trim().into()),
            drives,
            used_bytes,
            capacity_bytes,
        });
    }
    volumes.extend(disks.into_iter().map(DiskVolume::from));
    volumes.sort_by(|a, b| a.drives[0].device.cmp(&b.drives[0].device));
    volumes
}

/// Converts a Scrutiny summary to disks, sorted by device name.
pub(crate) fn scrutiny_disks(response: ScrutinySummaryResponse) -> Vec<DiskHealth> {
    let mut disks: Vec<DiskHealth> = response
        .data
        .summary
        .into_values()
        .map(|summary| DiskHealth {
            device: summary.device.device_name,
            used_bytes: None,
            capacity_bytes: summary.device.capacity,
            state: match summary.device.device_status {
                Some(0) => DiskState::Passed,
                Some(1) => DiskState::FailedSmart,
                Some(2) => DiskState::FailedScrutiny,
                Some(3) => DiskState::FailedBoth,
                _ => DiskState::Unknown,
            },
            temperature_celsius: summary.smart.and_then(|s| s.temp),
        })
        .collect();
    disks.sort_by(|a, b| a.device.cmp(&b.device));
    disks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_summary_and_status_codes() {
        let response: ScrutinySummaryResponse = serde_json::from_str(
            r#"{"success": true, "data": {"summary": {
                "wwn-c": {"device": {"device_name": "sdc"}},
                "wwn-b": {"device": {"device_name": "sdb", "model_name": "HDD B", "capacity": 1000, "device_status": 2},
                          "smart": {"temp": 38, "power_on_hours": 25407, "collector_date": "invalid"}},
                "wwn-a": {"device": {"device_name": "sda", "model_name": "HDD A", "capacity": 2000, "device_status": 0}}
            }}}"#,
        )
        .unwrap();
        let disks = scrutiny_disks(response);
        assert_eq!(disks[2].state, DiskState::Unknown);
        assert_eq!(disks[0].device, "sda");
        assert_eq!(disks[0].state, DiskState::Passed);
        assert_eq!(disks[0].capacity_bytes, Some(2000));
        assert_eq!(disks[0].temperature_celsius, None);
        assert_eq!(disks[1].state, DiskState::FailedScrutiny);
        assert_eq!(disks[1].temperature_celsius, Some(38.0));
    }

    fn disk(device: &str, capacity: u64, state: DiskState, temperature: f32) -> DiskHealth {
        DiskHealth {
            device: device.into(),
            used_bytes: None,
            capacity_bytes: Some(capacity),
            state,
            temperature_celsius: Some(temperature),
        }
    }

    fn filesystem(device_name: &str, used: u64, size: u64) -> GlancesFilesystem {
        GlancesFilesystem {
            device_name: device_name.into(),
            used,
            size,
        }
    }

    fn mirror() -> [Raid1Config; 1] {
        [Raid1Config {
            name: "RAID 1".into(),
            devices: vec!["sda".into(), "sdb".into()],
        }]
    }

    #[test]
    fn matches_file_systems_to_disks_by_device_name() {
        for (device, disk) in [
            ("/dev/sda", "sda"),
            ("/dev/sda12", "sda"),
            ("/dev/nvme0n1", "nvme0"),
            ("/dev/nvme0n1p2", "nvme0"),
            ("/dev/nvme0n1p2", "nvme0n1"),
            ("/dev/mmcblk0p1", "mmcblk0"),
        ] {
            assert!(is_on_disk(device, disk), "{device} is on {disk}");
        }
        for (device, disk) in [
            ("/dev/sdaa1", "sda"),
            ("/dev/sdan1", "sda"),
            ("/dev/nvme10n1", "nvme1"),
            ("/dev/nvme0n10", "nvme0n1"),
            ("/dev/mapper/sda1", "sda"),
            ("sda1", "sda"),
            ("", "sda"),
        ] {
            assert!(!is_on_disk(device, disk), "{device} is not on {disk}");
        }
    }

    #[test]
    fn sums_partitions_once_and_skips_repeated_disk_names() {
        let passed = DiskState::Passed;
        let mut disks = [
            disk("nvme0", 1000, passed, 40.),
            disk("sda", 1000, passed, 30.),
            disk("sda", 2000, passed, 30.),
            disk("sdb", 3000, passed, 30.),
        ];
        let filesystems = [
            filesystem("/dev/nvme0n1p1", 10, 100),
            filesystem("/dev/nvme0n1p2", 200, 800),
            filesystem("/dev/nvme0n1p2", 200, 800),
            filesystem("/dev/sda1", 5, 50),
        ];
        add_used_space(&mut disks, &filesystems);
        let sizes = disks.map(|disk| (disk.used_bytes, disk.capacity_bytes));
        assert_eq!(
            sizes,
            [
                (Some(210), Some(900)),
                (None, Some(1000)),
                (None, Some(2000)),
                (None, Some(3000)),
            ]
        );
    }

    #[test]
    fn mirror_keeps_its_drives_and_shares_one_file_system() {
        let mut disks = vec![
            disk("sda", 1000, DiskState::Passed, 31.),
            disk("sdb", 900, DiskState::FailedScrutiny, 36.),
            disk("sdc", 500, DiskState::Passed, 30.),
        ];
        let volumes = combine_raid1_mirrors(disks.clone(), &mirror());
        assert_eq!(volumes.len(), 2);
        assert_eq!(volumes[0].mirror_name.as_deref(), Some("RAID 1"));
        assert_eq!(volumes[0].drives, disks[..2]);
        assert_eq!(volumes[0].used_bytes, None);
        assert_eq!(volumes[0].capacity_bytes, Some(900));
        assert_eq!(volumes[1], disks[2].clone().into());

        let filesystems = [
            filesystem("/dev/sda1", 1, 10),
            filesystem("/dev/sdb1", 300, 850),
        ];
        add_used_space(&mut disks, &filesystems);
        let volumes = combine_raid1_mirrors(disks, &mirror());
        assert_eq!(volumes[0].used_bytes, Some(300));
        assert_eq!(volumes[0].capacity_bytes, Some(850));
    }

    #[test]
    fn mirror_shows_a_missing_drive_as_unknown() {
        let states = |disks| {
            combine_raid1_mirrors(disks, &mirror())[0]
                .drives
                .iter()
                .map(|drive| (drive.device.clone(), drive.state))
                .collect::<Vec<_>>()
        };
        let unknown = |device: &str| (device.to_string(), DiskState::Unknown);
        let passed = disk("sdb", 1000, DiskState::Passed, 31.);
        assert_eq!(
            states(vec![passed]),
            [unknown("sda"), ("sdb".into(), DiskState::Passed)]
        );
        assert_eq!(states(vec![]), [unknown("sda"), unknown("sdb")]);
    }

    #[test]
    fn mirror_with_repeated_drive_names_keeps_all_disks() {
        let disks = vec![
            disk("sda", 1000, DiskState::Passed, 31.),
            disk("sda", 2000, DiskState::Passed, 32.),
            disk("sdb", 1000, DiskState::Passed, 33.),
        ];
        let separate: Vec<DiskVolume> = disks.iter().cloned().map(DiskVolume::from).collect();
        assert_eq!(combine_raid1_mirrors(disks, &mirror()), separate);
    }
}
