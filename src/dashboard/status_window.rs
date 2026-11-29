//! Status window controller: opens the status window on the chosen display
//! and reopens it when monitors change. It also owns the tray icon for Run
//! in background and the away screen.

use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DisplayEvent, Entity, EntityId,
    FocusHandle, Pixels, Size, Subscription, Task, TitlebarOptions, WeakEntity, WindowBounds,
    WindowHandle, WindowKind, WindowOptions, size,
};
#[cfg(target_os = "linux")]
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    px,
};
use time::UtcOffset;

#[cfg(target_os = "linux")]
use crate::platform::status_wayland::{WaylandOutputLayout, WaylandOutputWatch};
use crate::platform::{
    DisplaySelector, PresenceAwayEvent, StatusPower, StatusPresence, StatusTray, StatusTrayAction,
    lock_status_session, set_app_icon_hidden, start_status_tray,
};

use crate::{
    dashboard::{
        quit_status_display,
        status_away::{AwayBlankView, away_window_options},
        status_release_check::StatusReleaseCheck,
        status_view::{StatusView, StatusViewSettings},
    },
    metrics::{StatusBoard, StatusConfig, StatusConfigFile},
    platform::{DisplayChoice, StatusDisplays},
    wallpaper::{StatusCarousel, StatusPicker, find_style_wallpapers},
};

/// The away screen checks its keyboard focus at this interval.
const AWAY_FOCUS_POLL: Duration = Duration::from_millis(250);
/// The away screen ends when the app loses focus for this long, as from
/// Alt+Tab or the Start menu. Focus moves between away windows in less time.
const AWAY_FOCUS_LOSS: Duration = Duration::from_millis(500);

/// Wait time after a display event before the window moves. Windows and
/// macOS report one monitor change as several events.
const DISPLAY_CHANGE_SETTLE_DELAY: Duration = Duration::from_millis(750);
const WALLPAPER_CHOOSER_FOCUS_TIMEOUT: Duration = Duration::from_secs(3);

/// Startup settings for the status window.
#[derive(Clone, Debug)]
pub struct StatusWindowSettings {
    pub selector: DisplaySelector,
    pub start_fullscreen: bool,
    /// GPUI may connect to an inherited Wayland socket instead of the named display.
    pub inherited_wayland_socket: bool,
    pub local_offset: UtcOffset,
    /// Configuration file used at startup and refresh.
    pub config_file: StatusConfigFile,
}

/// Away screen windows and state while the away screen shows.
struct AwayScreen {
    /// Black windows on the displays without the dashboard.
    blank_windows: Vec<WindowHandle<AwayBlankView>>,
    /// The dashboard window was closed to the tray before the away screen.
    was_hidden: bool,
    /// Lock request in progress. The away screen closes when it finishes.
    ending: Option<Task<()>>,
    /// Ends the away screen when another app takes the keyboard focus.
    _focus_watch: Task<()>,
}

/// Detects that the away screen lost the keyboard focus to another app.
///
/// macOS and some Windows setups never give the away windows focus. The
/// watch starts only after an away window had focus once.
#[derive(Debug, Default)]
struct AwayFocusWatch {
    had_focus: bool,
    unfocused_since: Option<std::time::Instant>,
}

