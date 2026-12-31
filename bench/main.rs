use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use serde::Serialize;

mod build;
mod process;
mod runtime;
#[cfg_attr(target_os = "linux", path = "session.rs")]
#[cfg_attr(not(target_os = "linux"), path = "desktop.rs")]
mod session;
mod stats;

#[derive(Parser)]
#[command(
    bin_name = "cargo bench --bench display --",
    about = "Benchmark status display builds and runtime"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Time release builds and report binary sizes.
    Build {
        #[arg(long)]
        out: PathBuf,
    },
    /// Time startup and measure steady-state use. Linux uses a nested KWin
    /// session, and Windows and macOS use the current desktop.
    Run {
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        args: RunArgs,
    },
}

#[derive(clap::Args)]
struct RunArgs {
    #[arg(long)]
    config: PathBuf,
    /// LABEL=BINARY. Repeat to compare builds.
    #[arg(long = "app", required = true, value_parser = parse_app)]
    apps: Vec<App>,
    /// Width of the nested Linux display. Default: 1920.
    #[arg(long)]
    width: Option<u32>,
    /// Height of the nested Linux display. Default: 1080.
    #[arg(long)]
    height: Option<u32>,
    #[arg(long, default_value = "10")]
    startup_runs: std::num::NonZeroUsize,
    #[arg(long, default_value = "3")]
    steady_runs: std::num::NonZeroUsize,
    #[arg(long, default_value = "20", value_parser = parse_warmup)]
    warmup: std::time::Duration,
    #[arg(long, default_value = "60", value_parser = parse_window)]
    window: std::time::Duration,
}

#[derive(Clone)]
struct App {
    key: String,
    binary: PathBuf,
}

fn parse_app(value: &str) -> Result<App> {
    let (key, binary) = value.split_once('=').context("use LABEL=BINARY")?;
    anyhow::ensure!(!key.is_empty() && !binary.is_empty(), "use LABEL=BINARY");
    anyhow::ensure!(
        !key.contains(['/', '\\']),
        "the app label must be a filename component"
    );
    Ok(App {
        key: key.to_owned(),
        binary: PathBuf::from(binary),
    })
}

fn parse_warmup(value: &str) -> Result<std::time::Duration> {
    let seconds = value.parse::<f64>()?;
    std::time::Duration::try_from_secs_f64(seconds)
        .context("--warmup must be finite and nonnegative")
}

fn parse_window(value: &str) -> Result<std::time::Duration> {
    let window = parse_warmup(value).context("--window must be finite and positive")?;
    anyhow::ensure!(!window.is_zero(), "--window must be finite and positive");
    Ok(window)
}

fn main() -> Result<()> {
    let mut args: Vec<_> = env::args_os().collect();
    // Cargo appends this argument to harness-free benchmarks.
    if args.last().is_some_and(|arg| arg == "--bench") {
        args.pop();
    }
    // cargo test --all-targets starts the harness-free target without a subcommand.
    if args.len() == 1 {
        return Ok(());
    }

    match Cli::parse_from(args).command {
        Command::Build { out } => build::run(&output_directory(&out)?)?,
        Command::Run { out, args } => runtime::run(&output_directory(&out)?, &args)?,
    }
    Ok(())
}

fn output_directory(out: &Path) -> Result<PathBuf> {
    fs::create_dir_all(out)
        .with_context(|| format!("could not create output directory {}", out.display()))?;
    // Unlike `canonicalize`, this adds no `\\?\` prefix on Windows. The GPUI
    // build script cannot use a target directory with that prefix.
    Ok(std::path::absolute(out)?)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("missing JSON output directory")?;
    let mut output = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut output, value)?;
    output
        .persist(path)
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

fn rounded(value: f64, factor: f64) -> f64 {
    (value * factor).round_ties_even() / factor
}
