//! Top controls and their shared pointer proximity area.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Context, Div, HoverListenerMode, Pixels, Stateful, TextRun, Window, deferred, div,
    font, point, prelude::*, px, relative,
};

use super::{
    IdlePowerState, NextStatusDisplay, QuitStatusDisplay, RefreshStatus, StatusView,
    layout::{
        CONTROL_HORIZONTAL_PADDING, CONTROL_TEXT_SIZE, SCREEN_PADDING, StatusControls,
        TOOLBAR_CONTROL_GAP, control_button_height,
    },
};
use crate::{
    dashboard::{
        elements::centered_row,
        t3_code::{T3CodeFiles, T3CodeSession, T3CodeWindowEvent, T3CodeWindowView},
        theme::{Scale, StatusTheme},
    },
    fonts::STATUS_MONO_FONT_FAMILY,
};

const TOOLBAR_HOVER_MARGIN: f32 = 12.;
const DISPLAY_SELECTOR_PADDING: f32 = 8.;
const REFRESH_LABEL: &str = "Refresh";
const RELOAD_LABEL: &str = "Reload";
const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const UPDATE_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ↑");
const QUIT_LABEL: &str = "Quit";
const SETTINGS_LABEL: &str = "Settings";
const T3_CODE_LABEL: &str = "T3 Code";
const SYSTEM_UPDATE_LABEL: &str = "System update";

/// Every label of the toolbar buttons that can show at any time. All buttons are as
/// wide as the widest one, so a change of these labels never shifts the toolbar. A
/// waiting system update can widen them.
const BUTTON_LABELS: &[&str] = &[
    keep_awake_label(IdlePowerState::Off).0,
    #[cfg(target_os = "linux")]
    keep_awake_label(IdlePowerState::Pending).0,
    keep_awake_label(IdlePowerState::Active).0,
    keep_awake_label(IdlePowerState::Failed).0,
    REFRESH_LABEL,
    RELOAD_LABEL,
    VERSION_LABEL,
    UPDATE_LABEL,
    QUIT_LABEL,
    SETTINGS_LABEL,
    T3_CODE_LABEL,
];
/// Buttons in the row: Stay awake, Refresh, the version, Quit and Settings.
const BUTTON_COUNT: usize = 5;

/// Short button label, and its description for screen readers.
const fn keep_awake_label(state: IdlePowerState) -> (&'static str, &'static str) {
    match state {
        IdlePowerState::Off => ("Stay awake", "Stay awake"),
        #[cfg(target_os = "linux")]
        IdlePowerState::Pending => ("Starting…", "Cancel stay awake"),
        IdlePowerState::Active => ("Allow sleep", "Allow sleep"),
        IdlePowerState::Failed => ("Retry awake", "Retry stay awake"),
    }
}

/// Scale that fits the controls in the window, and the width of each button.
struct ToolbarFit {
    scale: f32,
    button_width: Pixels,
}

