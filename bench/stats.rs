//! Process statistics for the runtime benchmark. Each platform reads the same
//! metrics from its own system interface. `tests/bench_stats.rs` also builds
//! this module, so that `cargo test` checks it on each platform.

#[cfg_attr(target_os = "linux", path = "procfs.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod native;

pub(crate) use native::ProcessStats;

pub(crate) struct Memory {
    /// Resident set on Linux and macOS, working set on Windows.
    pub(crate) rss_kib: u32,
    /// Memory charged to this process: proportional set size on Linux, private
    /// working set on Windows, physical footprint on macOS.
    pub(crate) footprint_kib: u32,
    pub(crate) threads: u32,
}
