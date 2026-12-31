//! Checks the native process statistics of the runtime benchmark against a
//! child process with a known load.

#[path = "../bench/stats.rs"]
mod stats;

use std::{
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};

const BUSY_CHILD: &str = "STATUS_BENCH_BUSY_CHILD";

#[test]
fn reports_a_busy_child() -> Result<()> {
    if std::env::var_os(BUSY_CHILD).is_some() {
        // The parent stops this process. The limit covers a parent that dies.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            std::hint::spin_loop();
        }
        return Ok(());
    }
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "reports_a_busy_child"])
        .env(BUSY_CHILD, "1")
        .stdout(Stdio::null())
        .spawn()?;
    let checked = check_statistics(&child);
    child.kill()?;
    child.wait()?;
    checked
}

fn check_statistics(child: &Child) -> Result<()> {
    let stats = stats::ProcessStats::new(child)?;
    thread::sleep(Duration::from_millis(200));
    let [start, _] = stats.cpu_seconds()?;
    thread::sleep(Duration::from_secs(1));
    let [end, _] = stats.cpu_seconds()?;
    // One thread spins. A wrong time unit is off by far more than these limits.
    ensure!(
        (0.2..2.0).contains(&(end - start)),
        "a spinning thread used {} CPU seconds in one second",
        end - start
    );
    let memory = stats.memory()?;
    ensure!(memory.rss_kib > 512, "RSS is {} KiB", memory.rss_kib);
    ensure!(memory.footprint_kib > 0, "the footprint is zero");
    ensure!(memory.threads >= 1, "the process has no thread");
    let gpu = stats.gpu_busy_ns()?;
    ensure!(gpu == 0.0, "a process without graphics used {gpu} GPU ns");
    Ok(())
}
