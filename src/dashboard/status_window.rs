//! Status window controller: opens the status window on the chosen display
//! and reopens it when monitors change.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, DisplayEvent, Entity, Subscription, Task,
    TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, size,
};
use time::UtcOffset;

use crate::platform::DisplaySelector;

use crate::{
    dashboard::{
        status_release_check::StatusReleaseCheck,
        status_view::{StatusView, StatusViewSettings},
    },
    metrics::{StatusBoard, StatusConfig, StatusConfigFile},
    platform::{DisplayChoice, choose_status_display, ordered_status_displays},
    wallpaper::{StatusCarousel, find_style_wallpapers},
};

/// Wait time after a display event before the window moves. Windows and
/// macOS report one monitor change as several events.
const DISPLAY_CHANGE_SETTLE_DELAY: Duration = Duration::from_millis(750);

/// Startup settings for the status window.
#[derive(Clone, Debug)]
pub struct StatusWindowSettings {
    pub selector: DisplaySelector,
    pub start_fullscreen: bool,
    pub local_offset: UtcOffset,
    /// Configuration file used at startup and refresh.
    pub config_file: StatusConfigFile,
}

/// Status display app: owns the status window and its display placement.
pub struct StatusDisplayApp {
    board: Entity<StatusBoard>,
    carousel: Entity<StatusCarousel>,
    release_check: Entity<StatusReleaseCheck>,
    config: StatusConfig,
    settings: StatusWindowSettings,
    selector: DisplaySelector,
    fullscreen: bool,
    /// User's idle inhibition preference for this app session.
    pub(super) keep_awake: bool,
    window: Option<WindowHandle<StatusView>>,
    display: Option<DisplayChoice>,
    reconcile_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    _display_subscription: Subscription,
}

impl StatusDisplayApp {
    /// Starts the status display: chooses a display and opens the window.
    pub fn start_status_display(
        board: Entity<StatusBoard>,
        carousel: Entity<StatusCarousel>,
        config: StatusConfig,
        settings: StatusWindowSettings,
        cx: &mut App,
    ) -> Entity<Self> {
        let app = cx.new(|cx| {
            let this = cx.weak_entity();
            let display_subscription = cx.observe_displays(move |event, cx| {
                log::info!("display event: {event:?}");
                if matches!(
                    event,
                    DisplayEvent::Added(_)
                        | DisplayEvent::Removed(_)
                        | DisplayEvent::Changed { .. }
                ) {
                    this.update(cx, |app: &mut StatusDisplayApp, cx| {
                        app.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx)
                    })
                    .ok();
                }
            });
            Self {
                board,
                carousel,
                release_check: cx.new(|_| StatusReleaseCheck::default()),
                config,
                selector: settings.selector,
                fullscreen: settings.start_fullscreen,
                keep_awake: false,
                settings,
                window: None,
                display: None,
                reconcile_task: None,
                refresh_task: None,
                _display_subscription: display_subscription,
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
                        let board = (!app.config.has_same_status_feeds(&config)).then(|| {
                            app.board = StatusBoard::new_status_board(feeds, cx);
                            app.board.clone()
                        });
                        app.settings.config_file = config_file;
                        app.config = config;
                        app.board
                            .update(cx, |board, cx| board.refresh_all_feeds(cx));
                        let presets_changed = app.carousel.update(cx, |carousel, _| {
                            carousel.replace_wallpaper_presets(presets)
                        });
                        app.update_status_view(cx, |view, window, cx| {
                            view.apply_status_profile(board, presets_changed, window, cx);
                        });
                    }
                    Err(error) => {
                        log::warn!("cannot refresh status configuration: {error:#}");
                        app.update_status_view(cx, |view, _, cx| view.show_refresh_error(cx));
                    }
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

    /// Moves the status window to the next display in left-to-right order.
    pub fn cycle_status_display(&mut self, cx: &mut Context<Self>) {
        let displays = ordered_status_displays(cx);
        if displays.is_empty() {
            return;
        }
        let current = self
            .display
            .as_ref()
            .and_then(|choice| displays.iter().position(|d| d.id() == choice.id))
            .unwrap_or(0);
        self.selector = DisplaySelector::Number((current + 1) % displays.len() + 1);
        self.schedule_display_reconcile(Duration::ZERO, cx);
    }

    fn schedule_display_reconcile(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.reconcile_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            this.update(cx, |app, cx| app.reconcile_status_display(cx))
                .ok();
        }));
    }

    /// Opens or reopens the status window when the chosen display changed.
    fn reconcile_status_display(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = choose_status_display(self.selector, cx) else {
            log::warn!("no display available for the status window");
            return;
        };
        let window_is_open = self
            .window
            .is_some_and(|window| window.update(cx, |_, _, _| ()).is_ok());
        if window_is_open && self.display.as_ref() == Some(&choice) {
            return;
        }
        log::info!("opening status window on {}", choice.label);

        if let Some(old) = self.window.take()
            && let Ok(fullscreen) = old.update(cx, |_, window, _| window.is_fullscreen())
        {
            self.fullscreen = fullscreen;
            self.open_status_window(&choice, cx);
            old.update(cx, |_, window, _| window.remove_window()).ok();
        } else {
            self.open_status_window(&choice, cx);
        }
        self.display = Some(choice);
    }

    fn open_status_window(&mut self, choice: &DisplayChoice, cx: &mut Context<Self>) {
        let windowed = Bounds::centered(
            Some(choice.id),
            size(
                choice.bounds.size.width * 0.8,
                choice.bounds.size.height * 0.8,
            ),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(if self.fullscreen {
                WindowBounds::Fullscreen(windowed)
            } else {
                WindowBounds::Windowed(windowed)
            }),
            display_id: Some(choice.id),
            titlebar: Some(TitlebarOptions {
                title: Some("Server status display".into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            app_id: Some("server-status-display".into()),
            ..Default::default()
        };
        let board = self.board.clone();
        let controller = cx.weak_entity();
        let label = choice.label.clone();
        let local_offset = self.settings.local_offset;
        let keep_awake = self.keep_awake;
        let carousel = self.carousel.clone();
        let release_check = self.release_check.clone();
        match cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                StatusView::new_status_view(
                    StatusViewSettings {
                        release_check,
                        display_label: label,
                        local_offset,
                        keep_awake,
                    },
                    board,
                    carousel,
                    controller,
                    window,
                    cx,
                )
            })
        }) {
            Ok(window) => self.window = Some(window),
            Err(error) => log::error!("failed to open status window: {error:#}"),
        }
    }
}
