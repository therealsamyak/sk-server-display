use std::process::{Child, Command};

use anyhow::{Context as _, Result, ensure};

use super::Memory;

pub(crate) struct ProcessStats {
    pid: i32,
    /// Length of one Mach time unit, the unit of the CPU times.
    ns_per_tick: f64,
}

impl ProcessStats {
    pub(crate) fn new(child: &Child) -> Result<Self> {
        Ok(Self {
            pid: i32::try_from(child.id())?,
            ns_per_tick: mach_tick_ns()?,
        })
    }

    /// Returns CPU seconds of the process, then of its reaped child processes.
    pub(crate) fn cpu_seconds(&self) -> Result<[f64; 2]> {
        let usage = self.rusage()?;
        let seconds = |ticks: u64| ticks as f64 * self.ns_per_tick / 1e9;
        Ok([
            seconds(usage.ri_user_time + usage.ri_system_time),
            seconds(usage.ri_child_user_time + usage.ri_child_system_time),
        ])
    }

    /// Returns the GPU time that the I/O Registry charges to this process.
    pub(crate) fn gpu_busy_ns(&self) -> Result<f64> {
        let output = Command::new("ioreg")
            .args(["-r", "-d", "1", "-w", "0", "-c", "IOGPUDeviceUserClient"])
            .output()
            .context("could not run ioreg")?;
        ensure!(
            output.status.success(),
            "ioreg failed with {}",
            output.status
        );
        let registry = String::from_utf8_lossy(&output.stdout);
        Ok(accumulated_gpu_ns(&registry, self.pid) as f64)
    }

    pub(crate) fn memory(&self) -> Result<Memory> {
        let usage = self.rusage()?;
        Ok(Memory {
            rss_kib: u32::try_from(usage.ri_resident_size / 1024)?,
            footprint_kib: u32::try_from(usage.ri_phys_footprint / 1024)?,
            threads: u32::try_from(self.task_info()?.pti_threadnum)?,
        })
    }

    #[expect(unsafe_code, reason = "std does not report process usage")]
    fn rusage(&self) -> Result<libc::rusage_info_v4> {
        // SAFETY: the structure holds only integers, so zero is a valid value.
        let mut usage: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        // SAFETY: the flavor matches the structure that the pointer is for.
        let status = unsafe {
            libc::proc_pid_rusage(
                self.pid,
                libc::RUSAGE_INFO_V4,
                std::ptr::from_mut(&mut usage).cast(),
            )
        };
        ensure!(
            status == 0,
            "proc_pid_rusage failed: {}",
            std::io::Error::last_os_error()
        );
        Ok(usage)
    }

    #[expect(unsafe_code, reason = "std does not report thread counts")]
    fn task_info(&self) -> Result<libc::proc_taskinfo> {
        // SAFETY: the structure holds only integers, so zero is a valid value.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = i32::try_from(size_of_val(&info))?;
        // SAFETY: the pointer and the size describe `info`.
        let written = unsafe {
            libc::proc_pidinfo(
                self.pid,
                libc::PROC_PIDTASKINFO,
                0,
                std::ptr::from_mut(&mut info).cast(),
                size,
            )
        };
        ensure!(
            written == size,
            "proc_pidinfo failed: {}",
            std::io::Error::last_os_error()
        );
        Ok(info)
    }
}

#[expect(unsafe_code, reason = "Mach has the only timebase API")]
#[expect(deprecated, reason = "libc has these, so mach2 is not necessary")]
fn mach_tick_ns() -> Result<f64> {
    let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: the pointer is to a local value.
    let status = unsafe { libc::mach_timebase_info(&mut timebase) };
    ensure!(status == 0 && timebase.denom != 0, "no Mach timebase");
    Ok(f64::from(timebase.numer) / f64::from(timebase.denom))
}

/// Sums `accumulatedGPUTime` of the GPU clients that the process created. A
/// process that does not use the GPU has no client, so its sum is zero.
fn accumulated_gpu_ns(registry: &str, pid: i32) -> u64 {
    let creator = format!("\"pid {pid}, ");
    registry
        .split("+-o ")
        .filter(|client| client.contains(&creator))
        .flat_map(|client| client.split("\"accumulatedGPUTime\"=").skip(1))
        .filter_map(|value| {
            value
                .split(|character: char| !character.is_ascii_digit())
                .next()?
                .parse::<u64>()
                .ok()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::accumulated_gpu_ns;

    #[test]
    fn sums_only_the_gpu_clients_of_the_process() {
        let registry = r#"
+-o AGXDeviceUserClient  <class AGXDeviceUserClient>
    {
      "AppUsage" = ({"API"="Metal","accumulatedGPUTime"=40},{"accumulatedGPUTime"=2})
      "IOUserClientCreator" = "pid 12, status"
    }
+-o AGXDeviceUserClient  <class AGXDeviceUserClient>
    {
      "IOUserClientCreator" = "pid 123, other"
      "AppUsage" = ({"accumulatedGPUTime"=900})
    }
"#;
        assert_eq!(accumulated_gpu_ns(registry, 12), 42);
        assert_eq!(accumulated_gpu_ns(registry, 1), 0);
    }
}
