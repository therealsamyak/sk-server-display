//! Command-line startup and GPUI application composition.

use std::{
    io::{self, Read as _},
    path::PathBuf,
};

#[cfg(not(target_os = "linux"))]
use crate::platform::reload::{await_reload_commit, reject_reload_profile, status_startup_args};
use crate::{
    config::{StatusConfigFile, T3UsageConfig, UsageSource, default_status_config_path},
    metrics::{StatusBoard, StatusFeedSpec, build_status_feeds},
    platform::DisplaySelector,
    profile::{export_profile, import_profile},
    wallpaper::{StatusCarousel, find_style_wallpapers},
};
use clap::Parser;
use gpui::{App, AppContext as _, Application, Entity, Global, QuitMode};

use crate::dashboard::{
    StatusDisplayApp, StatusPowerControls, StatusWindowSettings, bind_status_keys,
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

    /// Check the configuration file, print its problems, and exit with 0 or 2.
    #[arg(long, conflicts_with_all = ["export_profile", "import_profile", "pair_t3_usage", "check_t3_usage"])]
    check_config: bool,

    /// Copy the configuration and its images to a new profile directory.
    #[arg(long, value_name = "DIRECTORY", conflicts_with = "import_profile")]
    export_profile: Option<PathBuf>,

    /// Restore a portable directory to a new profile. Use --config to set its location.
    #[arg(long, value_name = "DIRECTORY")]
    import_profile: Option<PathBuf>,

    /// Pair a configured T3 Usage server by its 1-based position. Read the code from stdin.
    #[arg(long, value_name = "SERVER", conflicts_with_all = ["export_profile", "import_profile", "check_t3_usage"])]
    pair_t3_usage: Option<usize>,

    /// Verify all T3 usage ranges without opening the dashboard.
    #[arg(long, conflicts_with_all = ["export_profile", "import_profile"])]
    check_t3_usage: bool,
}

/// Global that keeps the status display controller alive for the whole run.
struct StatusDisplayRoot(Entity<StatusDisplayApp>);

impl Global for StatusDisplayRoot {}

/// Validated configuration and artwork for a new dashboard.
pub(crate) struct StatusDashboardProfile {
    settings: StatusWindowSettings,
    feeds: Vec<StatusFeedSpec>,
    carousel: StatusCarousel,
}

impl StatusDashboardProfile {
    /// Load the profile once, before replacing a running dashboard.
    pub(crate) fn load_dashboard_profile(
        settings: StatusWindowSettings,
        mut config_file: StatusConfigFile,
    ) -> anyhow::Result<Self> {
        let config = config_file.load_status_config()?;
        let feeds = build_status_feeds(&config)?;
        let presets = config
            .wallpapers
            .presets
            .as_deref()
            .map(find_style_wallpapers);
        Ok(Self {
            settings,
            feeds,
            carousel: StatusCarousel::new(config, config_file, presets),
        })
    }

    fn open_dashboard(
        self,
        controls: Option<StatusPowerControls>,
        cx: &mut App,
    ) -> Entity<StatusDisplayApp> {
        let carousel = cx.new(|_| self.carousel);
        let board = StatusBoard::start(self.feeds, carousel.clone(), cx);
        StatusDisplayApp::start_status_display(board, carousel, self.settings, controls, cx)
    }
}

/// Replace the Linux dashboard while keeping its supervising process alive.
#[cfg(target_os = "linux")]
pub(crate) fn replace_status_dashboard(
    mut profile: StatusDashboardProfile,
    cx: &mut App,
) -> anyhow::Result<()> {
    let previous = cx.global::<StatusDisplayRoot>().0.clone();
    let dashboard = previous.read(cx);
    if dashboard.camera_off_unsaved(cx) {
        profile.carousel.keep_camera_off();
    }
    // Keep camera sleep running with its display power queue and any wake
    // that a sleeping display is owed.
    let controls = dashboard.status_power_controls();
    let replacement = profile.open_dashboard(Some(controls), cx);
    anyhow::ensure!(
        replacement.read(cx).has_status_window(),
        "Could not open the replacement dashboard."
    );
    cx.set_global(StatusDisplayRoot(replacement));
    previous.update(cx, |previous, cx| previous.close_status_window(cx));
    Ok(())
}

