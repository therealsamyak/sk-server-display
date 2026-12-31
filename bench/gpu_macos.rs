use std::process::Command;

use anyhow::{Context as _, Result};

/// GPU time that the I/O Registry charges to the clients of the process.
pub(super) fn busy_ns(pid: u32) -> Result<u64> {
    let output = Command::new("ioreg")
        .args(["-r", "-d", "1", "-w", "0", "-c", "IOGPUDeviceUserClient"])
        .output()
        .context("could not run ioreg")?;
    let creator = format!("\"pid {pid}, ");
    Ok(String::from_utf8_lossy(&output.stdout)
        .split("+-o ")
        .filter(|client| client.contains(&creator))
        .flat_map(|client| client.split("\"accumulatedGPUTime\"=").skip(1))
        .filter_map(|value| value.split(|c: char| !c.is_ascii_digit()).next())
        .filter_map(|digits| digits.parse::<u64>().ok())
        .sum())
}
