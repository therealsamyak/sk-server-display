use gpui::{
    AppContext as _, Bounds, Context, Entity, FocusHandle, TitlebarOptions, WindowBounds,
    WindowHandle, WindowKind, WindowOptions, size,
};
#[cfg(target_os = "linux")]
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions},
    px,
};

use super::StatusDisplayApp;
use crate::dashboard::view::{StatusView, StatusViewSettings};
use crate::platform::{
    CAN_HIDE_APP_ICON, DisplayChoice, send_touch_pans_as_drags, set_app_icon_hidden,
};

impl StatusDisplayApp {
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
        match self.open_status_window_kind(&choice, fullscreen, fullscreen, Some((view, focus)), cx)
        {
            Ok(window) => {
                self.window = Some(window);
                self.display = Some(choice);
                self.fullscreen = fullscreen;
                self.layer_fullscreen = fullscreen;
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
    pub(super) fn open_status_window(
        &mut self,
        choice: &DisplayChoice,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.fullscreen && choice.layer_shell {
            match self.open_status_window_kind(choice, true, true, None, cx) {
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
        match self.open_status_window_kind(choice, self.fullscreen, false, None, cx) {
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
        layer_fullscreen: bool,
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
        let hide_app_icon = CAN_HIDE_APP_ICON && self.carousel.read(cx).config.window.hide_app_icon;
        let window_bounds = if layer_fullscreen {
            WindowBounds::Windowed(Bounds::new(Default::default(), choice.bounds.size))
        } else if fullscreen && !(cfg!(target_os = "macos") && hide_app_icon) {
            WindowBounds::Fullscreen(windowed)
        } else {
            WindowBounds::Windowed(windowed)
        };
        #[cfg(target_os = "linux")]
        let kind = if layer_fullscreen {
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
        let display_count = choice.display_count;
        let power = self.power.clone();
        let presence = self.presence.clone();
        let carousel = self.carousel.clone();
        let release_check = self.release_check.clone();
        let system_update_check = self.system_update_check.clone();
        let can_relaunch =
            !(self.settings.inherited_wayland_socket && cx.compositor_name() == "Wayland");
        let window = cx.open_window(options, move |window, cx| {
            send_touch_pans_as_drags(window);
            if hide_app_icon {
                // The taskbar adds its button after the window shows, so wait one frame.
                window.on_next_frame(move |window, cx| {
                    set_app_icon_hidden(true, fullscreen, window, cx);
                });
            }
            if let Some((view, focus)) = existing_view {
                view.update(cx, |view, cx| {
                    view.update_display_label(&label, display_count, cx);
                    view.reattach_status_window(layer_fullscreen, focus, window, cx);
                });
                return view;
            }
            cx.new(|cx| {
                StatusView::new(
                    StatusViewSettings {
                        release_check,
                        system_update_check,
                        display_label: label,
                        display_count,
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
        })?;
        #[cfg(target_os = "linux")]
        self.start_touch_input(window.into(), cx);
        Ok(window)
    }
}
