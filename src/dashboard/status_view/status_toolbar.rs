//! Top controls and their shared pointer proximity area.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, Div, HoverListenerMode, MouseButton, Pixels, Role, Stateful, Window, deferred,
    div, prelude::*, relative,
};

use super::{
    IdlePowerState, NextStatusDisplay, QuitStatusDisplay, RefreshStatus, StatusView,
    ToggleFullscreen,
    status_view_layout::{SCREEN_PADDING, control_button, fixed_width_control_button},
};
use crate::dashboard::status_theme::{Scale, StatusTheme};

const TOOLBAR_HOVER_MARGIN: f32 = 12.;
const TOOLBAR_CONTROL_GAP: f32 = 8.;
const DISPLAY_SELECTOR_CLEARANCE: f32 = 110.;

/// Every label of the stay awake button. The button keeps the width of the
/// widest one, so a state change never shifts the toolbar.
const KEEP_AWAKE_LABELS: &[&str] = &[
    "Stay awake",
    #[cfg(target_os = "linux")]
    "Cancel stay awake",
    "Allow sleep",
    "Retry stay awake",
];

/// Label of the stay awake button for an idle power state.
fn keep_awake_label(state: IdlePowerState) -> &'static str {
    match state {
        IdlePowerState::Off => "Stay awake",
        #[cfg(target_os = "linux")]
        IdlePowerState::Pending => "Cancel stay awake",
        IdlePowerState::Active => "Allow sleep",
        IdlePowerState::Failed => "Retry stay awake",
    }
}

impl StatusView {
    pub(super) fn status_toolbar(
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
        let right = div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(s(TOOLBAR_CONTROL_GAP))
            .when(show_window_controls, |row| {
                row.child(
                    self.window_controls(s, theme, window, cx)
                        .when(!visible, |controls| controls.invisible()),
                )
            })
            .child(
                control_button(
                    s,
                    theme,
                    "open-wallpaper-picker",
                    "Wallpaper",
                    cx.listener(|view, _, window, cx| view.open_picker(window, cx)),
                )
                .flex_none(),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_children_prepainted(move |_, window, cx| {
                let bounds = hover_bounds.get().map(|area| area.dilate(margin));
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
                            div()
                                .id("control-display")
                                .role(Role::Button)
                                .aria_label("Cycle displays")
                                .cursor_pointer()
                                .text_size(s(13.))
                                .text_color(theme.muted())
                                .px(s(8.))
                                .py(s(4.))
                                .rounded(s(6.))
                                .bg(theme.panel())
                                .hover(move |style| style.text_color(theme.text()))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|view, _, window, cx| {
                                    cx.stop_propagation();
                                    view.next_display(&NextStatusDisplay, window, cx)
                                }))
                                .child(self.settings.display_label.clone())
                                .when(!visible, |selector| selector.invisible()),
                        ),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(s(SCREEN_PADDING))
                    .left(relative(0.5))
                    .ml(s(DISPLAY_SELECTOR_CLEARANCE))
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

    fn window_controls(
        &self,
        s: Scale,
        theme: StatusTheme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(s(TOOLBAR_CONTROL_GAP))
            .child(control_button(
                s,
                theme,
                "control-fullscreen",
                if self.status_is_fullscreen(window) {
                    "Windowed"
                } else {
                    "Fullscreen"
                },
                cx.listener(|view, _, window, cx| {
                    view.toggle_fullscreen(&ToggleFullscreen, window, cx)
                }),
            ))
            .child(fixed_width_control_button(
                s,
                theme,
                "control-keep-awake",
                keep_awake_label(self.power.read(cx).idle_power_state()),
                KEEP_AWAKE_LABELS,
                cx.listener(|view, _, _, cx| view.toggle_keep_awake(cx)),
            ))
            .child(self.refresh_controls(s, theme, cx))
            .child(self.version_control(s, theme, cx))
            .child(control_button(
                s,
                theme,
                "control-quit",
                "Quit",
                cx.listener(|view, _, window, cx| view.quit(&QuitStatusDisplay, window, cx)),
            ))
    }

    fn version_control(&self, s: Scale, theme: StatusTheme, cx: &Context<Self>) -> Stateful<Div> {
        const VERSION_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"));
        const UPDATE_LABEL: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ↑");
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
        fixed_width_control_button(
            s,
            theme,
            "control-update",
            label,
            &[VERSION_LABEL, UPDATE_LABEL],
            cx.listener(|view, _, _, cx| view.check_for_updates(cx)),
        )
        .aria_label(accessible_label)
        .justify_center()
        .when(version.is_some(), |button| {
            button
                .border_color(theme.info().opacity(0.65))
                .text_color(theme.info())
        })
    }

    /// Show a matching button below Refresh and keep it visible across the gap.
    fn refresh_controls(&self, s: Scale, theme: StatusTheme, cx: &Context<Self>) -> Div {
        const REFRESH_LABEL: &str = "Refresh";
        const RELOAD_LABEL: &str = "Reload App";
        let gap = s(TOOLBAR_CONTROL_GAP);
        div()
            .relative()
            .flex_none()
            .child(
                fixed_width_control_button(
                    s,
                    theme,
                    "control-refresh",
                    REFRESH_LABEL,
                    &[REFRESH_LABEL, RELOAD_LABEL],
                    cx.listener(|view, _, window, cx| view.refresh(&RefreshStatus, window, cx)),
                )
                .justify_center(),
            )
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
                    control_button(
                        s,
                        theme,
                        "reload-app",
                        RELOAD_LABEL,
                        cx.listener(|view, _, _, cx| view.reload_app(cx)),
                    )
                    .absolute()
                    .top(relative(1.))
                    .mt(gap)
                    .left_0()
                    .w_full()
                    .justify_center(),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_awake_width_covers_every_label() {
        let states = [
            IdlePowerState::Off,
            #[cfg(target_os = "linux")]
            IdlePowerState::Pending,
            IdlePowerState::Active,
            IdlePowerState::Failed,
        ];
        for state in states {
            assert!(KEEP_AWAKE_LABELS.contains(&keep_awake_label(state)));
        }
        assert_eq!(KEEP_AWAKE_LABELS.len(), states.len());
    }
}
