use std::{
    collections::BTreeMap,
    io::{BufRead as _, BufReader},
    os::unix::process::ExitStatusExt as _,
    path::Path,
    process::Stdio,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use serde::Serialize;

use super::{
    App, RunArgs,
    procfs::{self, ProcessStats},
    rounded,
    session::{Process, Session},
};

const MILESTONES: [&str; 3] = [
    "first view built",
    "first frame presented",
    "all feeds polled",
];

pub(super) fn run(out: &Path, args: &RunArgs) -> Result<()> {
    let mut results = BTreeMap::new();
    for app in &args.apps {
        ensure!(
            results
                .insert(app.key.as_str(), AppResults::default())
                .is_none(),
            "duplicate app label {}",
            app.key
        );
    }
    let ticks = procfs::clock_ticks()?;
    let session = Session::start(args.width, args.height)?;
    for run in 0..args.startup_runs.get() {
        for offset in 0..args.apps.len() {
            let index = if run % 2 == 0 {
                offset
            } else {
                args.apps.len() - 1 - offset
            };
            let app = &args.apps[index];
            let (milestones, outcome) = measure_startup(app, &args.config, &session)?;
            println!(
                "startup {} run {}: {}",
                app.key,
                run + 1,
                serde_json::to_string(&milestones)?
            );
            let result = results
                .get_mut(app.key.as_str())
                .context("missing app result")?;
            result.startup_runs.push(milestones);
            result.startup_outcomes.push(outcome);
            thread::sleep(Duration::from_secs(1));
        }
    }
    for run in 0..args.steady_runs.get() {
        for app in &args.apps {
            let screenshot = (run == 0).then_some(out);
            let steady = measure_steady(app, args, &session, ticks, screenshot)?;
            println!(
                "steady {} run {}: {}",
                app.key,
                run + 1,
                serde_json::to_string(&steady)?
            );
            results
                .get_mut(app.key.as_str())
                .context("missing app result")?
                .steady_runs
                .push(steady);
            thread::sleep(Duration::from_secs(2));
        }
    }
    drop(session);

    for (key, result) in &mut results {
        result.finish();
        eprintln!(
            "startup outcomes {key}: {}",
            serde_json::to_string(&result.startup_counts)?
        );
    }
    super::write_json(&out.join("run-results.json"), &results)?;
    let summaries: BTreeMap<_, _> = results
        .iter()
        .map(|(key, result)| (key, &result.summary))
        .collect();
    println!("{}", serde_json::to_string_pretty(&summaries)?);
    Ok(())
}

fn start_app(app: &App, config: &Path, session: &Session, capture: bool) -> Result<Process> {
    let mut command = session.command(&app.binary);
    command.arg("--config").arg(config).env("RUST_LOG", "info");
    if capture {
        command.stderr(Stdio::piped());
    }
    Process::spawn(&mut command)
}

type Milestones = BTreeMap<String, Milestone>;

#[derive(Serialize)]
struct Milestone {
    in_app_ms: f64,
    observed_ms: f64,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum StartupOutcome {
    Completed,
    Exited { exit_code: i32 },
    TimedOut,
}

fn measure_startup(
    app: &App,
    config: &Path,
    session: &Session,
) -> Result<(Milestones, StartupOutcome)> {
    let mut running = start_app(app, config, session, true)?;
    let started = Instant::now();
    let stderr = running.child.stderr.take().context("missing app stderr")?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut stderr = BufReader::new(stderr);
        let mut line = Vec::new();
        loop {
            line.clear();
            match stderr.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    eprintln!("could not read app stderr: {error}");
                    break;
                }
            }
            let observed_ms = rounded(started.elapsed().as_secs_f64() * 1000.0, 10.0);
            if let Some((key, in_app_ms)) = parse_milestone(&String::from_utf8_lossy(&line))
                && sender
                    .send((
                        key.to_owned(),
                        Milestone {
                            in_app_ms,
                            observed_ms,
                        },
                    ))
                    .is_err()
            {
                break;
            }
        }
    });

    let mut milestones = Milestones::new();
    let deadline = started + Duration::from_secs(30);
    while Instant::now() < deadline
        && !milestones.contains_key("all feeds polled")
        && running.child.try_wait()?.is_none()
    {
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok((name, milestone)) => {
                milestones.entry(name).or_insert(milestone);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                running.wait_for(deadline.saturating_duration_since(Instant::now()))?;
                break;
            }
        }
    }
    let status = running.child.try_wait()?;
    drop(running);
    while let Ok((name, milestone)) = receiver.recv_timeout(Duration::from_secs(1)) {
        milestones.entry(name).or_insert(milestone);
    }
    let outcome = if let Some(status) = status {
        let exit_code = status
            .code()
            .or_else(|| status.signal().map(|signal| -signal));
        StartupOutcome::Exited {
            exit_code: exit_code.context("missing app exit code or signal")?,
        }
    } else if milestones.contains_key("all feeds polled") {
        StartupOutcome::Completed
    } else {
        StartupOutcome::TimedOut
    };
    Ok((milestones, outcome))
}

fn parse_milestone(line: &str) -> Option<(&str, f64)> {
    let (_, message) = line.split_once("startup: ")?;
    let (name, remaining) = message.split_once(" after ")?;
    let (value, _) = remaining.split_once(" ms")?;
    let value: f64 = value.parse().ok()?;
    value.is_finite().then_some((name, value))
}

