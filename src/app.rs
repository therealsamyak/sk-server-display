//! Command line, and the start of the dashboard.

use std::{
    io::{self, Read as _},
    path::{Path, PathBuf},
};

use anyhow::{Context as _, bail, ensure};
use clap::{Args, Parser};
use gpui::{App, Application, QuitMode};

use crate::{
    config::{StatusConfigFile, T3UsageConfig, UsageSource, default_status_config_path},
    dashboard::{LoadedConfig, StatusDisplayApp, StatusWindowSettings, bind_status_keys},
    metrics::agent_usage,
    platform::{
        DisplaySelector,
        relaunch::{report_start_error, startup_args, wait_for_predecessor},
        update::handle_app_update_worker,
    },
    profile::{export_profile, import_profile},
};

/// Command-line options for the server status display.
#[derive(Debug, Parser)]
#[command(version, about)]
struct StatusDisplayArgs {
    /// Configuration file. Default: `server-status-display/config.toml` in
    /// the user configuration folder.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Display for the status window: `last`, `auto`, `primary`, or a number from 1.
    /// Default: `display` in the configuration.
    #[arg(long)]
    display: Option<DisplaySelector>,

    /// Open as a normal window instead of fullscreen.
    #[arg(long)]
    windowed: bool,

    #[command(flatten)]
    task: TaskArgs,
}

/// Tasks that run in place of the dashboard, one at a time.
#[derive(Args, Debug)]
#[group(multiple = false)]
struct TaskArgs {
    /// Check the configuration file, print its problems, and exit with 0 or 2.
    #[arg(long)]
    check_config: bool,

    /// Copy the configuration and its images to a new profile directory.
    #[arg(long, value_name = "DIRECTORY")]
    export_profile: Option<PathBuf>,

    /// Restore a portable directory to a new profile. Use --config to set its location.
    #[arg(long, value_name = "DIRECTORY")]
    import_profile: Option<PathBuf>,

    /// Pair a configured T3 Usage server by its 1-based position. Read the code from stdin.
    #[arg(long, value_name = "SERVER")]
    pair_t3_usage: Option<usize>,

    /// Verify all T3 usage ranges without opening the dashboard.
    #[arg(long)]
    check_t3_usage: bool,
}

pub(super) fn run() {
    if let Some(result) = handle_app_update_worker() {
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    crate::startup::record_process_start();
    let (reloading, args) = startup_args();
    let args = StatusDisplayArgs::parse_from(args);
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        // The transport can log handshake credentials and private usage records at trace level.
        .filter_module("tungstenite", log::LevelFilter::Off)
        .filter_module("ureq", log::LevelFilter::Off)
        .filter_module("ureq_proto", log::LevelFilter::Off)
        .init();
    if let Err(error) = run_task_or_dashboard(args, reloading) {
        if reloading {
            report_start_error(&error);
        }
        log::error!("{error:#}");
        std::process::exit(2);
    }
}

fn run_task_or_dashboard(args: StatusDisplayArgs, reloading: bool) -> anyhow::Result<()> {
    let config = args.config;
    let task = args.task;
    if task.check_config {
        check_config(config);
        Ok(())
    } else if task.check_t3_usage {
        agent_usage::check_t3_usage(&t3_usage_config(config)?)
    } else if let Some(server) = task.pair_t3_usage {
        pair_t3_usage(config, server)
    } else if let Some(destination) = task.export_profile {
        export_profile(config.as_deref(), &destination)?;
        println!("Exported profile to {}", destination.display());
        Ok(())
    } else if let Some(source) = task.import_profile {
        import_new_profile(config, &source)
    } else {
        let settings = StatusWindowSettings {
            display: args.display,
            windowed: args.windowed,
            inherited_wayland_socket: inherited_wayland_socket(),
        };
        let config = LoadedConfig::load(StatusConfigFile::new(config))?;
        if !reloading || wait_for_predecessor()? {
            open_dashboard(config, settings);
        }
        Ok(())
    }
}

fn open_dashboard(config: LoadedConfig, settings: StatusWindowSettings) {
    // Wall displays skip the per-window AccessKit connection.
    Application::new_inaccessible(gpui_platform::current_platform(false))
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            crate::fonts::load_status_fonts(cx);
            bind_status_keys(cx);
            let app = StatusDisplayApp::start(config, settings, cx);
            // This also keeps the app alive for the whole run.
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty() {
                    app.update(cx, StatusDisplayApp::status_window_closed);
                }
            })
            .detach();
        });
}

fn inherited_wayland_socket() -> bool {
    let socket = std::env::var("WAYLAND_SOCKET").ok();
    cfg!(target_os = "linux")
        && socket
            .and_then(|fd| fd.parse::<u32>().ok())
            .is_some_and(|fd| PathBuf::from(format!("/proc/self/fd/{fd}")).exists())
}

/// Checks the configuration as a start does. Its problems go to stdout.
fn check_config(path: Option<PathBuf>) {
    let mut file = StatusConfigFile::new(path);
    if let Err(error) = file.load_status_config() {
        println!("{error:#}");
        std::process::exit(2);
    }
    let path = file.path().unwrap_or(Path::new("config.toml"));
    let result = if path.exists() {
        "OK"
    } else {
        "no file, so the app uses its defaults"
    };
    println!("{}: {result}", path.display());
}

fn t3_usage_config(config: Option<PathBuf>) -> anyhow::Result<T3UsageConfig> {
    match StatusConfigFile::new(config)
        .load_status_config()?
        .ai_usage
        .source
    {
        UsageSource::T3(usage) => Ok(usage),
        UsageSource::Local | UsageSource::Proxy(_) => bail!("Configure [ai_usage.t3] first."),
    }
}

fn pair_t3_usage(config: Option<PathBuf>, server: usize) -> anyhow::Result<()> {
    let usage = t3_usage_config(config)?;
    let mut code = String::new();
    io::stdin().lock().take(8193).read_to_string(&mut code)?;
    ensure!(
        code.len() <= 8192 && !code.trim().is_empty(),
        "Supply one pairing code on stdin."
    );
    agent_usage::pair_t3_usage(&usage, server, code.trim())?;
    println!("T3 usage paired with automatic renewal.");
    Ok(())
}

fn import_new_profile(config: Option<PathBuf>, source: &Path) -> anyhow::Result<()> {
    let config = config
        .or_else(default_status_config_path)
        .context("set the new configuration path with --config")?;
    import_profile(source, &config)?;
    println!("Imported profile to {}", config.display());
    Ok(())
}
