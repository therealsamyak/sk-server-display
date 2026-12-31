//! Compares app builds: startup time, then CPU, GPU and memory at rest.
//! Linux shows the app in a nested KWin session. Windows and macOS use the desktop.

use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead as _, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use clap::Parser;
use sysinfo::{Pid, ProcessesToUpdate, System};

#[cfg_attr(target_os = "linux", path = "gpu_linux.rs")]
#[cfg_attr(target_os = "windows", path = "gpu_windows.rs")]
#[cfg_attr(target_os = "macos", path = "gpu_macos.rs")]
mod gpu;

const STARTUP_LIMIT: Duration = Duration::from_secs(30);
const LAST_MILESTONE: &str = "all feeds polled";

#[derive(Parser)]
#[command(bin_name = "cargo bench --bench display --")]
struct Options {
    /// LABEL=BINARY. Repeat to compare builds.
    #[arg(long = "app", required = true, value_parser = parse_app)]
    apps: Vec<(String, PathBuf)>,
    #[arg(long)]
    config: PathBuf,
    /// JSON file for the results.
    #[arg(long)]
    out: PathBuf,
    /// Startups and rest periods for each app.
    #[arg(long, default_value_t = 3)]
    runs: u32,
    /// Seconds to wait before each rest period.
    #[arg(long, default_value_t = 20)]
    warmup: u64,
    /// Seconds to measure at rest.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    window: u64,
    /// Size of the nested Linux display.
    #[arg(long, default_value_t = 1920)]
    width: u32,
    #[arg(long, default_value_t = 1080)]
    height: u32,
}

/// All samples of one app, by metric name.
type Samples = BTreeMap<String, Vec<f64>>;

fn parse_app(value: &str) -> Result<(String, PathBuf)> {
    let (label, binary) = value.split_once('=').context("use LABEL=BINARY")?;
    Ok((label.into(), binary.into()))
}

fn main() -> Result<()> {
    // Cargo appends `--bench`, and `cargo test --all-targets` passes nothing.
    let args: Vec<_> = env::args_os().filter(|arg| arg != "--bench").collect();
    if args.len() == 1 {
        return Ok(());
    }
    let options = Options::parse_from(&args);
    #[cfg(target_os = "linux")]
    if env::var_os(NESTED).is_none() {
        return run_in_nested_session(&options, &args);
    }
    let mut results: BTreeMap<&str, Samples> = BTreeMap::new();
    for run in 1..=options.runs {
        for (label, binary) in &options.apps {
            let samples = results.entry(label).or_default();
            let mut command = Command::new(binary);
            command.arg("--config").arg(&options.config);
            measure_startup(&mut command, samples)?;
            measure_rest(&mut command, &options, samples)?;
            println!("{label}: run {run} of {} done", options.runs);
        }
    }
    for (label, samples) in &results {
        for (name, values) in samples {
            let mean = values.iter().sum::<f64>() / f64::from(options.runs);
            println!("{label} {name}: mean {mean:.2} of {values:.2?}");
        }
    }
    fs::write(&options.out, serde_json::to_vec_pretty(&results)?)?;
    Ok(())
}

#[cfg(target_os = "linux")]
const NESTED: &str = "STATUS_BENCH_NESTED";

/// Runs this benchmark again as the session of a virtual KWin with its own D-Bus.
#[cfg(target_os = "linux")]
fn run_in_nested_session(options: &Options, args: &[std::ffi::OsString]) -> Result<()> {
    let runtime = tempfile::tempdir()?;
    let script = runtime.path().join("session.sh");
    let mut lines = String::from("exec");
    for arg in args {
        let arg = arg.to_str().context("the arguments must be UTF-8")?;
        lines += &format!(" '{}'", arg.replace('\'', r"'\''"));
    }
    fs::write(&script, lines)?;
    match fs::remove_file(&options.out) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        Ok(()) | Err(_) => {}
    }
    Command::new("dbus-run-session")
        .args(["kwin_wayland", "--virtual", "--no-lockscreen"])
        .args(["--socket", "status-bench"])
        .args(["--width", &options.width.to_string()])
        .args(["--height", &options.height.to_string()])
        .arg("--exit-with-session")
        .arg(format!("sh {}", script.display()))
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env(NESTED, "1")
        .env_remove("DISPLAY")
        .status()
        .context("could not run dbus-run-session")?;
    // KWin does not pass on the exit code of its session.
    anyhow::ensure!(options.out.exists(), "the benchmark did not finish");
    Ok(())
}

/// The running app. It stops when this drops.
struct RunningApp(Child);

impl Drop for RunningApp {
    fn drop(&mut self) {
        if let Err(error) = self.0.kill().and_then(|()| self.0.wait()) {
            eprintln!("could not stop the app: {error}");
        }
    }
}

/// Collects the `startup: NAME after N ms` lines of the app log.
fn measure_startup(command: &mut Command, samples: &mut Samples) -> Result<()> {
    command.env("RUST_LOG", "info").stderr(Stdio::piped());
    let mut app = RunningApp(command.spawn()?);
    let log = BufReader::new(app.0.stderr.take().context("the app has no log")?);
    let (sender, milestones) = mpsc::channel();
    thread::spawn(move || {
        log.lines()
            .map_while(Result::ok)
            .filter_map(|line| parse_milestone(&line))
            .try_for_each(|milestone| sender.send(milestone))
    });
    let deadline = Instant::now() + STARTUP_LIMIT;
    loop {
        let (name, milliseconds) = milestones
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .with_context(|| format!("the app did not log {LAST_MILESTONE:?}"))?;
        let last = name == LAST_MILESTONE;
        samples
            .entry(format!("{name} ms"))
            .or_default()
            .push(milliseconds);
        if last {
            return Ok(());
        }
    }
}

fn parse_milestone(line: &str) -> Option<(String, f64)> {
    let (name, rest) = line.split_once("startup: ")?.1.split_once(" after ")?;
    Some((name.into(), rest.split_once(" ms")?.0.parse().ok()?))
}

fn measure_rest(command: &mut Command, options: &Options, samples: &mut Samples) -> Result<()> {
    let app = RunningApp(command.stderr(Stdio::null()).spawn()?);
    let mut system = System::new()?;
    let mut read_usage = || {
        let pid = Pid::from_u32(app.0.id());
        system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        let process = system.process(pid).context("the app stopped")?;
        let cpu_seconds = process.accumulated_cpu_time() as f64 / 1e3;
        let gpu_seconds = gpu::busy_ns(app.0.id())? as f64 / 1e9;
        let memory_mib = process.memory() as f64 / 1024.0 / 1024.0;
        anyhow::Ok([cpu_seconds, gpu_seconds, memory_mib])
    };
    thread::sleep(Duration::from_secs(options.warmup));
    let started = Instant::now();
    let [cpu_before, gpu_before, _] = read_usage()?;
    thread::sleep(Duration::from_secs(options.window));
    let [cpu, gpu, memory] = read_usage()?;
    let percent = |busy: f64| busy / started.elapsed().as_secs_f64() * 100.0;
    for (name, value) in [
        ("cpu_percent", percent(cpu - cpu_before)),
        ("gpu_percent", percent(gpu - gpu_before)),
        ("memory_mib", memory),
    ] {
        samples.entry(name.into()).or_default().push(value);
    }
    Ok(())
}
