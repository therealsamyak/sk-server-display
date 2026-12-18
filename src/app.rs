//! Command-line startup and GPUI application composition.

use std::path::PathBuf;

#[cfg(not(target_os = "linux"))]
use crate::platform::status_reload::{
    await_reload_commit, reject_reload_profile, status_startup_args,
};
use crate::{
    metrics::{
        StatusBoard, StatusConfig, StatusConfigFile, StatusFeedSpec, default_status_config_path,
        status_state_path,
    },
    platform::DisplaySelector,
    profile::{export_profile, import_profile},
    wallpaper::find_style_wallpapers,
    wallpaper::{StatusCarousel, StatusPlayback},
};
use clap::Parser;
use gpui::{App, AppContext as _, Application, Entity, Global, QuitMode};
use time::UtcOffset;

use crate::dashboard::{
    StatusDisplayApp, StatusPowerControls, StatusWindowSettings, bind_status_keys,
    quit_status_display,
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
    #[arg(long, default_value = "last")]
    display: DisplaySelector,

    /// Open as a normal window instead of fullscreen.
    #[arg(long)]
    windowed: bool,

    /// Copy hosts, artwork, and slideshow settings to a new profile directory.
    #[arg(long, value_name = "DIRECTORY", conflicts_with = "import_profile")]
    export_profile: Option<PathBuf>,

    /// Restore a portable directory to a new profile. Use --config to set its location.
    #[arg(long, value_name = "DIRECTORY")]
    import_profile: Option<PathBuf>,
}

/// Global that keeps the status display controller alive for the whole run.
struct StatusDisplayRoot(Entity<StatusDisplayApp>);

impl Global for StatusDisplayRoot {}

/// Validated configuration and artwork for a new dashboard.
pub(crate) struct StatusDashboardProfile {
    settings: StatusWindowSettings,
    config: StatusConfig,
    feeds: Vec<StatusFeedSpec>,
    carousel: StatusCarousel,
}

impl StatusDashboardProfile {
    /// Load the profile once, before replacing a running dashboard.
    pub(crate) fn load_dashboard_profile(
        mut settings: StatusWindowSettings,
        state_path: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let (config, feeds) = settings.config_file.load_status_feed_config()?;
        let playback = StatusPlayback::load_status_playback(state_path.as_deref())?;
        let wallpapers = config
            .preset_wallpapers
            .as_deref()
            .map(find_style_wallpapers);
        Ok(Self {
            settings,
            config,
            feeds,
            carousel: StatusCarousel::new_status_carousel(playback, state_path, wallpapers),
        })
    }

    fn open_dashboard(
        self,
        controls: Option<StatusPowerControls>,
        cx: &mut App,
    ) -> Entity<StatusDisplayApp> {
        let board = StatusBoard::new_status_board(self.feeds, cx);
        let carousel = cx.new(|_| self.carousel);
        StatusDisplayApp::start_status_display(
            board,
            carousel,
            self.config,
            self.settings,
            controls,
            cx,
        )
    }
}

/// Replace the Linux dashboard while keeping its supervising process alive.
#[cfg(target_os = "linux")]
pub(crate) fn replace_status_dashboard(
    mut profile: StatusDashboardProfile,
    cx: &mut App,
) -> anyhow::Result<()> {
    let previous = cx.global::<StatusDisplayRoot>().0.clone();
    // Keep the camera choice from memory. A failed save can leave an older
    // choice on disk, such as detection still on after the user turned it off.
    profile.carousel.state.presence = previous.read(cx).status_presence_settings(cx);
    // Keep camera sleep running with its display power queue and any wake
    // that a sleeping display is owed.
    let controls = previous.read(cx).status_power_controls();
    let replacement = profile.open_dashboard(Some(controls), cx);
    anyhow::ensure!(
        replacement.read(cx).has_status_window(),
        "Could not open the replacement dashboard."
    );
    cx.set_global(StatusDisplayRoot(replacement));
    previous.update(cx, |previous, cx| previous.close_status_window(cx));
    Ok(())
}

/// Starts the status display process.
pub(super) fn run_status_display() {
    if let Some(result) = crate::platform::status_update::handle_app_update_worker() {
        if let Err(error) = result {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    crate::status_startup::record_process_start();
    // Read the local offset before GPUI starts threads. The `time` crate
    // refuses this lookup in a multithreaded process on Unix.
    let local_offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    #[cfg(not(target_os = "linux"))]
    let (reloading, args) = status_startup_args();
    #[cfg(target_os = "linux")]
    let (reloading, args) = (false, std::env::args_os());
    let args = StatusDisplayArgs::parse_from(args);
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .try_init();

    if args.export_profile.is_some() || args.import_profile.is_some() {
        if let Err(error) = transfer_profile(&args) {
            log::error!("{error:#}");
            std::process::exit(2);
        }
        return;
    }

    let state_path = status_state_path(args.config.as_deref());
    let settings = StatusWindowSettings {
        selector: args.display,
        start_fullscreen: !args.windowed,
        inherited_wayland_socket: cfg!(target_os = "linux")
            && std::env::var("WAYLAND_SOCKET")
                .ok()
                .and_then(|fd| fd.parse::<u32>().ok())
                .is_some_and(|fd| PathBuf::from(format!("/proc/self/fd/{fd}")).exists()),
        local_offset,
        config_file: StatusConfigFile::new(args.config),
    };
    let profile = match StatusDashboardProfile::load_dashboard_profile(settings, state_path) {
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
    // No AccessKit adapter, as in Zed by default: a screen reader cannot
    // read the status display. The adapter adds a platform accessibility
    // connection to each window, and a wall display has no use for it.
    let application = Application::new_inaccessible(gpui_platform::current_platform(false))
        .with_quit_mode(QuitMode::Explicit);
    application.run(move |cx: &mut App| {
        crate::status_fonts::load_status_fonts(cx);
        bind_status_keys(cx);
        let app = profile.open_dashboard(None, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                if let Some(root) = cx.try_global::<StatusDisplayRoot>() {
                    root.0
                        .clone()
                        .update(cx, |app, cx| app.handle_status_window_closed(cx));
                } else {
                    quit_status_display(cx);
                }
            }
        })
        .detach();
        cx.set_global(StatusDisplayRoot(app));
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
