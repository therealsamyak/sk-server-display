use std::{collections::HashMap, fs};

use anyhow::Result;

/// Busy time of all DRM engines. Descriptors can share one DRM client.
pub(super) fn busy_ns(pid: u32) -> Result<u64> {
    let mut clients = HashMap::new();
    for entry in fs::read_dir(format!("/proc/{pid}/fdinfo"))? {
        // The process can close a descriptor during the scan.
        let Ok(info) = fs::read_to_string(entry?.path()) else {
            continue;
        };
        let fields = || info.lines().filter_map(|line| line.split_once(':'));
        if let Some((_, client)) = fields().find(|(name, _)| *name == "drm-client-id") {
            let busy: u64 = fields()
                .filter(|(name, _)| name.starts_with("drm-engine-"))
                .filter_map(|(_, time)| time.trim().strip_suffix(" ns")?.parse::<u64>().ok())
                .sum();
            clients.insert(client.trim().to_owned(), busy);
        }
    }
    Ok(clients.values().sum())
}
