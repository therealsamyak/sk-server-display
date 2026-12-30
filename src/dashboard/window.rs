//! Status window controller: opens the status window on the chosen display
//! and reopens it when monitors change.

mod display;
mod setup;
mod wallpaper_browse;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task, WindowHandle};

#[cfg(target_os = "linux")]
use crate::platform::wayland::WaylandOutputLayout;
use crate::{
    dashboard::{
        format::DisplayFormats, release_check::StatusReleaseCheck,
        system_update_check::StatusSystemUpdateCheck, view::StatusView,
    },
    metrics::{StatusBoard, StatusConfig, StatusConfigFile},
    platform::{DisplayChoice, DisplaySelector, StatusPower, StatusPresence},
    wallpaper::{StatusCarousel, find_style_wallpapers},
};

/// Startup settings for the status window.
#[derive(Clone, Debug)]
pub struct StatusWindowSettings {
    pub selector: DisplaySelector,
    pub start_fullscreen: bool,
    /// GPUI may connect to an inherited Wayland socket instead of the named display.
    pub inherited_wayland_socket: bool,
    /// Configuration file used at startup and refresh.
    pub config_file: StatusConfigFile,
}

/// Status display app: owns the status window and its display placement.
pub struct StatusDisplayApp {
    board: Entity<StatusBoard>,
    carousel: Entity<StatusCarousel>,
    release_check: Entity<StatusReleaseCheck>,
    system_update_check: Entity<StatusSystemUpdateCheck>,
    config: StatusConfig,
    settings: StatusWindowSettings,
    selector: DisplaySelector,
    fullscreen: bool,
    layer_fullscreen: bool,
    /// Idle inhibition for stay awake and camera sleep. Replacement
    /// windows share it, so a display change keeps the requests.
    power: Entity<StatusPower>,
    /// Camera sleep. It outlives each window.
    presence: Entity<StatusPresence>,
    window: Option<WindowHandle<StatusView>>,
    display: Option<DisplayChoice>,
    reconcile_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    refresh_queued: bool,
    wallpaper_browse_task: Option<Task<()>>,
    _display_subscription: Subscription,
    #[cfg(target_os = "linux")]
    wayland_layout: Option<WaylandOutputLayout>,
    #[cfg(target_os = "linux")]
    _wayland_output_task: Option<Task<()>>,
}

/// Idle inhibition and camera sleep. They outlive each window and, on Linux,
/// each reloaded dashboard.
pub(crate) struct StatusPowerControls {
    power: Entity<StatusPower>,
    presence: Entity<StatusPresence>,
}

impl StatusDisplayApp {
    /// Return the launch settings and slideshow path for a dashboard reload.
    #[cfg(target_os = "linux")]
    pub(super) fn status_reload_inputs(
        &self,
        cx: &App,
    ) -> (StatusWindowSettings, Option<std::path::PathBuf>) {
        let mut settings = self.settings.clone();
        settings.config_file = settings.config_file.config_for_reload();
        (settings, self.carousel.read(cx).state_path.clone())
    }

    /// Camera detection settings in memory, including a choice that a failed
    /// save did not write.
    #[cfg(target_os = "linux")]
    pub(crate) fn status_presence_settings(&self, cx: &App) -> crate::platform::PresenceSettings {
        self.carousel.read(cx).state.presence.clone()
    }

    /// Power requests and camera sleep, for a replacement dashboard.
    ///
    /// The replacement keeps them, so a reload never drops a sleep command in
    /// flight or the wake that a sleeping display is owed.
    #[cfg(target_os = "linux")]
    pub(crate) fn status_power_controls(&self) -> StatusPowerControls {
        StatusPowerControls {
            power: self.power.clone(),
            presence: self.presence.clone(),
        }
    }

    /// Whether the new dashboard opened a window.
    #[cfg(target_os = "linux")]
    pub(crate) fn has_status_window(&self) -> bool {
        self.window.is_some()
    }

    /// Close the old dashboard after its replacement is ready.
    #[cfg(target_os = "linux")]
    pub(crate) fn close_status_window(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = self.window.take()
            && let Err(error) = window.update(cx, |_, window, _| window.remove_window())
        {
            log::debug!("could not close the old dashboard: {error:#}");
        }
    }

