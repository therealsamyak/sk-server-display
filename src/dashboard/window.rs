//! The app behind the status window: it owns the view and its window, follows
//! the configuration and the displays, and ends the app.

mod apply_config;
mod display;
mod exit;
#[cfg(target_os = "linux")]
mod touch_input;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task, Window, WindowHandle};

pub(super) use self::apply_config::ConfigRead;
pub(crate) use self::apply_config::LoadedConfig;
use self::exit::ExitState;
use super::{
    format::DisplayFormats,
    redraw::StatusRedrawPause,
    release_check::StatusReleaseCheck,
    system_update_check::StatusSystemUpdateCheck,
    view::{StatusUpdateDialog, StatusView},
};
use crate::{
    config::{ConfigWatch, StatusConfig},
    metrics::StatusBoard,
    platform::{DisplayChoice, DisplaySelector, StatusPower, StatusPresence},
    wallpaper::StatusCarousel,
};

/// Startup settings for the status window.
#[derive(Clone, Copy, Debug)]
pub struct StatusWindowSettings {
    /// `--display` wins over the configuration for this run.
    pub display: Option<DisplaySelector>,
    /// `--windowed` wins over the configuration for this run.
    pub windowed: bool,
    /// GPUI may connect to an inherited Wayland socket instead of the named display.
    pub inherited_wayland_socket: bool,
}

impl StatusWindowSettings {
    /// The display and the fullscreen choice of a new dashboard.
    fn window_place(self, config: &StatusConfig) -> (DisplaySelector, bool) {
        (
            self.display.unwrap_or(config.window.display),
            config.window.fullscreen && !self.windowed,
        )
    }
}

/// The parts of the dashboard that outlive its view.
#[derive(Clone)]
pub(super) struct DashboardParts {
    pub(super) board: Entity<StatusBoard>,
    pub(super) carousel: Entity<StatusCarousel>,
    /// Idle inhibition for stay awake and camera sleep.
    pub(super) power: Entity<StatusPower>,
    /// Camera sleep.
    pub(super) presence: Entity<StatusPresence>,
    pub(super) release_check: Entity<StatusReleaseCheck>,
    pub(super) system_update_check: Entity<StatusSystemUpdateCheck>,
}

pub struct StatusDisplayApp {
    parts: DashboardParts,
    settings: StatusWindowSettings,
    /// The dashboard. It moves to each new window, and only Reload replaces it.
    view: Entity<StatusView>,
    window: Option<WindowHandle<StatusView>>,
    display: Option<DisplayChoice>,
    selector: DisplaySelector,
    fullscreen: bool,
    /// Polls and redraws wait, because camera sleep has the display off.
    display_asleep: bool,
    exit: ExitState,
    config_watch: ConfigWatch,
    config_task: Task<()>,
    reconcile_task: Task<()>,
    _subscriptions: [Subscription; 2],
    #[cfg(target_os = "linux")]
    wayland_layout: Option<crate::platform::wayland::WaylandOutputLayout>,
    #[cfg(target_os = "linux")]
    _wayland_task: Task<()>,
    #[cfg(target_os = "linux")]
    touch_input: Option<touch_input::TouchInput>,
}

impl StatusDisplayApp {
    pub fn start(
        loaded: LoadedConfig,
        settings: StatusWindowSettings,
        cx: &mut App,
    ) -> Entity<Self> {
        let config = loaded.config.clone();
        let carousel =
            cx.new(|_| StatusCarousel::new(loaded.config, loaded.config_file, loaded.presets));
        let power = cx.new(|_| StatusPower::default());
        power.update(cx, |power, cx| {
            power.set_keep_awake(config.power.keep_awake, cx);
        });
        let camera_sleep = config.camera_sleep.clone();
        let parts = DashboardParts {
            board: StatusBoard::start(loaded.feeds, carousel.clone(), cx),
            presence: cx.new(|cx| StatusPresence::new(camera_sleep, power.clone(), cx)),
            release_check: cx.new(|_| StatusReleaseCheck::new(config.updates.clone())),
            system_update_check: cx
                .new(|cx| StatusSystemUpdateCheck::new(config.updates.system, cx)),
            carousel,
            power,
        };
        cx.set_global(DisplayFormats::from(&config));
        cx.set_global(StatusRedrawPause(false));
        let (selector, fullscreen) = settings.window_place(&config);
        let app = cx.new(|cx| Self {
            view: Self::new_view(&parts, cx),
            window: None,
            display: None,
            selector,
            fullscreen,
            display_asleep: false,
            exit: ExitState::Running,
            config_watch: ConfigWatch::default(),
            config_task: Task::ready(()),
            reconcile_task: Task::ready(()),
            _subscriptions: [
                Self::observe_display_changes(cx),
                cx.observe(&parts.presence, |app, _, cx| app.follow_display_sleep(cx)),
            ],
            #[cfg(target_os = "linux")]
            wayland_layout: None,
            #[cfg(target_os = "linux")]
            _wayland_task: Self::observe_wayland_layout(settings, cx),
            #[cfg(target_os = "linux")]
            touch_input: None,
            parts,
            settings,
        });
        app.update(cx, |app, cx| {
            app.reconcile_status_display(cx);
            app.read_config(ConfigRead::Edit, cx);
            let check = &app.parts.release_check;
            check.update(cx, StatusReleaseCheck::start_release_check);
        });
        app
    }

    fn new_view(parts: &DashboardParts, cx: &mut Context<Self>) -> Entity<StatusView> {
        let app = cx.weak_entity();
        cx.new(|cx| StatusView::new(parts.clone(), app, cx))
    }

    fn show_dialog(&self, dialog: StatusUpdateDialog, cx: &mut Context<Self>) {
        self.view
            .update(cx, |view, cx| view.show_dialog(dialog, cx));
    }

    /// Updates the view together with its window, if one is open.
    fn update_window<R>(
        &self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut StatusView, &mut Window, &mut Context<StatusView>) -> R,
    ) -> Option<R> {
        self.window?.update(cx, update).ok()
    }

    /// Pauses feed polls, redraw timers, and the slideshow while no one can see
    /// the display. When it wakes, each feed polls at once and each view draws.
    fn follow_display_sleep(&mut self, cx: &mut Context<Self>) {
        let parts = &self.parts;
        let asleep = parts.presence.read(cx).display_asleep();
        if std::mem::replace(&mut self.display_asleep, asleep) == asleep {
            return;
        }
        log::info!("dashboard {}", if asleep { "paused" } else { "continues" });
        cx.set_global(StatusRedrawPause(asleep));
        parts
            .board
            .update(cx, |board, cx| board.set_polls_paused(asleep, cx));
        if !asleep {
            parts.carousel.update(cx, |carousel, _| {
                carousel.last_switch = std::time::Instant::now()
            });
            cx.refresh_windows();
        }
    }
}
