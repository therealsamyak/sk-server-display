//! Local collector: host metrics of the machine that runs the display.

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};

use sysinfo::{
    Components, DiskRefreshKind, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System,
};

use crate::metrics::{
    collector::is_virtual_network_interface,
    model::{HOST_PROCESS_LIMIT, HostMetrics, HostProcess},
};

/// Local collector state. CPU usage and network rates need the previous
/// reading for a time delta. The disk and sensor lists stay loaded, so each
/// poll refreshes values only. On Windows this keeps one WMI connection for
/// the temperature sensors instead of one connection for each poll.
struct LocalSampler {
    system: System,
    networks: Networks,
    networks_read_at: Instant,
    disks: Disks,
    components: Option<Components>,
}

#[derive(Clone)]
pub struct LocalCollector {
    /// Show the in-app btop window for this host.
    pub show_btop: bool,
    sampler: Arc<Mutex<Option<LocalSampler>>>,
    process_watch: Arc<()>,
}

impl std::fmt::Debug for LocalCollector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalCollector")
    }
}

impl LocalSampler {
    fn new() -> anyhow::Result<Self> {
        let mut system = System::new()?;
        system.refresh_cpu_all();
        Ok(Self {
            system,
            networks: Networks::new_with_refreshed_list()?,
            networks_read_at: Instant::now(),
            disks: Disks::new_with_refreshed_list_specifics(
                DiskRefreshKind::nothing().with_storage(),
            )?,
            components: Components::new_with_refreshed_list().ok(),
        })
    }
}

impl LocalCollector {
    pub fn new(show_btop: bool) -> Self {
        Self {
            show_btop,
            sampler: Arc::default(),
            process_watch: Arc::default(),
        }
    }

    /// The btop view holds a weak reference while it needs process samples.
    pub(crate) fn watch_processes(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.process_watch)
    }

    /// Reads local host metrics. This call blocks; run it on a background thread.
    pub fn fetch_local_metrics(&self) -> anyhow::Result<HostMetrics> {
        let mut sampler = self
            .sampler
            .lock()
            .map_err(|_| anyhow::anyhow!("local metrics lock is poisoned"))?;
        // Windows sensors initialize an MTA, so construct the sampler on the
        // polling worker. GPUI needs the main thread in an STA for OLE.
        let sampler = match &mut *sampler {
            Some(sampler) => sampler,
            slot => slot.insert(LocalSampler::new()?),
        };
        sampler.system.refresh_cpu_usage();
        sampler.system.refresh_memory();
        sampler.networks.refresh(true);
        let seconds = sampler.networks_read_at.elapsed().as_secs_f64().max(0.001);
        sampler.networks_read_at = Instant::now();
        let interface = sampler
            .networks
            .iter()
            .filter(|(name, _)| !is_virtual_network_interface(&name.to_string_lossy()))
            .max_by_key(|(_, data)| data.total_received() + data.total_transmitted())
            .map(|(_, data)| data);

        // macOS keeps user data on the APFS Data volume. Its `/` volume is the
        // sealed system volume with a small fixed size in use.
        let system_disk = ["/System/Volumes/Data", "/", "C:\\"]
            .into_iter()
            .find_map(|mount| {
                let disk = sampler
                    .disks
                    .iter_mut()
                    .find(|disk| disk.mount_point() == Path::new(mount))?;
                disk.refresh_specifics(DiskRefreshKind::nothing().with_storage());
                Some((disk.total_space(), disk.available_space()))
            });
        let temperature = sampler.components.as_mut().and_then(|components| {
            components.refresh(false);
            components
                .iter()
                .filter(|c| {
                    let label = c.label().to_lowercase();
                    label.contains("package") || label.contains("tctl") || label.contains("cpu")
                })
                .filter_map(|c| c.temperature())
                .reduce(f32::max)
        });
        let processes = if Arc::weak_count(&self.process_watch) > 0 {
            top_processes(&mut sampler.system)
        } else {
            Vec::new()
        };
        let system = &sampler.system;

        Ok(HostMetrics {
            cpu_percent: Some(system.global_cpu_usage()),
            core_percents: system.cpus().iter().map(|cpu| cpu.usage()).collect(),
            memory_used_bytes: Some(system.used_memory()),
            memory_total_bytes: Some(system.total_memory()),
            disk_used_bytes: system_disk.map(|(total, available)| total - available),
            disk_total_bytes: system_disk.map(|(total, _)| total),
            temperature_celsius: temperature,
            load_1m: System::load_average().ok().map(|load| load.one as f32),
            uptime_seconds: System::uptime().ok(),
            network_receive_rate: interface.map(|data| data.received() as f64 / seconds),
            network_send_rate: interface.map(|data| data.transmitted() as f64 / seconds),
            processes,
        })
    }
}

fn top_processes(system: &mut System) -> Vec<HostProcess> {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .without_tasks(),
    );
    let mut processes: Vec<_> = system
        .processes()
        .values()
        .filter(|p| p.pid().as_u32() != 0)
        .collect();
    let rank = |a: &&sysinfo::Process, b: &&sysinfo::Process| {
        b.cpu_usage()
            .total_cmp(&a.cpu_usage())
            .then(b.memory().cmp(&a.memory()))
            .then(a.pid().cmp(&b.pid()))
    };
    if processes.len() > HOST_PROCESS_LIMIT {
        processes.select_nth_unstable_by(HOST_PROCESS_LIMIT, rank);
        processes.truncate(HOST_PROCESS_LIMIT);
    }
    processes.sort_unstable_by(rank);
    processes
        .into_iter()
        .map(|p| HostProcess {
            pid: p.pid().as_u32(),
            name: p.name().to_string_lossy().into_owned(),
            cpu_percent: p.cpu_usage(),
            memory_bytes: p.memory(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_sampling_follows_the_btop_view_across_poll_clones() {
        let local = LocalCollector::new(true);
        let worker = local.clone();
        assert!(worker.fetch_local_metrics().unwrap().processes.is_empty());
        let watch = local.watch_processes();
        let rows = worker.fetch_local_metrics().unwrap().processes;
        assert!(!rows.is_empty() && rows.len() <= HOST_PROCESS_LIMIT);
        assert!(
            rows.windows(2)
                .all(|p| p[0].cpu_percent >= p[1].cpu_percent)
        );
        drop(watch);
        assert!(worker.fetch_local_metrics().unwrap().processes.is_empty());
    }
}