impl AwayFocusWatch {
    /// Records one check. Returns true when the focus was gone long enough.
    fn focus_lost(&mut self, focused: bool, now: std::time::Instant) -> bool {
        if focused {
            self.had_focus = true;
            self.unfocused_since = None;
            return false;
        }
        if !self.had_focus {
            return false;
        }
        let since = *self.unfocused_since.get_or_insert(now);
        now.saturating_duration_since(since) >= AWAY_FOCUS_LOSS
    }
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
    layer_fullscreen: bool,
    /// Idle inhibition for stay awake and camera sleep. Replacement
    /// windows share it, so a display change keeps the requests.
    power: Entity<StatusPower>,
    /// Camera sleep. It outlives each window.
    presence: Entity<StatusPresence>,
    window: Option<WindowHandle<StatusView>>,
    /// The open window is an away window.
    window_is_away: bool,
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
    /// Tray icon while Run in background is on and the desktop hosts tray icons.
    tray: Option<StatusTray>,
    /// Starts the tray icon and applies its menu choices.
    tray_task: Option<Task<()>>,
    /// The user closed the window, and the app runs in the tray.
    hidden: bool,
    away: Option<AwayScreen>,
    /// Black away windows to close after the away screen ends.
    closing_windows: Vec<AnyWindowHandle>,
    _presence_subscription: Subscription,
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
    pub fn start_status_display(
        board: Entity<StatusBoard>,
        carousel: Entity<StatusCarousel>,
        config: StatusConfig,
        settings: StatusWindowSettings,
        cx: &mut App,
    ) -> Entity<Self> {
        let power = cx.new(|_| StatusPower::default());
        let presence_settings = carousel.read(cx).state.presence.clone();
        let presence =
            cx.new(|cx| StatusPresence::new_status_presence(presence_settings, power.clone(), cx));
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
                        if let DisplayEvent::Removed(id) = event
                            && app.layer_fullscreen
                            && app.display.as_ref().is_some_and(|display| display.id == id)
                        {
                            app.display = None;
                        }
                        // A display change can uncover a display. End the away screen, as Lively does.
                        app.end_away_screen(cx);
                        app.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
                    })
                    .ok();
                }
            });
            #[cfg(target_os = "linux")]
            let (wayland_layout, wayland_output_task) = Self::observe_wayland_layout(&settings, cx);
            let presence_subscription = cx.subscribe(
                &presence,
                |app, _, event: &PresenceAwayEvent, cx| match event {
                    PresenceAwayEvent::Left => app.start_away_screen(cx),
                    PresenceAwayEvent::Returned => app.end_away_screen(cx),
                },
            );
            Self {
                board,
                carousel,
                release_check: cx.new(|_| StatusReleaseCheck::default()),
                config,
                selector: settings.selector,
                fullscreen: settings.start_fullscreen,
                layer_fullscreen: false,
                power,
                presence,
                settings,
                window: None,
                window_is_away: false,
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
                tray: None,
                tray_task: None,
                hidden: false,
                away: None,
                closing_windows: Vec::new(),
                _presence_subscription: presence_subscription,
            }
        });
        app.update(cx, |app, cx| {
            if app.carousel.read(cx).state.run_in_background {
                app.start_tray(cx);
            }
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

    #[cfg(target_os = "linux")]
    fn observe_wayland_layout(
        settings: &StatusWindowSettings,
        cx: &mut Context<Self>,
    ) -> (Option<WaylandOutputLayout>, Option<Task<()>>) {
        if settings.inherited_wayland_socket || cx.compositor_name() != "Wayland" {
            return (None, None);
        }
        let mut watch = match WaylandOutputWatch::connect(cx) {
            Ok(watch) => watch,
            Err(error) => {
                log::debug!("cannot monitor the Wayland display layout: {error:#}");
                return (None, None);
            }
        };
        let layout = watch.layout();
        let task = cx.spawn(async move |app, cx| {
            loop {
                let layout = match watch.next_layout().await {
                    Ok(layout) => layout,
                    Err(error) => {
                        log::debug!("Wayland output watch ended: {error:#}");
                        return;
                    }
                };
                if app
                    .update(cx, |app, cx| {
                        if app.wayland_layout.as_ref() != Some(&layout) {
                            app.wayland_layout = Some(layout);
                            app.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        (Some(layout), Some(task))
    }

    fn status_displays(&self, cx: &App) -> StatusDisplays {
        StatusDisplays::read(
            cx,
            #[cfg(target_os = "linux")]
            self.wayland_layout.as_ref(),
        )
    }

    /// Moves the status window to the next display in left-to-right order.
    pub fn cycle_status_display(&mut self, cx: &mut Context<Self>) {
        let displays = self.status_displays(cx);
        let Some(next) = displays.next_display(self.display.as_ref().map(|choice| choice.id))
        else {
            return;
        };
        self.selector = next;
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

    /// Handle the close of the last window. Recover a compositor-closed
    /// fullscreen surface after its monitor disconnects. The app keeps
    /// running in the tray, and during the away screen.
    pub(crate) fn handle_status_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.away.is_some() || self.hidden {
            return;
        }
        if self.layer_fullscreen {
            self.window = None;
            self.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
        } else if self.tray.is_none() {
            quit_status_display(cx);
        }
    }

    /// Whether the dashboard is waiting for its fullscreen wallpaper chooser.
    pub(super) fn wallpaper_browse_pending(&self) -> bool {
        self.wallpaper_browse_task.is_some()
    }

    /// Keep the temporary window open until the wallpaper chooser returns.
    pub(super) fn browse_wallpaper_file(
        &mut self,
        picker: WeakEntity<StatusPicker>,
        form: EntityId,
        cx: &mut Context<Self>,
    ) {
        let Some(window) = self.window else { return };
        let window = window.into();
        self.wallpaper_browse_task = Some(cx.spawn(async move |app, cx| {
            let deadline = Instant::now() + WALLPAPER_CHOOSER_FOCUS_TIMEOUT;
            let chosen = loop {
                match cx.update(|cx| {
                    anyhow::ensure!(
                        cx.windows().contains(&window),
                        "The wallpaper window closed."
                    );
                    anyhow::ensure!(
                        picker
                            .read_with(cx, |picker, _| picker.wallpaper_import_form_id())
                            .is_ok_and(|id| id == Some(form)),
                        "The wallpaper import form closed."
                    );
                    Ok((cx.active_window() == Some(window))
                        .then(|| StatusPicker::choose_wallpaper_file(cx)))
                }) {
                    Ok(Some(request)) => break request.await,
                    Err(error) => break Err(error),
                    Ok(None) if Instant::now() >= deadline => {
                        break Err(anyhow::anyhow!(
                            "The wallpaper window could not take focus."
                        ));
                    }
                    Ok(None) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await
                    }
                }
            };
            if let Err(error) = picker.update_in(cx, |picker, window, cx| {
                picker.apply_wallpaper_file(form, chosen, window, cx);
            }) {
                log::debug!("wallpaper picker closed: {error:#}");
            }
            if let Err(error) = app.update(cx, |app, cx| app.finish_wallpaper_browse(cx)) {
                log::debug!("dashboard closed during wallpaper selection: {error:#}");
            }
        }));
    }

    fn finish_wallpaper_browse(&mut self, cx: &mut Context<Self>) {
        self.wallpaper_browse_task = None;
        let Some(window) = self.window else { return };
        let Ok((view, focus)) =
            window.update(cx, |_, window, cx| (cx.entity(), window.focused(cx)))
        else {
            return;
        };
        if self.reopen_status_window(true, view, focus, cx) {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        } else {
            let display = self.status_displays(cx).choose(self.selector, cx);
            if window
                .update(cx, |view, window, cx| {
                    if let Some(display) = &display {
                        view.update_display_label(&display.label, cx);
                    }
                    window.toggle_fullscreen();
                })
                .is_ok()
            {
                self.display = display;
                self.fullscreen = true;
            }
        }
    }

    /// Opens or reopens the status window when the chosen display changed.
    fn reconcile_status_display(&mut self, cx: &mut Context<Self>) {
        if self.wallpaper_browse_task.is_some() || (self.hidden && self.away.is_none()) {
            return;
        }
        if self.layer_fullscreen
            && self.window.is_none()
            && let Some(closed) = &self.display
            && cx
                .displays()
                .iter()
                .any(|display| display.id() == closed.id)
        {
            // The surface closed while its output remained connected.
            quit_status_display(cx);
            return;
        }
        let Some(choice) = self.status_displays(cx).choose(self.selector, cx) else {
            log::warn!("no display available for the status window");
            return;
        };
        if let Some(current) = &self.display
            && let Some(window) = self.window
            && self.window_is_away == self.away.is_some()
        {
            if self.layer_fullscreen
                && !self.window_is_away
                && choice.layer_shell
                && current.id == choice.id
            {
                let size = choice.bounds.size;
                if window
                    .update(cx, |view, window, cx| {
                        if size != window.viewport_size() {
                            window.resize(size);
                        }
                        view.update_display_label(&choice.label, cx);
                    })
                    .is_ok()
                {
                    self.display = Some(choice);
                    return;
                }
            } else if *current == choice && window.update(cx, |_, _, _| ()).is_ok() {
                return;
            }
        }
        log::info!("opening status window on {}", choice.label);

        // An away window is fullscreen by design. Keep the user's choice.
        if !self.window_is_away
            && let Some(old) = self.window
            && let Ok(fullscreen) =
                old.update(cx, |view, window, _| view.status_is_fullscreen(window))
        {
            self.fullscreen = fullscreen;
        }
        let old = self.window;
        if self.open_status_window(&choice, cx) {
            self.display = Some(choice);
            if let Some(old) = old {
                old.update(cx, |_, window, _| window.remove_window()).ok();
            }
        }
    }

    /// Opens a fullscreen or windowed status window on the current display
    /// to replace the open one. Returns `true` when the new window opened;
    /// the caller then closes the old window. On failure the old window
    /// stays.
    pub fn reopen_status_window(
        &mut self,
        fullscreen: bool,
        view: Entity<StatusView>,
        focus: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) -> bool {
        let displays = self.status_displays(cx);
        let Some(choice) = displays.choose(self.selector, cx) else {
            return false;
        };
        if fullscreen && !choice.layer_shell {
            return false;
        }
        let layer_size = fullscreen.then_some(choice.bounds.size);
        let options = self.status_window_options(&choice, fullscreen, layer_size, cx);
        match self.open_status_window_kind(
            &choice,
            options,
            layer_size.is_some(),
            Some((view, focus)),
            cx,
        ) {
            Ok(window) => {
                self.window = Some(window);
                self.display = Some(choice);
                self.fullscreen = fullscreen;
                self.layer_fullscreen = layer_size.is_some();
                true
            }
            Err(error) => {
                log::warn!("cannot replace the status window: {error:#}");
                false
            }
        }
    }

    /// Opens the status window on `choice`. On Wayland, a fullscreen window
    /// is a layer-shell surface on the output of `choice`: an xdg toplevel
    /// cannot ask for fullscreen on one output in GPUI, so the compositor
    /// would choose the output. Without layer-shell support, the window is
    /// a normal fullscreen window.
    ///
    /// During the away screen, the window is an away window: an overlay
    /// layer surface on Wayland, or a fullscreen or pop-up window elsewhere.
    fn open_status_window(&mut self, choice: &DisplayChoice, cx: &mut Context<Self>) -> bool {
        if self.away.is_some() {
            log::debug!("away window on the overlay layer: {}", choice.layer_shell);
            let mut result = self.open_status_window_kind(
                choice,
                away_window_options(choice, choice.layer_shell),
                choice.layer_shell,
                None,
                cx,
            );
            if let Err(error) = &result
                && choice.layer_shell
            {
                log::debug!("overlay layer refused: {error:#}");
                result = self.open_status_window_kind(
                    choice,
                    away_window_options(choice, false),
                    false,
                    None,
                    cx,
                );
            }
            return match result {
                Ok(window) => {
                    self.window = Some(window);
                    self.window_is_away = true;
                    true
                }
                Err(error) => {
                    log::error!("failed to open the away window: {error:#}");
                    false
                }
            };
        }
        if self.fullscreen && choice.layer_shell {
            let options = self.status_window_options(choice, true, Some(choice.bounds.size), cx);
            match self.open_status_window_kind(choice, options, true, None, cx) {
                Ok(window) => {
                    self.window = Some(window);
                    self.window_is_away = false;
                    self.layer_fullscreen = true;
                    return true;
                }
                Err(error) => log::warn!(
                    "cannot open a layer-shell status window, using xdg fullscreen: {error:#}"
                ),
            }
        }
        let options = self.status_window_options(choice, self.fullscreen, None, cx);
        match self.open_status_window_kind(choice, options, false, None, cx) {
            Ok(window) => {
                self.window = Some(window);
                self.window_is_away = false;
                self.layer_fullscreen = false;
                true
            }
            Err(error) => {
                log::error!("failed to open status window: {error:#}");
                false
            }
        }
    }

    /// Window options of a dashboard window. `layer_size` selects a Wayland
    /// layer-shell surface of that size.
    fn status_window_options(
        &self,
        choice: &DisplayChoice,
        fullscreen: bool,
        layer_size: Option<Size<Pixels>>,
        cx: &App,
    ) -> WindowOptions {
        let windowed = Bounds::centered(
            Some(choice.id),
            size(
                choice.bounds.size.width * 0.8,
                choice.bounds.size.height * 0.8,
            ),
            cx,
        );
        let window_bounds = if let Some(size) = layer_size {
            WindowBounds::Windowed(Bounds::new(Default::default(), size))
        } else if fullscreen {
            WindowBounds::Fullscreen(windowed)
        } else {
            WindowBounds::Windowed(windowed)
        };
        #[cfg(target_os = "linux")]
        let kind = if layer_size.is_some() {
            WindowKind::LayerShell(LayerShellOptions {
                namespace: "server-status-display".into(),
                // Let ordinary windows come forward on the dashboard's display.
                layer: Layer::Bottom,
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                // Cover the exclusive zones of panels too.
                exclusive_zone: Some(px(-1.)),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
                ..Default::default()
            })
        } else {
            WindowKind::Normal
        };
        #[cfg(not(target_os = "linux"))]
        let kind = WindowKind::Normal;
        WindowOptions {
            window_bounds: Some(window_bounds),
            kind,
            display_id: Some(choice.id),
            titlebar: Some(TitlebarOptions {
                title: Some("Server status display".into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            app_id: Some("server-status-display".into()),
            ..Default::default()
        }
    }

    /// Opens a status window with `options`. `layer_fullscreen` tells the
    /// view that the window is a layer surface that covers its display.
    fn open_status_window_kind(
        &mut self,
        choice: &DisplayChoice,
        options: WindowOptions,
        layer_fullscreen: bool,
        existing_view: Option<(Entity<StatusView>, Option<FocusHandle>)>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<WindowHandle<StatusView>> {
        let away = self.away.is_some();
        let board = self.board.clone();
        let controller = cx.weak_entity();
        let label = choice.label.clone();
        let local_offset = self.settings.local_offset;
        let power = self.power.clone();
        let presence = self.presence.clone();
        let carousel = self.carousel.clone();
        let release_check = self.release_check.clone();
        let can_relaunch =
            !(self.settings.inherited_wayland_socket && cx.compositor_name() == "Wayland");
        let hide_app_icon = carousel.read(cx).state.hide_app_icon;
        let close_controller = controller.clone();
        cx.open_window(options, move |window, cx| {
            if hide_app_icon {
                // The taskbar adds its button after the window shows, so wait one frame.
                window.on_next_frame(|window, cx| set_app_icon_hidden(true, window, cx));
            }
            window.on_window_should_close(cx, move |_, cx| {
                close_controller
                    .update(cx, |app, cx| app.status_window_closing(cx))
                    .ok();
                true
            });
            if let Some((view, focus)) = existing_view {
                view.update(cx, |view, cx| {
                    view.update_display_label(&label, cx);
                    view.reattach_status_window(layer_fullscreen, focus, window, cx);
                });
                return view;
            }
            cx.new(|cx| {
                StatusView::new_status_view(
                    StatusViewSettings {
                        release_check,
                        display_label: label,
                        local_offset,
                        layer_fullscreen,
                        can_relaunch,
                        power,
                        presence,
                        away,
                    },
                    board,
                    carousel,
                    controller,
                    window,
                    cx,
                )
            })
        })
    }

    /// The user closes the status window. With a tray icon, the app keeps running.
    fn status_window_closing(&mut self, cx: &mut Context<Self>) {
        if self.tray.is_none() || self.away.is_some() {
            return;
        }
        self.hidden = true;
        self.window = None;
        // macOS: no Dock icon while the app runs in the menu bar only.
        #[cfg(target_os = "macos")]
        cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
        let _ = cx;
        log::info!("status window closed; running in the tray");
    }

    /// Turns Run in background on or off.
    pub fn set_run_in_background(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            if self.tray_task.is_none() {
                self.start_tray(cx);
            }
            return;
        }
        self.tray_task = None;
        self.tray = None;
        if self.hidden {
            self.show_status_dashboard(cx);
        }
    }

    fn start_tray(&mut self, cx: &mut Context<Self>) {
        let (actions, choices) = async_channel::bounded(8);
        self.tray_task = Some(cx.spawn(async move |app, cx| {
            match start_status_tray(actions).await {
                Ok(tray) => {
                    let stored = app.update(cx, |app, _| app.tray = Some(tray));
                    if stored.is_err() {
                        return;
                    }
                    log::info!("tray icon is running");
                }
                Err(error) => {
                    log::warn!("cannot run in the background: {error:#}");
                    return;
                }
            }
            while let Ok(action) = choices.recv().await {
                if app
                    .update(cx, |app, cx| app.apply_tray_action(action, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn apply_tray_action(&mut self, action: StatusTrayAction, cx: &mut Context<Self>) {
        match action {
            StatusTrayAction::ShowDashboard => self.show_status_dashboard(cx),
            StatusTrayAction::StartAwayScreen => self.start_away_screen(cx),
            StatusTrayAction::Quit => quit_status_display(cx),
        }
    }

    /// Opens the dashboard window again after it closed to the tray.
    fn show_status_dashboard(&mut self, cx: &mut Context<Self>) {
        if self.away.is_some() {
            return;
        }
        if self.hidden {
            self.hidden = false;
            #[cfg(target_os = "macos")]
            if !self.carousel.read(cx).state.hide_app_icon {
                cx.set_activation_policy(gpui::ActivationPolicy::Regular);
            }
        }
        self.reconcile_status_display(cx);
        cx.activate(true);
        if let Some(window) = self.window {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
    }

    /// Shows the dashboard on its display and black windows on the others.
    pub fn start_away_screen(&mut self, cx: &mut Context<Self>) {
        if self.away.is_some() {
            return;
        }
        log::info!("starting the away screen");
        self.away = Some(AwayScreen {
            blank_windows: Vec::new(),
            was_hidden: self.hidden,
            ending: None,
            _focus_watch: cx.spawn(async move |app, cx| {
                let mut watch = AwayFocusWatch::default();
                loop {
                    cx.background_executor().timer(AWAY_FOCUS_POLL).await;
                    let focused = cx.update(|cx| cx.active_window().is_some());
                    if watch.focus_lost(focused, std::time::Instant::now()) {
                        log::info!("the away screen lost the keyboard focus");
                        app.update(cx, |app, cx| app.end_away_screen(cx)).ok();
                        return;
                    }
                }
            }),
        });
        self.power
            .update(cx, |power, cx| power.set_away_screen_hold(true, cx));
        self.schedule_away_windows(cx);
    }

    /// Opens or closes the away windows after the current update.
    ///
    /// The request can come from a status window's own input handler. That
    /// window cannot close while it handles the event, so wait one turn.
    fn schedule_away_windows(&mut self, cx: &mut Context<Self>) {
        self.reconcile_task = Some(cx.spawn(async move |this, cx| {
            this.update(cx, |app, cx| app.apply_away_windows(cx)).ok();
        }));
    }

    fn apply_away_windows(&mut self, cx: &mut Context<Self>) {
        if let Some(away) = &self.away {
            let open_blank_windows = away.blank_windows.is_empty();
            self.reconcile_status_display(cx);
            if open_blank_windows {
                self.open_away_blank_windows(cx);
            }
            return;
        }
        for window in self.closing_windows.drain(..) {
            window
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
        if self.hidden {
            if let Some(window) = self.window.take() {
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            }
            return;
        }
        self.reconcile_status_display(cx);
        // The away window held the keyboard. Ask for focus on the dashboard again.
        if let Some(window) = self.window {
            window
                .update(cx, |_, window, _| window.activate_window())
                .ok();
        }
    }

    fn open_away_blank_windows(&mut self, cx: &mut Context<Self>) {
        let dashboard = self.display.as_ref().map(|choice| choice.id);
        let mut blank_windows = Vec::new();
        for choice in self.status_displays(cx).every_choice() {
            if Some(choice.id) == dashboard {
                continue;
            }
            let controller = cx.weak_entity();
            let open = |options, cx: &mut Context<Self>| {
                let controller = controller.clone();
                cx.open_window(options, move |window, cx| {
                    cx.new(|cx| AwayBlankView::new_away_blank_view(controller, window, cx))
                })
            };
            let window = match open(away_window_options(&choice, choice.layer_shell), cx) {
                Err(error) if choice.layer_shell => {
                    log::debug!("overlay layer refused: {error:#}");
                    open(away_window_options(&choice, false), cx)
                }
                result => result,
            };
            match window {
                Ok(window) => blank_windows.push(window),
                Err(error) => log::warn!("could not black out {}: {error:#}", choice.label),
            }
        }
        log::info!("away screen covers {} other displays", blank_windows.len());
        if let Some(away) = &mut self.away {
            away.blank_windows = blank_windows;
        }
    }

    /// Ends the away screen. With Lock when I return, the session locks first.
    pub fn end_away_screen(&mut self, cx: &mut Context<Self>) {
        let lock = self.carousel.read(cx).state.lock_on_return;
        let Some(away) = &mut self.away else {
            return;
        };
        if away.ending.is_some() {
            return;
        }
        if !lock {
            self.finish_away_screen(cx);
            return;
        }
        log::info!("locking the session before the away screen closes");
        let request = cx.background_spawn(lock_status_session(cx.background_executor().clone()));
        away.ending = Some(cx.spawn(async move |app, cx| {
            if let Err(error) = request.await {
                log::warn!("could not lock the session: {error:#}");
            }
            app.update(cx, |app, cx| app.finish_away_screen(cx)).ok();
        }));
    }

    fn finish_away_screen(&mut self, cx: &mut Context<Self>) {
        let Some(away) = self.away.take() else {
            return;
        };
        log::info!("the away screen ended");
        self.closing_windows
            .extend(away.blank_windows.into_iter().map(AnyWindowHandle::from));
        self.power
            .update(cx, |power, cx| power.set_away_screen_hold(false, cx));
        self.presence
            .update(cx, |presence, _| presence.restart_presence_absence());
        self.hidden = away.was_hidden && self.tray.is_some();
        self.schedule_away_windows(cx);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn away_focus_watch_waits_for_focus_and_ignores_short_gaps() {
        let start = Instant::now();
        let mut watch = AwayFocusWatch::default();
        // No focus yet, as on macOS: never ends the away screen.
        assert!(!watch.focus_lost(false, start));
        assert!(!watch.focus_lost(false, start + Duration::from_secs(5)));
        assert!(!watch.focus_lost(true, start + Duration::from_secs(6)));
        // Focus moves between away windows: a short gap does not count.
        let gap = start + Duration::from_secs(7);
        assert!(!watch.focus_lost(false, gap));
        assert!(!watch.focus_lost(true, gap + Duration::from_millis(250)));
        // Another app keeps the focus.
        let lost = start + Duration::from_secs(8);
        assert!(!watch.focus_lost(false, lost));
        assert!(watch.focus_lost(false, lost + AWAY_FOCUS_LOSS));
    }
}
