//! Host metrics of the machine that runs the display.

use std::{path::Path, time::Instant};

use sysinfo::{
    Component, Components, Cpu, Disk, DiskRefreshKind, Disks, Networks, ProcessRefreshKind,
    ProcessesToUpdate, System,
};

use crate::metrics::{
    collector::HostDetail,
    model::{HostMetrics, HostProcess, busiest_processes},
};

use super::is_virtual_network_interface;

/// CPU usage and network rates need the previous reading for a time delta. The
/// disk and sensor lists stay loaded, which on Windows keeps one WMI connection
/// for the temperature sensors instead of one for each poll.
pub struct LocalSampler {
    system: System,
    networks: Networks,
    networks_read_at: Instant,
    disks: Disks,
    components: Option<Components>,
}

impl LocalSampler {
    fn new() -> anyhow::Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_all();
        let storage = DiskRefreshKind::nothing().with_storage();
        Ok(Self {
            system,
            networks: Networks::new_with_refreshed_list()?,
            networks_read_at: Instant::now(),
            disks: Disks::new_with_refreshed_list_specifics(storage)?,
            components: Components::new_with_refreshed_list().ok(),
        })
    }

    /// Reads the metrics, and starts the sampler for the first reading. Windows
    /// sensors initialize an MTA, so this must run on the polling worker: GPUI
    /// needs the main thread in an STA for OLE.
    pub fn read(sampler: &mut Option<Self>, detail: HostDetail) -> anyhow::Result<HostMetrics> {
        match sampler {
            Some(sampler) => Ok(sampler.host_metrics(detail)),
            None => Ok(sampler.insert(Self::new()?).host_metrics(detail)),
        }
    }

    fn host_metrics(&mut self, detail: HostDetail) -> HostMetrics {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.networks.refresh(true);
        let seconds = self.networks_read_at.elapsed().as_secs_f64().max(0.001);
        self.networks_read_at = Instant::now();
        let interface = self
            .networks
            .iter()
            .filter(|(name, _)| !is_virtual_network_interface(&name.to_string_lossy()))
            .map(|(_, data)| data)
            .max_by_key(|data| data.total_received() + data.total_transmitted());
        let network_receive_rate = interface.map(|data| data.received() as f64 / seconds);
        let network_send_rate = interface.map(|data| data.transmitted() as f64 / seconds);
        let disk = self.system_disk();
        let processes = if detail == HostDetail::Processes {
            self.processes()
        } else {
            Vec::new()
        };
        let system = &self.system;
        HostMetrics {
            cpu_percent: Some(system.global_cpu_usage()),
            core_percents: system.cpus().iter().map(Cpu::usage).collect(),
            memory_used_bytes: Some(system.used_memory()),
            memory_total_bytes: Some(system.total_memory()),
            disk_used_bytes: disk.map(|(total, available)| total - available),
            disk_total_bytes: disk.map(|(total, _)| total),
            temperature_celsius: self.components.as_mut().and_then(cpu_temperature),
            load_1m: System::load_average().ok().map(|load| load.one as f32),
            uptime_seconds: System::uptime().ok(),
            network_receive_rate,
            network_send_rate,
            processes,
        }
    }

    /// Total and available space. macOS keeps user data on the APFS Data volume.
    /// Its `/` volume is the sealed system volume with a small fixed size in use.
    fn system_disk(&mut self) -> Option<(u64, u64)> {
        const MOUNTS: [&str; 3] = ["/System/Volumes/Data", "/", "C:\\"];
        let rank = |disk: &Disk| {
            let mount = disk.mount_point();
            MOUNTS.iter().position(|known| mount == Path::new(known))
        };
        let (_, disk) = self
            .disks
            .iter_mut()
            .filter_map(|disk| Some((rank(disk)?, disk)))
            .min_by_key(|(rank, _)| *rank)?;
        disk.refresh_specifics(DiskRefreshKind::nothing().with_storage());
        Some((disk.total_space(), disk.available_space()))
    }

    fn processes(&mut self) -> Vec<HostProcess> {
        let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, kind.without_tasks());
        let processes = self.system.processes().values();
        let processes = processes.filter(|process| process.pid().as_u32() != 0);
        busiest_processes(processes.map(|process| HostProcess {
            pid: process.pid().as_u32(),
            name: process.name().to_string_lossy().into_owned(),
            cpu_percent: process.cpu_usage(),
            memory_bytes: process.memory(),
        }))
    }
}

fn cpu_temperature(components: &mut Components) -> Option<f32> {
    components.refresh(false);
    components
        .iter()
        .filter(|sensor| {
            let label = sensor.label().to_lowercase();
            ["package", "tctl", "cpu"]
                .iter()
                .any(|part| label.contains(part))
        })
        .filter_map(Component::temperature)
        .reduce(f32::max)
}

#[test]
fn reads_processes_only_for_the_btop_view() {
    let mut sampler = None;
    let mut processes = |detail| LocalSampler::read(&mut sampler, detail).unwrap().processes;
    assert!(processes(HostDetail::Summary).is_empty());
    assert!(!processes(HostDetail::Processes).is_empty());
    assert!(processes(HostDetail::Cores).is_empty());
}
