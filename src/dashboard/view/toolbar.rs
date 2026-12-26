//! Top controls and their shared pointer proximity area.

use gpui::{
    Bounds, Context, Div, HoverListenerMode, Pixels, Stateful, TextRun, Window, div, font, point,
    prelude::*, px,
};

use super::{
    ExitFullscreen, IdlePowerState, NextStatusDisplay, QuitStatusDisplay, RefreshStatus,
    StatusView, ToggleFullscreen,
    layout::{
        CONTROL_HORIZONTAL_PADDING, CONTROL_TEXT_SIZE, CONTROL_VERTICAL_PADDING, SCREEN_PADDING,
        StatusControls,
    },
};
use crate::{
    dashboard::{
        elements::centered_row,
        theme::{Scale, StatusTheme},
    },
    fonts::STATUS_MONO_FONT_FAMILY,
    metrics::StatusCollector,
};

const TOOLBAR_HOVER_MARGIN: f32 = 12.;
const TOOLBAR_CONTROL_GAP: f32 = 8.;
const DISPLAY_SELECTOR_PADDING: f32 = 8.;
const FULLSCREEN_LABEL: &str = "Fullscreen";
const WINDOWED_LABEL: &str = "Windowed";
const USAGE_LABEL: &str = "Usage";
const REFRESH_LABEL: &str = "Refresh";
const RELOAD_LABEL: &str = "Reload App";
const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const UPDATE_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ↑");
const QUIT_LABEL: &str = "Quit";
const SETTINGS_LABEL: &str = "Settings";

/// Every label of the stay awake button. The button keeps the width of the
/// widest one, so a state change never shifts the toolbar.
const KEEP_AWAKE_LABELS: &[&str] = &[
    keep_awake_label(IdlePowerState::Off),
    #[cfg(target_os = "linux")]
    keep_awake_label(IdlePowerState::Pending),
    keep_awake_label(IdlePowerState::Active),
    keep_awake_label(IdlePowerState::Failed),
];

const fn keep_awake_label(state: IdlePowerState) -> &'static str {
    match state {
        IdlePowerState::Off => "Stay awake",
        #[cfg(target_os = "linux")]
        IdlePowerState::Pending => "Cancel stay awake",
        IdlePowerState::Active => "Allow sleep",
        IdlePowerState::Failed => "Retry stay awake",
    }
}

