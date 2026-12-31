use super::{ExitFullscreen, StatusView, ToggleFullscreen};
use crate::platform::{toggle_window_fullscreen, window_is_fullscreen};
use crate::wallpaper::StatusPicker;
use gpui::{App, Context, EntityId, WeakEntity, Window};

impl StatusView {
    /// Whether the status window covers its display, as a fullscreen
    /// window or as a layer-shell surface.
    pub(crate) fn status_is_fullscreen(&self, window: &Window) -> bool {
        self.settings.layer_fullscreen || window_is_fullscreen(window)
    }

    pub(super) fn wallpaper_browse_pending(&self, cx: &App) -> bool {
        self.controller
            .read_with(cx, |controller, _| controller.wallpaper_browse_pending())
            .unwrap_or(false)
    }

    pub(in crate::dashboard) fn toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wallpaper_browse_pending(cx) {
            return;
        }
        // A layer-shell surface cannot become a normal window, and a Wayland
        // toplevel cannot choose its fullscreen output. The app opens a new
        // status window in place of this one on the chosen display.
        let reopen = self.settings.layer_fullscreen
            || (!window.is_fullscreen() && cx.compositor_name() == "Wayland");
        if !reopen {
            let next = !self.status_is_fullscreen(window);
            let icon_hidden = self.carousel.read(cx).config.window.hide_app_icon;
            toggle_window_fullscreen(icon_hidden, window);
            let _ = self
                .controller
                .update(cx, |app, _| app.set_fullscreen(next));
            cx.notify();
            return;
        }
        self.replace_wayland_window(!self.status_is_fullscreen(window), None, window, cx);
    }

    pub(super) fn replace_wayland_window(
        &self,
        fullscreen: bool,
        browse: Option<(WeakEntity<StatusPicker>, EntityId)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let controller = self.controller.clone();
        let view = cx.entity();
        let focus = window.focused(cx);
        window.defer(cx, move |window, cx| {
            match controller.update(cx, |controller, cx| {
                controller.reopen_status_window(fullscreen, view, focus, cx)
            }) {
                Ok(true) => {
                    window.remove_window();
                    if let Some((picker, form)) = browse {
                        // Start the portal after GPUI drops the old layer surface.
                        cx.defer(move |cx| {
                            if let Err(error) = controller
                                .update(cx, |app, cx| app.browse_wallpaper_file(picker, form, cx))
                            {
                                log::debug!("cannot start the wallpaper chooser: {error:#}");
                            }
                        });
                    }
                }
                Ok(false) if fullscreen => {
                    window.toggle_fullscreen();
                    let _ = controller.update(cx, |app, _| app.set_fullscreen(true));
                }
                Ok(false) => {
                    if let Some((picker, _)) = browse {
                        let _ = picker.update(cx, |picker, cx| {
                            picker.set_save_error(
                                Some(
                                    "Could not open the file chooser. Enter the image path.".into(),
                                ),
                                cx,
                            )
                        });
                    }
                }
                Err(error) => log::debug!("status display closed: {error:#}"),
            }
        });
    }

    pub(super) fn exit_fullscreen(
        &mut self,
        _: &ExitFullscreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.update_dialog.is_some() {
            self.close_update_dialog(cx);
        } else if self.preview.is_some() {
            self.cancel_preview(window, cx);
        } else if self.picker.is_some() {
            self.close_picker(window, cx);
        } else if self.btop.take().is_some() {
            cx.notify();
        } else if !self.details.is_empty() {
            self.details.collapse_all_feed_cards();
            cx.notify();
        } else if self.status_is_fullscreen(window) {
            self.toggle_fullscreen(&ToggleFullscreen, window, cx);
        }
    }
}
