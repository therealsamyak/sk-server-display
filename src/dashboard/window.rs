//! Status window controller: opens the status window on the chosen display
//! and reopens it when monitors change.

mod apply_config;
mod display;
mod display_sleep;
mod setup;
#[cfg(target_os = "linux")]
mod touch_input;
mod wallpaper_browse;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task, WindowHandle};

#[cfg(target_os = "linux")]
use crate::config::StatusConfigFile;
#[cfg(target_os = "linux")]
use crate::platform::wayland::WaylandOutputLayout;
use crate::{
    config::ConfigWatch,
    dashboard::{
        format::DisplayFormats, redraw::StatusRedrawPause, release_check::StatusReleaseCheck,
        system_update_check::StatusSystemUpdateCheck, view::StatusView,
    },
    metrics::StatusBoard,
    platform::{DisplayChoice, DisplaySelector, StatusPower, StatusPresence},
    wallpaper::StatusCarousel,
};

/// Startup settings for the status window.
#[derive(Clone, Debug)]
pub struct StatusWindowSettings {
    /// `--display` wins over the configuration for this run.
    pub display: Option<DisplaySelector>,
    /// `--windowed` wins over the configuration for this run.
    pub windowed: bool,
    /// GPUI may connect to an inherited Wayland socket instead of the named display.
    pub inherited_wayland_socket: bool,
}

/// Status display app: owns the status window and its display placement.
pub struct StatusDisplayApp {
    board: Entity<StatusBoard>,
    carousel: Entity<StatusCarousel>,
    release_check: Entity<StatusReleaseCheck>,
    system_update_check: Entity<StatusSystemUpdateCheck>,
    settings: StatusWindowSettings,
    selector: DisplaySelector,
    fullscreen: bool,
    layer_fullscreen: bool,
    /// Idle inhibition for stay awake and camera sleep. Replacement
    /// windows share it, so a display change keeps the requests.
    power: Entity<StatusPower>,
    /// Camera sleep. It outlives each window.
    presence: Entity<StatusPresence>,
    /// Polls and redraws wait, because camera sleep has the display off.
    display_asleep: bool,
    window: Option<WindowHandle<StatusView>>,
    display: Option<DisplayChoice>,
    reconcile_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    refresh_queued: bool,
    config_watch: ConfigWatch,
    _config_watch_task: Task<()>,
    wallpaper_browse_task: Option<Task<()>>,
    _display_subscription: Subscription,
    _presence_subscription: Subscription,
    #[cfg(target_os = "linux")]
    wayland_layout: Option<WaylandOutputLayout>,
    #[cfg(target_os = "linux")]
    _wayland_output_task: Option<Task<()>>,
    #[cfg(target_os = "linux")]
    touch_input: Option<touch_input::TouchInput>,
}

/// Idle inhibition and camera sleep. They outlive each window and, on Linux,
/// each reloaded dashboard.
pub(crate) struct StatusPowerControls {
    power: Entity<StatusPower>,
    presence: Entity<StatusPresence>,
}

impl StatusDisplayApp {
    /// Return the launch settings and the configuration file for a dashboard reload.
    #[cfg(target_os = "linux")]
    pub(super) fn status_reload_inputs(
        &self,
        cx: &App,
    ) -> (StatusWindowSettings, StatusConfigFile) {
        let config_file = self.carousel.read(cx).config_file.clone();
        (self.settings.clone(), config_file.config_for_reload())
    }

    /// Whether the user turned camera sleep off and the save failed.
    #[cfg(target_os = "linux")]
    pub(crate) fn camera_off_unsaved(&self, cx: &App) -> bool {
        self.carousel.read(cx).camera_off_unsaved()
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
        settings: StatusWindowSettings,
        controls: Option<StatusPowerControls>,
        cx: &mut App,
    ) -> Entity<Self> {
        let config = carousel.read(cx).config.clone();
        let camera_sleep = config.camera_sleep.clone();
        let StatusPowerControls { power, presence } = match controls {
            Some(controls) => {
                controls.presence.update(cx, |presence, cx| {
                    if *presence.presence_settings() != camera_sleep {
                        presence.apply_presence_settings(camera_sleep, cx);
                    }
                });
                controls
            }
            None => {
                let power = cx.new(|_| StatusPower::default());
                let presence = cx.new(|cx| StatusPresence::new(camera_sleep, power.clone(), cx));
                StatusPowerControls { power, presence }
            }
        };
        // A reload keeps the running power controller. An unchanged choice
        // keeps its active request.
        let keep_awake = config.power.keep_awake;
        power.update(cx, |power, cx| power.set_keep_awake(keep_awake, cx));
        cx.set_global(super::StatusExitPresence(presence.downgrade()));
        cx.set_global(DisplayFormats::from(&config));
        cx.set_global(StatusRedrawPause(false));
        let app = cx.new(|cx| {
            let display_subscription = Self::observe_display_changes(cx);
            let presence_subscription = cx.observe(&presence, |app: &mut Self, _, cx| {
                app.follow_display_sleep(cx)
            });
            #[cfg(target_os = "linux")]
            let wayland_output_task = Self::observe_wayland_layout(&settings, cx);
            Self {
                board,
                carousel,
                system_update_check: cx
                    .new(|cx| StatusSystemUpdateCheck::new(config.updates.system, cx)),
                release_check: cx.new(|_| StatusReleaseCheck::new(config.updates)),
                selector: settings.display.unwrap_or(config.window.display),
                fullscreen: config.window.fullscreen && !settings.windowed,
                layer_fullscreen: false,
                power,
                presence,
                display_asleep: false,
                settings,
                window: None,
                display: None,
                reconcile_task: None,
                refresh_task: None,
                refresh_queued: false,
                config_watch: ConfigWatch::default(),
                _config_watch_task: Self::watch_config_file(cx),
                wallpaper_browse_task: None,
                _display_subscription: display_subscription,
                _presence_subscription: presence_subscription,
                #[cfg(target_os = "linux")]
                wayland_layout: None,
                #[cfg(target_os = "linux")]
                _wayland_output_task: wayland_output_task,
                #[cfg(target_os = "linux")]
                touch_input: None,
            }
        });
        app.update(cx, |app, cx| {
            app.reconcile_status_display(cx);
            // Camera sleep of a replaced dashboard can have the display off now.
            app.follow_display_sleep(cx);
            app.release_check
                .update(cx, |check, cx| check.start_release_check(cx));
        });
        app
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