/// The centered display selector uses half its width on each side of the window.
fn fit_toolbar(
    s: Scale,
    display_label: &str,
    system_update_waits: bool,
    window: &Window,
    theme: StatusTheme,
) -> ToolbarFit {
    let text_width = |label: &str| {
        let run = TextRun {
            len: label.len(),
            font: font(STATUS_MONO_FONT_FAMILY),
            color: theme.muted(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(label.to_owned().into(), s(CONTROL_TEXT_SIZE), &[run], None)
            .width()
            .ceil()
    };
    let button = BUTTON_LABELS
        .iter()
        .copied()
        .chain(system_update_waits.then_some(SYSTEM_UPDATE_LABEL))
        .map(text_width)
        .max()
        .unwrap_or_default()
        + s(2. * CONTROL_HORIZONTAL_PADDING);
    let selector = text_width(display_label) + s(2. * DISPLAY_SELECTOR_PADDING);
    let gap = s(TOOLBAR_CONTROL_GAP);
    let desired = (button + gap) * BUTTON_COUNT + selector * 0.5;
    // The one-pixel borders and a pixel per button for layout rounding do not scale.
    let available = window.viewport_size().width * 0.5 - s(SCREEN_PADDING) - px(3.) * BUTTON_COUNT;
    let scale = (available / desired).clamp(0., 1.);
    ToolbarFit {
        scale,
        button_width: (button * scale).ceil() + px(2.),
    }
}

/// The area around the controls, extended to the top and right window edges so that
/// a tap in the corner shows them.
fn toolbar_reveal_bounds(
    controls: Bounds<Pixels>,
    margin: Pixels,
    window_width: Pixels,
) -> Bounds<Pixels> {
    let area = controls.dilate(margin);
    Bounds::from_corners(
        point(area.left(), px(0.)),
        point(window_width, area.bottom()),
    )
}

impl StatusView {
    pub(super) fn toolbar(
        &self,
        s: Scale,
        theme: StatusTheme,
        window: &Window,
        show_window_controls: bool,
        cx: &Context<Self>,
    ) -> Div {
        let hover_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let center_bounds = hover_bounds.clone();
        let right_bounds = hover_bounds.clone();
        let margin = s(TOOLBAR_HOVER_MARGIN);
        let old_bounds = self.toolbar_bounds;
        let view = cx.weak_entity();
        let visible = self.toolbar_hovered || self.refresh_controls_hovered;
        let ToolbarFit {
            scale,
            button_width,
        } = fit_toolbar(
            s,
            &self.settings.display_label,
            self.system_update_waits(cx),
            window,
            theme,
        );
        let control_scale = |value| s(value) * scale;
        let controls = StatusControls {
            s: &control_scale,
            theme,
            button_width: Some(button_width),
        };
        let button_height = control_button_height(&control_scale);
        let right = centered_row()
            .flex_none()
            .whitespace_nowrap()
            .gap(control_scale(TOOLBAR_CONTROL_GAP))
            .when(show_window_controls, |row| {
                row.child(
                    self.window_controls(controls, cx)
                        .when(!visible, |controls| controls.invisible()),
                )
            })
            .child(self.permanent_controls(controls, cx));
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_children_prepainted(move |_, window, cx| {
                let bounds = hover_bounds
                    .get()
                    .map(|area| toolbar_reveal_bounds(area, margin, window.viewport_size().width));
                if bounds != old_bounds {
                    let view = view.clone();
                    window.defer(cx, move |_, cx| {
                        if let Err(error) = view.update(cx, |this, cx| {
                            this.toolbar_bounds = bounds;
                            cx.notify();
                        }) {
                            log::debug!("status toolbar closed: {error}");
                        }
                    });
                }
            })
            .children(old_bounds.map(|area| {
                div()
                    .id("status-toolbar-hover")
                    .absolute()
                    .left(area.origin.x)
                    .top(area.origin.y)
                    .w(area.size.width)
                    .h(area.size.height)
                    .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if this.toolbar_hovered != *hovered {
                            this.toolbar_hovered = *hovered;
                            cx.notify();
                        }
                    }))
                    // On a touch screen, the tap that shows the controls must not also
                    // change the slide below. The buttons handle their own presses. A
                    // tall expanded card can reach this area and still needs its presses.
                    .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                        if !this.toolbar_hovered || this.details.is_empty() {
                            cx.stop_propagation();
                        }
                        if !this.toolbar_hovered {
                            this.toolbar_hovered = true;
                            cx.notify();
                        }
                    }))
                    // The redraw also updates the hover state of the Refresh controls.
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        if this.toolbar_hovered || this.refresh_controls_hovered {
                            this.toolbar_hovered = false;
                            cx.notify();
                        }
                    }))
            }))
            .when(show_window_controls, |toolbar| {
                toolbar.child(
                    div()
                        .absolute()
                        .top(s(SCREEN_PADDING))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .on_children_prepainted(move |bounds, _, _| {
                            center_bounds.set(bounds.first().copied());
                        })
                        .child(
                            self.display_selector(controls, cx)
                                .min_h(button_height)
                                .flex()
                                .items_center()
                                .whitespace_nowrap()
                                .child(self.settings.display_label.clone())
                                .when(!visible, |selector| selector.invisible()),
                        ),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(s(SCREEN_PADDING))
                    .right(s(SCREEN_PADDING))
                    .flex()
                    .justify_end()
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(right) = bounds.first() {
                            right_bounds.set(Some(
                                right_bounds
                                    .get()
                                    .map_or(*right, |center| center.union(right)),
                            ));
                        }
                    })
                    .child(right),
            )
    }

    /// Button that moves to the next display, or plain text when there is only one.
    fn display_selector(&self, controls: StatusControls, cx: &Context<Self>) -> Stateful<Div> {
        const ID: &str = "control-display";
        if self.settings.display_count < 2 {
            return controls.toolbar_label(ID, DISPLAY_SELECTOR_PADDING);
        }
        controls
            .toolbar_button(ID, "Cycle displays", DISPLAY_SELECTOR_PADDING)
            .on_click(cx.listener(|view, _, window, cx| {
                cx.stop_propagation();
                view.next_display(&NextStatusDisplay, window, cx)
            }))
    }

    /// Whether the System update button shows.
    pub(super) fn system_update_waits(&self, cx: &App) -> bool {
        let check = self.settings.system_update_check.read(cx);
        check.system_update_notice().is_some()
    }

    /// Settings, with T3 Code and a waiting system update below it. They stay
    /// visible without the pointer.
    fn permanent_controls(&self, controls: StatusControls, cx: &Context<Self>) -> Div {
        div()
            .relative()
            .flex_none()
            .child(controls.control_button(
                "open-settings",
                SETTINGS_LABEL,
                cx.listener(|view, _, window, cx| view.open_picker(window, cx)),
            ))
            // A wallpaper preview hides the T3 Code window.
            .when(self.preview.is_none(), |column| {
                let gap = (controls.s)(TOOLBAR_CONTROL_GAP);
                column.child(
                    div()
                        .absolute()
                        .top(relative(1.))
                        .mt(gap)
                        .left_0()
                        .flex()
                        .flex_col()
                        .gap(gap)
                        .child(controls.control_button(
                            "open-t3-code",
                            T3_CODE_LABEL,
                            cx.listener(|view, _, window, cx| view.open_t3_code(window, cx)),
                        ))
                        .when(self.system_update_waits(cx), |column| {
                            column.child(controls.control_button(
                                "open-system-update",
                                SYSTEM_UPDATE_LABEL,
                                cx.listener(|view, _, _, cx| view.open_system_update_dialog(cx)),
                            ))
                        }),
                )
            })
    }

    fn window_controls(&self, controls: StatusControls, cx: &Context<Self>) -> Div {
        let (awake_label, awake_description) =
            keep_awake_label(self.settings.power.read(cx).idle_power_state());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap((controls.s)(TOOLBAR_CONTROL_GAP))
            .child(
                controls
                    .control_button(
                        "control-keep-awake",
                        awake_label,
                        cx.listener(|view, _, _, cx| view.toggle_keep_awake(cx)),
                    )
                    .aria_label(awake_description),
            )
            .child(self.refresh_controls(controls, cx))
            .child(self.version_control(controls, cx))
            .child(controls.control_button(
                "control-quit",
                QUIT_LABEL,
                cx.listener(|view, _, window, cx| view.quit(&QuitStatusDisplay, window, cx)),
            ))
    }

    /// Opens the T3 Code window, or moves the focus to an open one.
    fn open_t3_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = StatusTheme(self.wallpaper.style.palette);
        let view = match &mut self.t3_code {
            Some(t3_code) => {
                if !std::mem::replace(&mut t3_code.open, true) {
                    t3_code.view.update(cx, |view, cx| view.reopen(window, cx));
                }
                t3_code.view.clone()
            }
            None => {
                let focus = self.focus_handle.clone();
                let view = cx.new(|cx| T3CodeWindowView::new(theme, focus, window, cx));
                // Without the window, so it also works after a fullscreen
                // change replaced the Wayland window.
                let events = cx.subscribe(&view, |view, _, event: &T3CodeWindowEvent, cx| {
                    match event {
                        T3CodeWindowEvent::Closed => {
                            if let Some(t3_code) = &mut view.t3_code {
                                t3_code.open = false;
                            }
                        }
                        T3CodeWindowEvent::Ended => {
                            view.t3_code = None;
                            view.t3_code_files.finish();
                        }
                        T3CodeWindowEvent::FilesRequested => {
                            view.t3_code_files = T3CodeFiles::Requested;
                        }
                        T3CodeWindowEvent::FilesChosen => view.t3_code_files.finish(),
                    }
                    cx.notify();
                });
                self.t3_code = Some(T3CodeSession {
                    view: view.clone(),
                    open: true,
                    _events: events,
                });
                view
            }
        };
        view.update(cx, |view, cx| view.focus_t3_code(window, cx));
        cx.notify();
    }

    /// A Wayland layer surface covers every file dialog, so the dashboard
    /// leaves fullscreen for the dialog and returns after it.
    pub(super) fn update_t3_code_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let covers_dialogs = self.settings.layer_fullscreen;
        match self.t3_code_files {
            T3CodeFiles::Requested if covers_dialogs => {
                self.t3_code_files = T3CodeFiles::LeavingFullscreen;
                self.toggle_fullscreen(&super::ToggleFullscreen, window, cx);
            }
            T3CodeFiles::Requested => self.choose_t3_code_files(false, window, cx),
            T3CodeFiles::LeavingFullscreen if !covers_dialogs => {
                self.choose_t3_code_files(true, window, cx);
            }
            T3CodeFiles::ReturningToFullscreen => {
                self.t3_code_files = T3CodeFiles::Idle;
                if !covers_dialogs {
                    self.toggle_fullscreen(&super::ToggleFullscreen, window, cx);
                }
            }
            _ => {}
        }
    }

    fn choose_t3_code_files(
        &mut self,
        return_to_fullscreen: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.t3_code_files = T3CodeFiles::Choosing {
            return_to_fullscreen,
        };
        let Some(t3_code) = &self.t3_code else { return };
        let view = t3_code.view.downgrade();
        // A new window must be on screen before its dialog.
        window.on_next_frame(move |_, cx| {
            let _ = view.update(cx, |view, cx| view.choose_files(cx));
        });
        cx.notify();
    }

    fn version_control(&self, controls: StatusControls, cx: &Context<Self>) -> Stateful<Div> {
        let version = self.settings.release_check.read(cx).known_release_version();
        let (label, accessible_label) = match version {
            Some(version) => (
                UPDATE_LABEL,
                format!("Update to version {version} is available. Installed {VERSION_LABEL}."),
            ),
            None => (
                VERSION_LABEL,
                format!("Check for updates. Installed {VERSION_LABEL}."),
            ),
        };
        controls
            .control_button(
                "control-update",
                label,
                cx.listener(|view, _, _, cx| view.check_for_updates(cx)),
            )
            .aria_label(accessible_label)
            .when(version.is_some(), |button| {
                button
                    .border_color(controls.theme.info().opacity(0.65))
                    .text_color(controls.theme.info())
            })
    }

    /// Show a matching button below Refresh and keep it visible across the gap.
    fn refresh_controls(&self, buttons: StatusControls, cx: &Context<Self>) -> Div {
        let gap = (buttons.s)(TOOLBAR_CONTROL_GAP);
        div()
            .relative()
            .flex_none()
            .child(buttons.control_button(
                "control-refresh",
                REFRESH_LABEL,
                cx.listener(|view, _, window, cx| view.refresh(&RefreshStatus, window, cx)),
            ))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(relative(if self.refresh_controls_hovered {
                        2.
                    } else {
                        1.
                    }))
                    .child(
                        div()
                            .id("refresh-controls-hover")
                            .absolute()
                            .inset_0()
                            .when(self.refresh_controls_hovered, |area| area.bottom(-gap))
                            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
                            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                                if view.refresh_controls_hovered != *hovered {
                                    view.refresh_controls_hovered = *hovered;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when(self.refresh_controls_hovered, |controls| {
                controls.child(deferred(
                    buttons
                        .control_button(
                            "reload-app",
                            RELOAD_LABEL,
                            cx.listener(|view, _, _, cx| view.reload_app(cx)),
                        )
                        .absolute()
                        .top(relative(1.))
                        .mt(gap)
                        .left_0(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_area_reaches_the_top_right_corner() {
        let controls = Bounds::from_corners(point(px(600.), px(24.)), point(px(1256.), px(68.)));
        let area = toolbar_reveal_bounds(controls, px(12.), px(1280.));
        assert!(area.contains(&point(px(1279.), px(0.))));
        assert!(area.contains(&point(px(588.), px(79.))));
        assert!(!area.contains(&point(px(587.), px(40.))));
        assert!(!area.contains(&point(px(1279.), px(81.))));
    }
}
