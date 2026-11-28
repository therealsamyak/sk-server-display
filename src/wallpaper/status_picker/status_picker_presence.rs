//! Sleep page of the Wallpaper settings: a switch for camera detection and,
//! while it is on, the time with no person before the display sleeps.

use std::num::NonZeroU32;

use gpui::{
    Context, Div, FontWeight, Role, SharedString, Stateful, Toggled, div, prelude::*, px, rgb,
};

use super::{
    ButtonTone, PICKER_BORDER, PICKER_ERROR, PICKER_FOCUS, PICKER_MUTED, PICKER_SURFACE,
    PICKER_TEXT, StatusPicker, StatusPickerEvent, button, selected_tone,
};
use crate::platform::PresenceSettings;

/// Choices for the time with no person before the display sleeps, in seconds.
const SLEEP_AFTER_CHOICES: [(u32, &str); 7] = [
    (60, "1 min"),
    (2 * 60, "2 min"),
    (5 * 60, "5 min"),
    (10 * 60, "10 min"),
    (15 * 60, "15 min"),
    (30 * 60, "30 min"),
    (60 * 60, "1 hour"),
];
/// Width of the settings row, so the switch stays near its label.
const SLEEP_SETTINGS_WIDTH: f32 = 640.;
const SWITCH_WIDTH: f32 = 44.;
const SWITCH_HEIGHT: f32 = 24.;
const SWITCH_KNOB: f32 = 18.;

impl StatusPicker {
    fn save_presence(&mut self, settings: PresenceSettings, cx: &mut Context<Self>) {
        cx.emit(StatusPickerEvent::SavePresence { settings });
        cx.notify();
    }

    /// Camera detection switch, description, and sleep time.
    pub(super) fn sleep_page(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.sleep_page_content(cx))
    }

    fn sleep_page_content(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let presence = self.presence.read(cx);
        let settings = presence.presence_settings();
        let notice = presence.presence_notice_text();
        div()
            .id("sleep-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .w_full()
                    .max_w(px(SLEEP_SETTINGS_WIDTH))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_4()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Use camera detection"),
                                    )
                                    .child(self.camera_detection_switch(settings, cx)),
                            )
                            .child(div().text_color(rgb(PICKER_MUTED)).child(
                                "Use the camera to sleep the display when no one is around.",
                            )),
                    )
                    .when(settings.enabled, |page| {
                        page.child(self.sleep_after_choices(settings, cx))
                            .children(notice.map(|notice| {
                                div()
                                    .id("sleep-notice")
                                    .text_color(rgb(PICKER_ERROR))
                                    .child(notice)
                            }))
                    }),
            )
    }

    fn camera_detection_switch(
        &self,
        settings: PresenceSettings,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let enabled = settings.enabled;
        let inset = (SWITCH_HEIGHT - SWITCH_KNOB) / 2.;
        div()
            .id("camera-detection-switch")
            .role(Role::Switch)
            .aria_label("Use camera detection")
            .aria_toggled(if enabled {
                Toggled::True
            } else {
                Toggled::False
            })
            .flex_none()
            .relative()
            .w(px(SWITCH_WIDTH))
            .h(px(SWITCH_HEIGHT))
            .rounded_full()
            .border_1()
            .border_color(rgb(if enabled { PICKER_FOCUS } else { PICKER_BORDER }))
            .bg(rgb(if enabled {
                PICKER_FOCUS
            } else {
                PICKER_SURFACE
            }))
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border_color(rgb(PICKER_TEXT)))
            .child(
                div()
                    .absolute()
                    .top(px(inset - 1.))
                    .left(px(if enabled {
                        SWITCH_WIDTH - SWITCH_KNOB - inset - 1.
                    } else {
                        inset - 1.
                    }))
                    .size(px(SWITCH_KNOB))
                    .rounded_full()
                    .bg(rgb(PICKER_TEXT)),
            )
            .on_click(cx.listener(move |picker, _, _, cx| {
                picker.save_presence(
                    PresenceSettings {
                        enabled: !enabled,
                        ..settings
                    },
                    cx,
                );
            }))
    }

    fn sleep_after_choices(&self, settings: PresenceSettings, cx: &mut Context<Self>) -> Div {
        let current = settings.absence_timeout_seconds.get();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Sleep after"))
            .child(
                div().flex().flex_wrap().gap_2().children(
                    SLEEP_AFTER_CHOICES
                        .into_iter()
                        .filter_map(|(seconds, label)| {
                            let absence_timeout_seconds = NonZeroU32::new(seconds)?;
                            let selected = seconds == current;
                            Some(
                                button(
                                    SharedString::from(format!("sleep-after-{seconds}")),
                                    label,
                                    if selected {
                                        selected_tone(true)
                                    } else {
                                        ButtonTone::Normal
                                    },
                                )
                                .aria_selected(selected)
                                .on_click(cx.listener(
                                    move |picker, _, _, cx| {
                                        picker.save_presence(
                                            PresenceSettings {
                                                absence_timeout_seconds,
                                                ..settings
                                            },
                                            cx,
                                        );
                                    },
                                )),
                            )
                        }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_after_choices_are_valid_and_include_the_default() {
        let default = PresenceSettings::default().absence_timeout_seconds.get();
        assert!(
            SLEEP_AFTER_CHOICES
                .iter()
                .any(|&(seconds, _)| seconds == default)
        );
        for (seconds, _) in SLEEP_AFTER_CHOICES {
            let settings = PresenceSettings {
                enabled: true,
                absence_timeout_seconds: NonZeroU32::new(seconds).unwrap(),
            };
            settings.validate_presence_settings().unwrap();
        }
    }
}
