use gpui::{App, Context, DisplayEvent, Subscription};
#[cfg(target_os = "linux")]
use gpui::{AppContext as _, Task};
use std::time::Duration;

use super::StatusDisplayApp;
#[cfg(target_os = "linux")]
use super::StatusWindowSettings;
use crate::dashboard::quit_status_display;
use crate::platform::StatusDisplays;
#[cfg(target_os = "linux")]
use crate::platform::wayland::{WaylandOutputLayout, WaylandOutputWatch, wayland_socket_path};

/// Wait time after a display event before the window moves. Windows and
/// macOS report one monitor change as several events.
const DISPLAY_CHANGE_SETTLE_DELAY: Duration = Duration::from_millis(750);

impl StatusDisplayApp {
    pub(super) fn observe_display_changes(cx: &mut Context<Self>) -> Subscription {
        let this = cx.weak_entity();
        cx.observe_displays(move |event, cx| {
            log::info!("display event: {event:?}");
            if matches!(
                event,
                DisplayEvent::Added(_) | DisplayEvent::Removed(_) | DisplayEvent::Changed { .. }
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
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn observe_wayland_layout(
        settings: &StatusWindowSettings,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        if settings.inherited_wayland_socket || cx.compositor_name() != "Wayland" {
            return None;
        }
        let socket_path = match wayland_socket_path(cx) {
            Ok(path) => path,
            Err(error) => {
                log::debug!("cannot resolve the Wayland socket path: {error:#}");
                return None;
            }
        };
        let connect = cx.background_spawn(WaylandOutputWatch::connect_socket(socket_path));
        Some(cx.spawn(async move |app, cx| {
            let mut watch = match connect.await {
                Ok(watch) => watch,
                Err(error) => {
                    log::debug!("cannot monitor the Wayland display layout: {error:#}");
                    return;
                }
            };
            let initial_layout = watch.layout();
            if app
                .update(cx, |app, cx| {
                    app.apply_wayland_layout(initial_layout, cx);
                })
                .is_err()
            {
                return;
            }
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
                        app.apply_wayland_layout(layout, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        }))
    }

    #[cfg(target_os = "linux")]
    fn apply_wayland_layout(&mut self, layout: WaylandOutputLayout, cx: &mut Context<Self>) {
        let first_layout = self.wayland_layout.is_none();
        if self.wayland_layout.as_ref() == Some(&layout) {
            return;
        }
        self.wayland_layout = Some(layout);
        if first_layout {
            // Reconcile immediately on the first layout so startup enters
            // layer-shell fullscreen or moves to the right monitor without the
            // hotplug settle delay. The initial xdg toplevel may not have been
            // configured fullscreen yet, so keep the requested fullscreen flag.
            self.reconcile_task = None;
            self.reconcile_status_display_with_fullscreen(false, cx);
        } else {
            self.schedule_display_reconcile(DISPLAY_CHANGE_SETTLE_DELAY, cx);
        }
    }

    pub(super) fn status_displays(&self, cx: &App) -> StatusDisplays {
        StatusDisplays::read(
            cx,
            #[cfg(target_os = "linux")]
            self.wayland_layout.as_ref(),
        )
    }

    /// Moves the status window to the next display in left-to-right order.
    /// With one display, this does nothing.
    pub fn cycle_status_display(&mut self, cx: &mut Context<Self>) {
        let displays = self.status_displays(cx);
        let Some(next) = displays.next_display(self.display.as_ref().map(|choice| choice.id))
        else {
            return;
        };
        self.selector = next;
        self.schedule_display_reconcile(Duration::ZERO, cx);
    }

    pub(super) fn schedule_display_reconcile(&mut self, delay: Duration, cx: &mut Context<Self>) {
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

    /// Records a fullscreen toggle made on a normal (non-layer-shell) window.
    pub(crate) fn set_fullscreen(&mut self, fullscreen: bool) {
        self.fullscreen = fullscreen;
    }

    /// Opens or reopens the status window when the chosen display changed.
    pub(super) fn reconcile_status_display(&mut self, cx: &mut Context<Self>) {
        self.reconcile_status_display_with_fullscreen(true, cx);
    }

    fn reconcile_status_display_with_fullscreen(
        &mut self,
        sync_fullscreen: bool,
        cx: &mut Context<Self>,
    ) {
        if self.wallpaper_browse_pending() {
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
        let effective_fullscreen = if sync_fullscreen {
            self.window
                .and_then(|old| {
                    old.update(cx, |view, window, _| view.status_is_fullscreen(window))
                        .ok()
                })
                .unwrap_or(self.fullscreen)
        } else {
            self.fullscreen
        };
        let wants_layer_fullscreen = effective_fullscreen && choice.layer_shell;
        if let Some(current) = &self.display
            && let Some(window) = self.window
            && current.id == choice.id
            && self.layer_fullscreen == wants_layer_fullscreen
        {
            let size = choice.bounds.size;
            if window
                .update(cx, |view, window, cx| {
                    if self.layer_fullscreen && size != window.viewport_size() {
                        window.resize(size);
                    }
                    if window.is_simple_fullscreen() && size != window.viewport_size() {
                        // A covering window keeps its size, so cover the display again.
                        window.toggle_simple_fullscreen();
                        window.toggle_simple_fullscreen();
                    }
                    view.update_display_label(&choice.label, choice.display_count, cx);
                })
                .is_ok()
            {
                self.fullscreen = effective_fullscreen;
                self.display = Some(choice);
                return;
            }
        }
        log::info!("opening status window on {}", choice.label);

        self.fullscreen = effective_fullscreen;
        let old = self.window;
        if self.open_status_window(&choice, cx) {
            self.display = Some(choice);
            if let Some(old) = old {
                old.update(cx, |_, window, _| window.remove_window()).ok();
            }
        }
    }
}
