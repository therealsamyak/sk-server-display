//! Opens the status window on the chosen display, and again when the displays
//! or the fullscreen choice change.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, DisplayEvent, Subscription, TitlebarOptions, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, size,
};

use super::StatusDisplayApp;
use crate::{
    dashboard::view::StatusView,
    platform::{
        CAN_HIDE_APP_ICON, DisplayChoice, StatusDisplays, send_touch_pans_as_drags,
        set_app_icon_hidden, toggle_window_fullscreen,
    },
};

/// Wait time after a display event before the window moves. Windows and
/// macOS report one monitor change as several events.
const DISPLAY_CHANGE_SETTLE_DELAY: Duration = Duration::from_millis(750);

impl StatusDisplayApp {
    pub(super) fn observe_display_changes(cx: &mut Context<Self>) -> Subscription {
        let app = cx.weak_entity();
        cx.observe_displays(move |event, cx| {
            log::info!("display event: {event:?}");
            let updated = app.update(cx, |app, cx| {
                // A new display can get the same ID.
                if let DisplayEvent::Removed(id) = event {
                    app.display.take_if(|display| display.id == id);
                }
                app.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
            });
            if let Err(error) = updated {
                log::debug!("status display closed: {error:#}");
            }
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn observe_wayland_layout(
        settings: super::StatusWindowSettings,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        use crate::platform::wayland::WaylandOutputWatch;
        use gpui::{AppContext as _, Task};

        if settings.inherited_wayland_socket || cx.compositor_name() != "Wayland" {
            return Task::ready(());
        }
        let connect = cx.background_spawn(async { WaylandOutputWatch::start() });
        cx.spawn(async move |app, cx| {
            let initial_layout = async {
                let watch = connect.await?;
                let layout = watch.layouts.recv().await?;
                Ok::<_, anyhow::Error>((watch, layout))
            };
            let timeout = async {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                anyhow::bail!("Timed out waiting for the Wayland output layout.");
            };
            let (watch, layout) = match futures_lite::future::race(initial_layout, timeout).await {
                Ok(initial) => initial,
                Err(error) => {
                    log::debug!("Cannot watch the Wayland displays: {error:#}");
                    return;
                }
            };
            if app
                .update(cx, |app, cx| app.apply_wayland_layout(layout, cx))
                .is_err()
            {
                return;
            }
            while let Ok(layout) = watch.layouts.recv().await {
                let applied = app.update(cx, |app, cx| app.apply_wayland_layout(layout, cx));
                if applied.is_err() {
                    return;
                }
            }
        })
    }

    #[cfg(target_os = "linux")]
    fn apply_wayland_layout(
        &mut self,
        layout: crate::platform::wayland::WaylandOutputLayout,
        cx: &mut Context<Self>,
    ) {
        if self.wayland_layout.as_ref() == Some(&layout) {
            return;
        }
        if self.wayland_layout.replace(layout).is_some() {
            self.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
        } else {
            // The first window can wait for its fullscreen configuration, so
            // keep the requested choice and do not wait.
            self.reconcile_task = gpui::Task::ready(());
            self.reconcile_status_display(cx);
        }
    }

    fn choose_display(&self, cx: &App) -> Option<DisplayChoice> {
        self.status_displays(cx).choose(self.selector, cx)
    }

    #[cfg_attr(
        not(target_os = "linux"),
        expect(clippy::unused_self, reason = "Linux reads the app's Wayland layout")
    )]
    fn status_displays(&self, cx: &App) -> StatusDisplays {
        StatusDisplays::read(
            cx,
            #[cfg(target_os = "linux")]
            self.wayland_layout.as_ref(),
        )
    }

    /// Moves the status window to the next display in left-to-right order.
    /// With one display, this does nothing.
    pub(in crate::dashboard) fn cycle_status_display(&mut self, cx: &mut Context<Self>) {
        let current = self.display.as_ref().map(|display| display.id);
        if let Some(next) = self.status_displays(cx).next_display(current) {
            self.selector = next;
            self.schedule_display_reconcile(Duration::ZERO, cx);
        }
    }

    pub(super) fn schedule_display_reconcile(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.reconcile_task = cx.spawn(async move |app, cx| {
            cx.background_executor().timer(delay).await;
            let updated = app.update(cx, |app, cx| {
                // The system can end fullscreen without this app.
                if let Some(fullscreen) = app.window_is_fullscreen(cx) {
                    app.fullscreen = fullscreen;
                }
                app.reconcile_status_display(cx);
            });
            if let Err(error) = updated {
                log::debug!("status display closed: {error:#}");
            }
        });
    }

    fn window_is_fullscreen(&self, cx: &mut Context<Self>) -> Option<bool> {
        self.update_window(cx, |view, window, _| view.is_fullscreen(window))
    }

    /// A compositor closes a fullscreen surface when its display disconnects.
    pub(crate) fn status_window_closed(&mut self, cx: &mut Context<Self>) {
        self.window = None;
        if self.view.read(cx).layer_fullscreen {
            self.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
        } else {
            self.quit(cx);
        }
    }

    /// Opens the status window again if its display or its kind changed.
    pub(super) fn reconcile_status_display(&mut self, cx: &mut Context<Self>) {
        if self.window.is_none()
            && let Some(closed) = &self.display
            && cx
                .displays()
                .iter()
                .any(|display| display.id() == closed.id)
        {
            // The surface closed while its display remained connected.
            self.quit(cx);
            return;
        }
        let Some(choice) = self.choose_display(cx) else {
            log::warn!("no display available for the status window");
            return;
        };
        let layer = self.fullscreen && choice.layer_shell;
        let same_window = self.view.read(cx).layer_fullscreen == layer
            && self
                .display
                .as_ref()
                .is_some_and(|display| display.id == choice.id);
        let kept = same_window
            && self
                .update_window(cx, |view, window, cx| {
                    let size = choice.bounds.size;
                    if size != window.viewport_size() {
                        if layer {
                            window.resize(size);
                        } else if window.is_simple_fullscreen() {
                            // A covering window keeps its size, so cover the display again.
                            window.toggle_simple_fullscreen();
                            window.toggle_simple_fullscreen();
                        }
                    }
                    view.show_display_label(&choice, cx);
                })
                .is_some();
        if kept {
            self.display = Some(choice);
        } else {
            self.open_status_window(choice, cx);
        }
    }

    pub(in crate::dashboard) fn set_fullscreen(
        &mut self,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) {
        if self.window_is_fullscreen(cx) == Some(fullscreen) {
            return;
        }
        self.fullscreen = fullscreen;
        // A layer-shell surface cannot become a normal window, and a Wayland
        // window cannot choose its fullscreen display. Both need a new window.
        if let Some(choice) = self.choose_display(cx).filter(|choice| choice.layer_shell) {
            self.open_status_window(choice, cx);
            return;
        }
        let icon_hidden = self.parts.carousel.read(cx).config.window.hide_app_icon;
        self.update_window(cx, |_, window, cx| {
            toggle_window_fullscreen(icon_hidden, window);
            cx.notify();
        });
    }

    /// Replaces the view and its window, with the display and the fullscreen
    /// choice of the configuration. Keeps both if no window opens.
    pub(super) fn reload_view(&mut self, cx: &mut Context<Self>) {
        let config = &self.parts.carousel.read(cx).config;
        (self.selector, self.fullscreen) = self.settings.window_place(config);
        let view = Self::new_view(&self.parts, cx);
        let old = std::mem::replace(&mut self.view, view);
        let choice = self.choose_display(cx);
        if !choice.is_some_and(|choice| self.open_status_window(choice, cx)) {
            self.view = old;
            self.show_reload_error("Could not open the replacement dashboard.".into(), cx);
        }
    }

    /// Moves the view to a new window on `choice` and closes the old window.
    /// Returns `false` if no window opened. The old one then stays.
    fn open_status_window(&mut self, choice: DisplayChoice, cx: &mut Context<Self>) -> bool {
        log::info!("opening status window on {}", choice.label);
        let layer = self.fullscreen && choice.layer_shell;
        let mut opened = self.open_window(&choice, layer, cx);
        if layer && let Err(error) = &opened {
            log::warn!("cannot open a layer-shell status window, using xdg fullscreen: {error:#}");
            opened = self.open_window(&choice, false, cx);
        }
        let window = match opened {
            Ok(window) => window,
            Err(error) => {
                log::error!("failed to open status window: {error:#}");
                return false;
            }
        };
        self.display = Some(choice);
        if let Some(old) = self.window.replace(window)
            && let Err(error) = old.update(cx, |_, window, _| window.remove_window())
        {
            log::debug!("the old status window is closed: {error:#}");
        }
        #[cfg(target_os = "linux")]
        self.start_touch_input(window.into(), cx);
        true
    }

    /// Opens a window for the view. On Wayland, `layer` gives a layer-shell
    /// surface on the output of `choice`: a normal window cannot ask for
    /// fullscreen on one output in GPUI, so the compositor would choose it.
    fn open_window(
        &self,
        choice: &DisplayChoice,
        layer: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<WindowHandle<StatusView>> {
        let screen = choice.bounds.size;
        let windowed = size(screen.width * 0.8, screen.height * 0.8);
        let windowed = Bounds::centered(Some(choice.id), windowed, cx);
        let hide_app_icon =
            CAN_HIDE_APP_ICON && self.parts.carousel.read(cx).config.window.hide_app_icon;
        let window_bounds = if layer {
            WindowBounds::Windowed(Bounds::new(Default::default(), screen))
        } else if self.fullscreen && !(cfg!(target_os = "macos") && hide_app_icon) {
            WindowBounds::Fullscreen(windowed)
        } else {
            WindowBounds::Windowed(windowed)
        };
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            kind: window_kind(layer),
            display_id: Some(choice.id),
            titlebar: Some(TitlebarOptions {
                title: Some("Server status display".into()),
                ..Default::default()
            }),
            app_id: Some("server-status-display".into()),
            ..Default::default()
        };
        let view = self.view.clone();
        // A new view after Reload does not have the focused part of the old one.
        let focus = self
            .update_window(cx, |_, window, cx| {
                (cx.entity() == view).then(|| window.focused(cx)).flatten()
            })
            .flatten();
        let fullscreen = self.fullscreen;
        cx.open_window(options, move |window, cx| {
            send_touch_pans_as_drags(window);
            if hide_app_icon {
                // The taskbar adds its button after the window shows, so wait one frame.
                window.on_next_frame(move |window, cx| {
                    set_app_icon_hidden(true, fullscreen, window, cx);
                });
            }
            view.update(cx, |view, cx| {
                view.layer_fullscreen = layer;
                view.show_display_label(choice, cx);
                view.attach_window(focus.as_ref(), window, cx);
            });
            view
        })
    }
}

#[cfg(target_os = "linux")]
fn window_kind(layer: bool) -> WindowKind {
    use gpui::{
        layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
        px,
    };

    if !layer {
        return WindowKind::Normal;
    }
    WindowKind::LayerShell(LayerShellOptions {
        namespace: "server-status-display".into(),
        // Stay in front of every other window on the dashboard's display.
        layer: Layer::Overlay,
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        // Cover the exclusive zones of panels too.
        exclusive_zone: Some(px(-1.)),
        keyboard_interactivity: KeyboardInteractivity::OnDemand,
        ..Default::default()
    })
}

#[cfg(not(target_os = "linux"))]
fn window_kind(_: bool) -> WindowKind {
    WindowKind::Normal
}