#[derive(Serialize)]
struct Steady {
    cpu_percent: f64,
    child_cpu_percent: f64,
    gpu_percent: f64,
    rss_mib_mean: f64,
    rss_mib_max: f64,
    pss_mib_mean: f64,
    threads: u32,
}

impl Steady {
    fn values(&self) -> [(&'static str, f64); 7] {
        [
            ("cpu_percent", self.cpu_percent),
            ("child_cpu_percent", self.child_cpu_percent),
            ("gpu_percent", self.gpu_percent),
            ("rss_mib_mean", self.rss_mib_mean),
            ("rss_mib_max", self.rss_mib_max),
            ("pss_mib_mean", self.pss_mib_mean),
            ("threads", f64::from(self.threads)),
        ]
    }
}

fn measure_steady(
    app: &App,
    args: &RunArgs,
    session: &Session,
    ticks: f64,
    screenshot: Option<&Path>,
) -> Result<Steady> {
    let running = start_app(app, &args.config, session, false)?;
    let stats = ProcessStats::new(running.child.id());
    thread::sleep(args.warmup);
    let [own_start, child_start] = stats.cpu_ticks()?;
    let gpu_start = stats.gpu_busy_ns()?;
    let start = Instant::now();
    let mut rss_sum = 0.0;
    let mut rss_max = 0;
    let mut pss_sum = 0.0;
    let mut count = 0.0;
    let (threads, elapsed) = loop {
        thread::sleep(Duration::from_secs(5).min(args.window.saturating_sub(start.elapsed())));
        let memory = stats.memory()?;
        rss_sum += f64::from(memory.rss_kib);
        rss_max = rss_max.max(memory.rss_kib);
        pss_sum += f64::from(memory.pss_kib);
        count += 1.0;
        let elapsed = start.elapsed();
        if elapsed >= args.window {
            break (memory.threads, elapsed.as_secs_f64());
        }
    };
    let [own_end, child_end] = stats.cpu_ticks()?;
    let gpu_end = stats.gpu_busy_ns()?;
    if let Some(out) = screenshot
        && let Err(error) = session.screenshot(out, &app.key)
    {
        eprintln!(
            "could not capture benchmark screenshot for {}: {error:#}",
            app.key
        );
    }
    Ok(Steady {
        cpu_percent: rounded((own_end - own_start) / ticks / elapsed * 100.0, 100.0),
        child_cpu_percent: rounded((child_end - child_start) / ticks / elapsed * 100.0, 100.0),
        gpu_percent: rounded((gpu_end - gpu_start) / 1e9 / elapsed * 100.0, 1000.0),
        rss_mib_mean: rounded(rss_sum / count / 1024.0, 10.0),
        rss_mib_max: rounded(f64::from(rss_max) / 1024.0, 10.0),
        pss_mib_mean: rounded(pss_sum / count / 1024.0, 10.0),
        threads,
    })
}

#[derive(Default, Serialize)]
struct Counts {
    completed: usize,
    exited: usize,
    timed_out: usize,
}

#[derive(Default, Serialize)]
struct AppResults {
    startup_runs: Vec<Milestones>,
    startup_outcomes: Vec<StartupOutcome>,
    steady_runs: Vec<Steady>,
    summary: BTreeMap<String, Summary>,
    startup_counts: Counts,
}

#[derive(Serialize)]
struct Summary {
    median: f64,
    min: f64,
    max: f64,
    n: usize,
}

impl Summary {
    fn from_samples(samples: &mut [f64]) -> Option<Self> {
        samples.sort_by(f64::total_cmp);
        let n = samples.len();
        let middle = *samples.get(n / 2)?;
        let median = if n.is_multiple_of(2) {
            f64::midpoint(*samples.get(n / 2 - 1)?, middle)
        } else {
            middle
        };
        Some(Self {
            median: rounded(median, 10.0),
            min: rounded(*samples.first()?, 10.0),
            max: rounded(*samples.last()?, 10.0),
            n,
        })
    }
}

impl AppResults {
    fn finish(&mut self) {
        let mut samples: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for run in &self.startup_runs {
            for name in MILESTONES {
                if let Some(milestone) = run.get(name) {
                    samples
                        .entry(format!("{name} in_app_ms"))
                        .or_default()
                        .push(milestone.in_app_ms);
                    samples
                        .entry(format!("{name} observed_ms"))
                        .or_default()
                        .push(milestone.observed_ms);
                }
            }
        }
        for run in &self.steady_runs {
            for (name, value) in run.values() {
                samples
                    .entry(format!("steady {name}"))
                    .or_default()
                    .push(value);
            }
        }
        self.summary = samples
            .into_iter()
            .filter_map(|(key, mut values)| Some((key, Summary::from_samples(&mut values)?)))
            .collect();
        for outcome in &self.startup_outcomes {
            match outcome {
                StartupOutcome::Completed => self.startup_counts.completed += 1,
                StartupOutcome::Exited { .. } => self.startup_counts.exited += 1,
                StartupOutcome::TimedOut => self.startup_counts.timed_out += 1,
            }
        }
    }
}
