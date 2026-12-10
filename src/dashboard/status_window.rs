//! Status window controller: opens the status window on the chosen display
//! and reopens it when monitors change.

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Bounds, Context, DisplayEvent, Entity, EntityId, FocusHandle, Pixels,
    Size, Subscription, Task, TitlebarOptions, WeakEntity, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, size,
};
#[cfg(target_os = "linux")]
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    px,
};
use time::UtcOffset;

use super::quit_status_display;

#[cfg(target_os = "linux")]
use crate::platform::status_wayland::{WaylandOutputLayout, WaylandOutputWatch};
use crate::platform::{DisplaySelector, StatusPower, StatusPresence, set_app_icon_hidden};

use crate::{
    dashboard::{
        status_release_check::StatusReleaseCheck,
        status_view::{StatusView, StatusViewSettings},
    },
    metrics::{StatusBoard, StatusConfig, StatusConfigFile},
    platform::{DisplayChoice, StatusDisplays},
    wallpaper::{StatusCarousel, StatusPicker, find_style_wallpapers},
};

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
            let presence = cx.new(|cx| {
                StatusPresence::new_status_presence(presence_settings, power.clone(), cx)
            });
            StatusPowerControls { power, presence }
        });
        cx.set_global(super::StatusExitPresence(presence.downgrade()));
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
                        app.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
                    })
                    .ok();
                }
            });
            #[cfg(target_os = "linux")]
            let (wayland_layout, wayland_output_task) = Self::observe_wayland_layout(&settings, cx);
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

    /// Recover a compositor-closed fullscreen surface after its monitor disconnects.
    pub(crate) fn handle_status_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.layer_fullscreen {
            self.window = None;
            self.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
        } else {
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
        if self.wallpaper_browse_task.is_some() {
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
        {
            if self.layer_fullscreen && choice.layer_shell && current.id == choice.id {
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

        if let Some(old) = self.window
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
        match self.open_status_window_kind(&choice, fullscreen, layer_size, Some((view, focus)), cx)
        {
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
    fn open_status_window(&mut self, choice: &DisplayChoice, cx: &mut Context<Self>) -> bool {
        if self.fullscreen && choice.layer_shell {
            match self.open_status_window_kind(choice, true, Some(choice.bounds.size), None, cx) {
                Ok(window) => {
                    self.window = Some(window);
                    self.layer_fullscreen = true;
                    return true;
                }
                Err(error) => log::warn!(
                    "cannot open a layer-shell status window, using xdg fullscreen: {error:#}"
                ),
            }
        }
        match self.open_status_window_kind(choice, self.fullscreen, None, None, cx) {
            Ok(window) => {
                self.window = Some(window);
                self.layer_fullscreen = false;
                true
            }
            Err(error) => {
                log::error!("failed to open status window: {error:#}");
                false
            }
        }
    }

    fn open_status_window_kind(
        &mut self,
        choice: &DisplayChoice,
        fullscreen: bool,
        layer_size: Option<Size<Pixels>>,
        existing_view: Option<(Entity<StatusView>, Option<FocusHandle>)>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<WindowHandle<StatusView>> {
        let windowed = Bounds::centered(
            Some(choice.id),
            size(
                choice.bounds.size.width * 0.8,
                choice.bounds.size.height * 0.8,
            ),
            cx,
        );
        let layer_fullscreen = layer_size.is_some();
        let window_bounds = if let Some(size) = layer_size {
            WindowBounds::Windowed(Bounds::new(Default::default(), size))
        } else if fullscreen {
            WindowBounds::Fullscreen(windowed)
        } else {
            WindowBounds::Windowed(windowed)
        };
        #[cfg(target_os = "linux")]
        let kind = if layer_fullscreen {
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
        let options = WindowOptions {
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
        };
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
        cx.open_window(options, move |window, cx| {
            if hide_app_icon {
                // The taskbar adds its button after the window shows, so wait one frame.
                window.on_next_frame(|window, cx| set_app_icon_hidden(true, window, cx));
            }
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
}
