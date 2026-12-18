#[cfg(target_os = "linux")]
use gpui::Task;
use gpui::{App, Context, DisplayEvent, Subscription};
use std::time::Duration;

use super::StatusDisplayApp;
#[cfg(target_os = "linux")]
use super::StatusWindowSettings;
use crate::dashboard::quit_status_display;
use crate::platform::StatusDisplays;
#[cfg(target_os = "linux")]
use crate::platform::status_wayland::{WaylandOutputLayout, WaylandOutputWatch};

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

    pub(super) fn status_displays(&self, cx: &App) -> StatusDisplays {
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

    /// Opens or reopens the status window when the chosen display changed.
    pub(super) fn reconcile_status_display(&mut self, cx: &mut Context<Self>) {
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
}
