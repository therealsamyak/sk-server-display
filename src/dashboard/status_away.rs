//! Away screen: the dashboard covers its display, and black windows cover
//! every other display, until the user returns.
//!
//! Wayland compositors with the layer-shell protocol, such as KWin, put the
//! away windows above panels and other windows, and keep keyboard input in
//! them. X11 and GNOME use a fullscreen window instead. Windows and macOS
//! use a borderless always-on-top window.
//!
//! The away screen is not a lock: the desktop stays unlocked behind it. With
//! Lock when I return, the app asks for the system lock screen before it
//! closes the away screen. See `platform::status_lock`.

use std::time::{Duration, Instant};

use gpui::{
    App, Context, IntoElement, MouseMoveEvent, Pixels, Point, Render, WeakEntity, Window,
    WindowBounds, WindowKind, WindowOptions, div, prelude::*, rgb,
};

use super::status_window::StatusDisplayApp;
use crate::platform::DisplayChoice;

/// Input in the first moment after the away screen opens does not end it.
/// The click or key press that started it can still arrive.
const AWAY_INPUT_GRACE: Duration = Duration::from_secs(1);
/// The pointer must move this far to end the away screen, so a jittery
/// mouse does not end it.
const AWAY_POINTER_DISTANCE: f32 = 16.;

/// Decides which input ends the away screen.
#[derive(Clone, Copy, Debug)]
pub(super) struct AwayInputGuard {
    opened: Instant,
    first_pointer: Option<Point<Pixels>>,
}

impl AwayInputGuard {
    /// Starts the grace period now.
    pub(super) fn new_away_input_guard(now: Instant) -> Self {
        Self {
            opened: now,
            first_pointer: None,
        }
    }

    /// A key press or click ends the away screen after the grace period.
    pub(super) fn input_ends_away(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.opened) >= AWAY_INPUT_GRACE
    }

    /// Pointer motion ends the away screen after the grace period, once the
    /// pointer moved far from where the away screen first saw it.
    pub(super) fn pointer_ends_away(&mut self, position: Point<Pixels>, now: Instant) -> bool {
        let Some(first) = self.first_pointer else {
            self.first_pointer = Some(position);
            return false;
        };
        let dx = f32::from(position.x - first.x);
        let dy = f32::from(position.y - first.y);
        self.input_ends_away(now) && dx.hypot(dy) >= AWAY_POINTER_DISTANCE
    }
}

/// Namespace of the layer-shell surfaces, for compositor window rules.
const AWAY_LAYER_NAMESPACE: &str = "server-status-display-away";

/// Window options for an away window that covers `choice`.
///
/// `layer_shell` selects the Wayland overlay layer. Pass `false` after the
/// compositor refused it.
pub(super) fn away_window_options(choice: &DisplayChoice, layer_shell: bool) -> WindowOptions {
    let bounds = choice.bounds;
    let base = WindowOptions {
        display_id: Some(choice.id),
        titlebar: None,
        focus: true,
        show: true,
        app_id: Some("server-status-display".into()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if layer_shell {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        // A layer surface takes its output from `display_id`. Its origin is
        // relative to that output.
        return WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(gpui::Bounds::new(
                Default::default(),
                bounds.size,
            ))),
            kind: WindowKind::LayerShell(LayerShellOptions {
                namespace: AWAY_LAYER_NAMESPACE.into(),
                layer: Layer::Overlay,
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                exclusive_zone: None,
                exclusive_edge: None,
                margin: None,
                keyboard_interactivity: KeyboardInteractivity::Exclusive,
            }),
            ..base
        };
    }
    #[cfg(target_os = "linux")]
    {
        let _ = layer_shell;
        WindowOptions {
            window_bounds: Some(WindowBounds::Fullscreen(bounds)),
            ..base
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (layer_shell, AWAY_LAYER_NAMESPACE);
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind: WindowKind::PopUp,
            ..base
        }
    }
}

/// Black away window for a display without the dashboard.
pub(super) struct AwayBlankView {
    controller: WeakEntity<StatusDisplayApp>,
    guard: AwayInputGuard,
    focus: gpui::FocusHandle,
}

impl AwayBlankView {
    /// Creates a black away window view that ends the away screen on input.
    pub(super) fn new_away_blank_view(
        controller: WeakEntity<StatusDisplayApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            controller,
            guard: AwayInputGuard::new_away_input_guard(Instant::now()),
            focus,
        }
    }

    fn end_away(&self, cx: &mut App) {
        end_away_screen_from(&self.controller, cx);
    }
}

/// Asks the status display to end the away screen.
pub(super) fn end_away_screen_from(controller: &WeakEntity<StatusDisplayApp>, cx: &mut App) {
    if let Err(error) = controller.update(cx, |app, cx| app.end_away_screen(cx)) {
        log::debug!("status display closed during the away screen: {error:#}");
    }
}

impl Render for AwayBlankView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("away-blank")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(0x000000))
            .capture_key_down(cx.listener(|view, _, _, cx| {
                if view.guard.input_ends_away(Instant::now()) {
                    view.end_away(cx);
                }
            }))
            .on_any_mouse_down(cx.listener(|view, _, _, cx| {
                if view.guard.input_ends_away(Instant::now()) {
                    view.end_away(cx);
                }
            }))
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if view.guard.pointer_ends_away(event.position, Instant::now()) {
                    view.end_away(cx);
                }
            }))
    }
}

/// Pointer position for tests.
#[cfg(test)]
fn away_test_point(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(gpui::px(x), gpui::px(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_ends_the_away_screen_only_after_the_grace_period() {
        let opened = Instant::now();
        let guard = AwayInputGuard::new_away_input_guard(opened);
        assert!(!guard.input_ends_away(opened + Duration::from_millis(500)));
        assert!(guard.input_ends_away(opened + AWAY_INPUT_GRACE));
    }

    #[test]
    fn small_or_early_pointer_motion_keeps_the_away_screen() {
        let opened = Instant::now();
        let later = opened + Duration::from_secs(2);
        let mut guard = AwayInputGuard::new_away_input_guard(opened);
        // The first report only records where the pointer is.
        assert!(!guard.pointer_ends_away(away_test_point(100., 100.), opened));
        // A large move inside the grace period does not count.
        assert!(!guard.pointer_ends_away(away_test_point(300., 100.), opened));
        assert!(!guard.pointer_ends_away(away_test_point(110., 105.), later));
        assert!(guard.pointer_ends_away(away_test_point(100., 120.), later));
    }
}