pub(super) fn run() {
    if let Some(result) = crate::platform::update::handle_app_update_worker() {
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    crate::startup::record_process_start();
    #[cfg(not(target_os = "linux"))]
    let (reloading, args) = status_startup_args();
    #[cfg(target_os = "linux")]
    let (reloading, args) = (false, std::env::args_os());
    let args = StatusDisplayArgs::parse_from(args);
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        // The transport can log handshake credentials and private usage records at trace level.
        .filter_module("tungstenite", log::LevelFilter::Off)
        .filter_module("ureq", log::LevelFilter::Off)
        .filter_module("ureq_proto", log::LevelFilter::Off)
        .try_init();

    if let Some(server) = args.pair_t3_usage {
        if let Err(error) = pair_t3_usage(args.config.as_deref(), server) {
            log::error!("{error:#}");
            std::process::exit(2);
        }
        return;
    }

    if args.check_t3_usage {
        if let Err(error) = t3_usage_config(args.config.as_deref())
            .and_then(crate::metrics::agent_usage::check_t3_usage)
        {
            log::error!("{error:#}");
            std::process::exit(2);
        }
        return;
    }

    if args.check_config {
        std::process::exit(check_config(args.config));
    }

    if args.export_profile.is_some() || args.import_profile.is_some() {
        if let Err(error) = transfer_profile(&args) {
            log::error!("{error:#}");
            std::process::exit(2);
        }
        return;
    }

    let settings = StatusWindowSettings {
        display: args.display,
        windowed: args.windowed,
        inherited_wayland_socket: cfg!(target_os = "linux")
            && std::env::var("WAYLAND_SOCKET")
                .ok()
                .and_then(|fd| fd.parse::<u32>().ok())
                .is_some_and(|fd| PathBuf::from(format!("/proc/self/fd/{fd}")).exists()),
    };
    let config_file = StatusConfigFile::new(args.config);
    let profile = match StatusDashboardProfile::load_dashboard_profile(settings, config_file) {
        Ok(profile) => profile,
        Err(error) => abort_status_profile(reloading, &error),
    };
    #[cfg(not(target_os = "linux"))]
    if reloading {
        match await_reload_commit() {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                log::error!("could not finish reloading the status display: {error:#}");
                std::process::exit(1);
            }
        }
    }
    // Wall displays skip the per-window AccessKit connection.
    let application = Application::new_inaccessible(gpui_platform::current_platform(false))
        .with_quit_mode(QuitMode::Explicit);
    application.run(move |cx: &mut App| {
        crate::fonts::load_status_fonts(cx);
        bind_status_keys(cx);
        let app = profile.open_dashboard(None, cx);
        cx.set_global(StatusDisplayRoot(app));
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.global::<StatusDisplayRoot>()
                    .0
                    .clone()
                    .update(cx, |app, cx| app.handle_status_window_closed(cx));
            }
        })
        .detach();
    });
}

fn abort_status_profile(_reloading: bool, error: &anyhow::Error) -> ! {
    log::error!("{error:#}");
    #[cfg(not(target_os = "linux"))]
    if _reloading && let Err(report_error) = reject_reload_profile(error) {
        log::debug!("could not report a reload profile error: {report_error:#}");
    }
    std::process::exit(2);
}

/// Checks the configuration as a start does, and returns the exit code.
fn check_config(path: Option<PathBuf>) -> i32 {
    let mut file = StatusConfigFile::new(path);
    let checked = file
        .load_status_config()
        .and_then(|config| build_status_feeds(&config));
    let name = file
        .path()
        .map_or("config.toml".into(), |path| path.display().to_string());
    match checked {
        Ok(_) if file.path().is_some_and(|path| path.exists()) => println!("{name}: OK"),
        Ok(_) => println!("{name}: no file, so the app uses its defaults"),
        Err(error) => {
            println!("{error:#}");
            return 2;
        }
    }
    0
}

fn t3_usage_config(config: Option<&std::path::Path>) -> anyhow::Result<T3UsageConfig> {
    let config = StatusConfigFile::new(config.map(Into::into)).load_status_config()?;
    match config.ai_usage.source {
        UsageSource::T3(usage) => Ok(usage),
        UsageSource::Local | UsageSource::Proxy(_) => {
            anyhow::bail!("Configure [ai_usage.t3] first.")
        }
    }
}

fn pair_t3_usage(config: Option<&std::path::Path>, server: usize) -> anyhow::Result<()> {
    let usage = t3_usage_config(config)?;
    let mut code = String::new();
    io::stdin().lock().take(8193).read_to_string(&mut code)?;
    anyhow::ensure!(
        code.len() <= 8192 && !code.trim().is_empty(),
        "Supply one pairing code on stdin."
    );
    crate::metrics::agent_usage::pair_t3_usage(usage, server, code.trim())?;
    println!("T3 usage paired with automatic renewal.");
    Ok(())
}

fn transfer_profile(args: &StatusDisplayArgs) -> anyhow::Result<()> {
    use anyhow::Context as _;

    if let Some(destination) = &args.export_profile {
        export_profile(args.config.as_deref(), destination)?;
        println!("Exported profile to {}", destination.display());
    }
    if let Some(source) = &args.import_profile {
        let config = args
            .config
            .clone()
            .or_else(default_status_config_path)
            .context("set the new configuration path with --config")?;
        import_profile(source, &config)?;
        println!("Imported profile to {}", config.display());
    }
    Ok(())
}