/// Leave the clock clear even when the longest button labels are visible.
fn toolbar_layout(
    s: Scale,
    display_label: &str,
    window: &Window,
    theme: StatusTheme,
) -> (f32, bool) {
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
    let views: &[&[&str]] = &[
        &["Local btop"],
        &[USAGE_LABEL],
        &[REFRESH_LABEL],
        &[RELOAD_LABEL],
        &["Back"],
    ];
    let actions: &[&[&str]] = &[
        &[FULLSCREEN_LABEL, WINDOWED_LABEL],
        KEEP_AWAKE_LABELS,
        &[VERSION_LABEL, UPDATE_LABEL],
        &[QUIT_LABEL],
        &[SETTINGS_LABEL],
    ];
    let gap = s(TOOLBAR_CONTROL_GAP);
    let measure = |labels: &[&[&str]]| {
        labels.iter().fold(px(0.), |sum, choices| {
            let text = choices
                .iter()
                .map(|label| text_width(label))
                .max()
                .unwrap_or_default();
            sum + text + s(2. * CONTROL_HORIZONTAL_PADDING) + gap
        })
    };
    let selector = text_width(display_label) + s(2. * DISPLAY_SELECTOR_PADDING);
    let left = measure(views) + selector + gap * 2.;
    let right = measure(actions);
    let available = window.viewport_size().width - s(2. * SCREEN_PADDING + 360.);
    // Reserve the borders and one rounding pixel per button.
    let fit = (available - px(3.) * (views.len() + actions.len())) / (left + right);
    if fit < 0.8 {
        let row = left.max(right);
        (
            ((available - px(3.) * views.len().max(actions.len())) / row).clamp(0., 1.),
            true,
        )
    } else {
        (fit.min(1.), false)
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
        let margin = s(TOOLBAR_HOVER_MARGIN);
        let old_bounds = self.toolbar_bounds;
        let view = cx.weak_entity();
        let visible = self.toolbar_hovered;
        let display_label = format!("{} →", self.settings.display_label);
        let (fit, stacked) = if show_window_controls {
            toolbar_layout(s, &display_label, window, theme)
        } else {
            (1., false)
        };
        let control_scale = |value| s(value) * fit;
        let controls = StatusControls {
            s: &control_scale,
            theme,
        };
        let button_height = px(44.)
            .max(control_scale(1.25 * CONTROL_TEXT_SIZE + 2. * CONTROL_VERTICAL_PADDING) + px(2.));
        let views = centered_row()
            .gap(control_scale(TOOLBAR_CONTROL_GAP * 2.))
            .child(self.view_controls(controls, cx))
            .child(
                controls
                    .toolbar_button(
                        "control-display",
                        "Cycle displays",
                        DISPLAY_SELECTOR_PADDING,
                    )
                    .min_h(button_height)
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .on_click(cx.listener(|view, _, window, cx| {
                        cx.stop_propagation();
                        view.next_display(&NextStatusDisplay, window, cx)
                    }))
                    .child(display_label),
            );
        let actions = centered_row()
            .gap(control_scale(TOOLBAR_CONTROL_GAP))
            .when(show_window_controls, |row| {
                row.child(
                    self.window_controls(controls, window, cx)
                        .when(!visible, |buttons| buttons.invisible()),
                )
            })
            .child(
                controls
                    .control_button(
                        "open-settings",
                        SETTINGS_LABEL,
                        cx.listener(|view, _, window, cx| view.open_picker(window, cx)),
                    )
                    .flex_none(),
            );
        let right = div()
            .flex()
            .flex_none()
            .gap(control_scale(TOOLBAR_CONTROL_GAP * 2.))
            .when(stacked, |row| row.flex_col_reverse().items_end())
            .when(show_window_controls && (!stacked || visible), |row| {
                row.child(views.when(!visible, |v| v.invisible()))
            })
            .child(actions);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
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
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        if this.toolbar_hovered {
                            this.toolbar_hovered = false;
                            cx.notify();
                        }
                    }))
            }))
            .child(
                div()
                    .absolute()
                    .top(s(SCREEN_PADDING))
                    .right(s(SCREEN_PADDING))
                    .flex()
                    .on_children_prepainted(move |children, window, cx| {
                        let bounds = children.first().map(|area| {
                            toolbar_reveal_bounds(*area, margin, window.viewport_size().width)
                        });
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
                    .child(right),
            )
    }

    fn window_controls(
        &self,
        controls: StatusControls,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let s = controls.s;
        div()
            .flex()
            .flex_none()
            .whitespace_nowrap()
            .items_center()
            .gap(s(TOOLBAR_CONTROL_GAP))
            .child(controls.control_button(
                "control-fullscreen",
                if self.status_is_fullscreen(window) {
                    WINDOWED_LABEL
                } else {
                    FULLSCREEN_LABEL
                },
                cx.listener(|view, _, window, cx| {
                    view.toggle_fullscreen(&ToggleFullscreen, window, cx)
                }),
            ))
            .child(controls.fixed_width_control_button(
                "control-keep-awake",
                keep_awake_label(self.settings.power.read(cx).idle_power_state()),
                KEEP_AWAKE_LABELS,
                cx.listener(|view, _, _, cx| view.toggle_keep_awake(cx)),
            ))
            .child(self.version_control(controls, cx))
            .child(controls.control_button(
                "control-quit",
                QUIT_LABEL,
                cx.listener(|view, _, window, cx| view.quit(&QuitStatusDisplay, window, cx)),
            ))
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
            .fixed_width_control_button(
                "control-update",
                label,
                &[VERSION_LABEL, UPDATE_LABEL],
                cx.listener(|view, _, _, cx| view.check_for_updates(cx)),
            )
            .aria_label(accessible_label)
            .justify_center()
            .when(version.is_some(), |button| {
                button
                    .border_color(controls.theme.info().opacity(0.65))
                    .text_color(controls.theme.info())
            })
    }

    fn view_controls(&self, controls: StatusControls, cx: &Context<Self>) -> Div {
        let local = self
            .board
            .read(cx)
            .status_feeds()
            .iter()
            .position(|feed| matches!(feed.spec.collector, StatusCollector::Local(_)));
        centered_row()
            .gap((controls.s)(TOOLBAR_CONTROL_GAP))
            .whitespace_nowrap()
            .when_some(local, |row, index| {
                row.child(controls.control_button(
                    "control-local-btop",
                    "Local btop",
                    cx.listener(move |view, _, window, cx| {
                        view.open_btop_window(index, window, cx)
                    }),
                ))
            })
            .child(controls.control_button(
                "control-agent-usage",
                USAGE_LABEL,
                cx.listener(|view, _, window, cx| {
                    view.toggle_agent_usage(&super::ToggleAgentUsage, window, cx)
                }),
            ))
            .child(controls.control_button(
                "control-refresh",
                REFRESH_LABEL,
                cx.listener(|view, _, window, cx| view.refresh(&RefreshStatus, window, cx)),
            ))
            .child(controls.control_button(
                "reload-app",
                RELOAD_LABEL,
                cx.listener(|view, _, _, cx| view.reload_app(cx)),
            ))
            .when(
                self.btop.is_some()
                    || self.agents.is_some()
                    || !self.details.is_empty()
                    || self.preview.is_some(),
                |row| {
                    row.child(controls.control_button(
                        "control-back",
                        "Back",
                        cx.listener(|view, _, window, cx| {
                            view.exit_fullscreen(&ExitFullscreen, window, cx)
                        }),
                    ))
                },
            )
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
