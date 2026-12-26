use std::{collections::HashMap, fs, path::PathBuf, process::Command};

use anyhow::{Context as _, Result, ensure};

pub(super) fn clock_ticks() -> Result<f64> {
    let output = Command::new("getconf")
        .arg("CLK_TCK")
        .output()
        .context("could not run getconf CLK_TCK")?;
    ensure!(output.status.success(), "getconf CLK_TCK failed");
    let ticks = std::str::from_utf8(&output.stdout)?.trim().parse::<u32>()?;
    ensure!(ticks != 0, "getconf returned zero clock ticks");
    Ok(f64::from(ticks))
}

pub(super) struct ProcessStats {
    path: PathBuf,
}

impl ProcessStats {
    pub(super) fn new(pid: u32) -> Self {
        Self {
            path: PathBuf::from("/proc").join(pid.to_string()),
        }
    }

    /// Returns CPU clock ticks of the process and its reaped children.
    pub(super) fn cpu_ticks(&self) -> Result<[f64; 2]> {
        let contents = self.read("stat")?;
        let (_, fields) = contents.rsplit_once(')').context("invalid /proc stat")?;
        let mut fields = fields.split_ascii_whitespace().skip(11);
        let mut next =
            || -> Result<f64> { Ok(fields.next().context("missing CPU ticks")?.parse::<f64>()?) };
        Ok([next()? + next()?, next()? + next()?])
    }

    /// Returns DRM engine busy time, counting each DRM client only once.
    pub(super) fn gpu_busy_ns(&self) -> Result<f64> {
        let mut clients = HashMap::new();
        for entry in fs::read_dir(self.path.join("fdinfo"))? {
            let Ok(contents) = fs::read_to_string(entry?.path()) else {
                // The process may close a descriptor during the scan.
                continue;
            };
            let Some(client) = field(&contents, "drm-client-id") else {
                continue;
            };
            let busy: f64 = contents
                .lines()
                .filter_map(|line| line.strip_prefix("drm-engine-"))
                .filter_map(|line| line.split_once(':'))
                .filter_map(|(_, value)| value.trim().strip_suffix(" ns"))
                .map(str::trim)
                .map(str::parse::<f64>)
                .sum::<std::result::Result<_, _>>()?;
            clients.insert(client.to_owned(), busy);
        }
        Ok(clients.values().sum())
    }

    pub(super) fn memory(&self) -> Result<Memory> {
        let status = self.read("status")?;
        let rollup = self.read("smaps_rollup")?;
        Ok(Memory {
            rss_kib: number(&status, "VmRSS")?,
            pss_kib: number(&rollup, "Pss")?,
            threads: number(&status, "Threads")?,
        })
    }

    fn read(&self, filename: &str) -> Result<String> {
        let path = self.path.join(filename);
        fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))
    }
}

pub(super) struct Memory {
    pub(super) rss_kib: u32,
    pub(super) pss_kib: u32,
    pub(super) threads: u32,
}

fn field<'a>(contents: &'a str, key: &str) -> Option<&'a str> {
    contents.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name == key {
            value.split_ascii_whitespace().next()
        } else {
            None
        }
    })
}

fn number(contents: &str, key: &str) -> Result<u32> {
    field(contents, key)
        .with_context(|| format!("missing {key} in /proc"))?
        .parse()
        .with_context(|| format!("invalid {key} in /proc"))
}
