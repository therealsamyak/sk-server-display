use std::{
    collections::HashSet,
    env, fs,
    path::Path,
    process::{Command, Stdio},
    time::{Instant, SystemTime},
};

use anyhow::{Context as _, Result, ensure};
use serde::Serialize;

const PACKAGE: &str = "server-status-display";
const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const VIEW_FILE: &str = "src/dashboard/view.rs";

#[derive(Serialize)]
struct Results {
    clean_build_seconds: f64,
    incremental_build_seconds: f64,
    binary_bytes: u64,
    stripped_binary_bytes: u64,
    dependency_crates: usize,
}

pub(super) fn run(out: &Path) -> Result<()> {
    let target = tempfile::Builder::new()
        .prefix("display-build-")
        .tempdir_in(out)?;

    println!("clean release build");
    let clean_build_seconds = timed_build(target.path())?;
    fs::File::open(Path::new(ROOT).join(VIEW_FILE))
        .with_context(|| format!("could not open {VIEW_FILE}"))?
        .set_modified(SystemTime::now())
        .with_context(|| format!("could not touch {VIEW_FILE}"))?;
    println!("incremental release build");
    let incremental_build_seconds = timed_build(target.path())?;

    let name = format!("{PACKAGE}{}", env::consts::EXE_SUFFIX);
    let binary = target.path().join("release").join(&name);
    let release = out.join("target/release");
    fs::create_dir_all(&release)?;
    let stripped = target.path().join(format!("{PACKAGE}.stripped"));
    fs::copy(&binary, &stripped)?;
    let status = Command::new("strip")
        .arg(&stripped)
        .status()
        .context("could not run strip")?;
    ensure!(status.success(), "strip failed with {status}");

    let results = Results {
        clean_build_seconds,
        incremental_build_seconds,
        binary_bytes: binary.metadata()?.len(),
        stripped_binary_bytes: stripped.metadata()?.len(),
        dependency_crates: dependency_count()?,
    };
    fs::rename(binary, release.join(name))?;
    fs::rename(stripped, out.join(format!("{PACKAGE}.stripped")))?;
    super::write_json(&out.join("build-results.json"), &results)?;
    println!("{}", serde_json::to_string(&results)?);
    Ok(())
}

fn cargo() -> Command {
    let mut command = Command::new(env!("CARGO"));
    command.current_dir(ROOT);
    command
}

fn timed_build(target: &Path) -> Result<f64> {
    let start = Instant::now();
    let output = cargo()
        .args(["build", "--release", "--offline"])
        .env("CARGO_TARGET_DIR", target)
        .stdout(Stdio::null())
        .output()
        .context("could not run cargo build")?;
    ensure!(
        output.status.success(),
        "cargo build failed with {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(super::rounded(start.elapsed().as_secs_f64(), 10.0))
}

fn dependency_count() -> Result<usize> {
    let output = cargo()
        .args(["tree", "--offline", "-e", "normal", "--prefix", "none"])
        .output()
        .context("could not run cargo tree")?;
    ensure!(
        output.status.success(),
        "cargo tree failed with {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let deps: HashSet<_> = std::str::from_utf8(&output.stdout)?
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| line.split_once(" (").map_or(line, |(name, _)| name))
        .collect();
    deps.len().checked_sub(1).context("empty cargo tree")
}