    /// Starts the status display: chooses a display and opens the window.
    ///
    /// Pass `controls` to keep the power requests and camera sleep of a
    /// dashboard that this one replaces.
    pub fn start_status_display(
        board: Entity<StatusBoard>,
        carousel: Entity<StatusCarousel>,
        config: StatusConfig,
        settings: StatusWindowSettings,
        controls: Option<StatusPowerControls>,
        cx: &mut App,
    ) -> Entity<Self> {
        let StatusPowerControls { power, presence } = controls.unwrap_or_else(|| {
            let power = cx.new(|_| StatusPower::default());
            let presence_settings = carousel.read(cx).state.presence.clone();
            let presence = cx.new(|cx| StatusPresence::new(presence_settings, power.clone(), cx));
            StatusPowerControls { power, presence }
        });
        // A reload keeps the running power controller. An unchanged choice
        // keeps its active request.
        let keep_awake = carousel.read(cx).state.keep_awake;
        power.update(cx, |power, cx| power.set_keep_awake(keep_awake, cx));
        let release_candidates = carousel.read(cx).state.release_candidates;
        cx.set_global(super::StatusExitPresence(presence.downgrade()));
        cx.set_global(DisplayFormats::from(&config));
        let app = cx.new(|cx| {
            let display_subscription = Self::observe_display_changes(cx);
            #[cfg(target_os = "linux")]
            let (wayland_layout, wayland_output_task) = Self::observe_wayland_layout(&settings, cx);
            Self {
                board,
                carousel,
                release_check: cx.new(|_| StatusReleaseCheck::new(release_candidates)),
                system_update_check: cx.new(StatusSystemUpdateCheck::start_system_update_checks),
                config,
                selector: settings.selector,
                fullscreen: settings.start_fullscreen,
                layer_fullscreen: false,
                power,
                presence,
                settings,
                window: None,
                display: None,
                reconcile_task: None,
                refresh_task: None,
                refresh_queued: false,
                wallpaper_browse_task: None,
                _display_subscription: display_subscription,
                #[cfg(target_os = "linux")]
                wayland_layout,
                #[cfg(target_os = "linux")]
                _wayland_output_task: wayland_output_task,
            }
        });
        app.update(cx, |app, cx| {
            app.reconcile_status_display(cx);
            app.release_check
                .update(cx, |check, cx| check.start_release_check(cx));
        });
        app
    }

    /// Read the active profile and poll its feeds as soon as it is valid.
    pub fn refresh_status_profile(&mut self, cx: &mut Context<Self>) {
        if self.refresh_task.is_some() {
            self.refresh_queued = true;
            return;
        }
        let mut config_file = self.settings.config_file.clone();
        let load = cx.background_spawn(async move {
            let (config, feeds) = config_file.load_status_feed_config()?;
            let presets = config
                .preset_wallpapers
                .as_deref()
                .map(find_style_wallpapers);
            Ok::<_, anyhow::Error>((config_file, config, feeds, presets))
        });
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            if let Err(error) = this.update(cx, |app, cx| {
                app.refresh_task = None;
                match result {
                    Ok((config_file, config, feeds, presets)) => {
                        let board = if app.config.has_same_status_feeds(&config) {
                            app.board
                                .update(cx, |board, cx| board.refresh_all_feeds(cx));
                            None
                        } else {
                            app.board = StatusBoard::start(feeds, app.carousel.clone(), cx);
                            Some(app.board.clone())
                        };
                        app.settings.config_file = config_file;
                        cx.set_global(DisplayFormats::from(&config));
                        app.config = config;
                        let presets_changed = app.carousel.update(cx, |carousel, _| {
                            carousel.replace_wallpaper_presets(presets)
                        });
                        app.update_status_view(cx, |view, window, cx| {
                            view.apply_status_profile(board, presets_changed, window, cx);
                            // Cached panels show the new display formats too.
                            window.refresh();
                        });
                    }
                    Err(error) => {
                        log::warn!("cannot refresh status configuration: {error:#}");
                        app.update_status_view(cx, |view, _, cx| view.show_refresh_error(cx));
                    }
                }
                if std::mem::take(&mut app.refresh_queued) {
                    app.refresh_status_profile(cx);
                }
            }) {
                log::debug!("status display closed during refresh: {error:#}");
            }
        }));
    }

    /// Apply a result to the current window, which may have moved displays.
    pub(super) fn update_status_view(
        &self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut StatusView, &mut gpui::Window, &mut Context<StatusView>),
    ) {
        if let Some(window) = self.window
            && let Err(error) = window.update(cx, update)
        {
            log::debug!("could not update the status window: {error:#}");
        }
    }
}
