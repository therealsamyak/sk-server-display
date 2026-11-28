//! Display sleep page of the Wallpaper settings: camera display sleep opt-in,
//! the time with no person before the display sleeps, and the live status.

use std::num::NonZeroU32;

use gpui::{App, Context, Div, FontWeight, Stateful, Window, div, prelude::*, px, rgb};

use super::{
    ButtonTone, PICKER_BORDER, PICKER_MUTED, PICKER_SURFACE, StatusPicker, StatusPickerEvent,
    button, picker_heading, validation_notice,
};
use crate::platform::{
    MAX_PRESENCE_TIMEOUT_SECONDS, MIN_PRESENCE_TIMEOUT_SECONDS, PresenceSettings,
};

const SECONDS_PER_MINUTE: u32 = 60;
/// Labels and upper limits of the timeout fields.
pub(super) const PRESENCE_TIMEOUT_FIELDS: [(&str, u32); 2] = [
    ("Minutes", MAX_PRESENCE_TIMEOUT_SECONDS / SECONDS_PER_MINUTE),
    ("Seconds", SECONDS_PER_MINUTE - 1),
];
const PRESENCE_TIMEOUT_HINT: &str = "Enter 10 seconds to 24 hours. Use 0–59 seconds.";

/// Splits a timeout into minutes and seconds for the fields.
fn presence_timeout_parts(seconds: u32) -> [u32; 2] {
    [seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE]
}

/// Reads the minutes and seconds fields. Empty fields count as zero.
fn parse_presence_timeout(minutes: &str, seconds: &str) -> Option<NonZeroU32> {
    let parse = |text: &str| {
        if text.is_empty() {
            Some(0)
        } else {
            text.parse::<u32>().ok()
        }
    };
    let (minutes, seconds) = (parse(minutes)?, parse(seconds)?);
    if seconds >= SECONDS_PER_MINUTE {
        return None;
    }
    let total = minutes
        .checked_mul(SECONDS_PER_MINUTE)?
        .checked_add(seconds)?;
    (MIN_PRESENCE_TIMEOUT_SECONDS..=MAX_PRESENCE_TIMEOUT_SECONDS)
        .contains(&total)
        .then(|| NonZeroU32::new(total))
        .flatten()
}

impl StatusPicker {
    /// Shows the saved timeout in the minutes and seconds fields.
    pub(super) fn reset_presence_timeout(&self, window: &Window, cx: &mut Context<Self>) {
        let seconds = self
            .presence
            .read(cx)
            .presence_settings()
            .absence_timeout_seconds
            .get();
        for (field, value) in self
            .presence_timeout
            .iter()
            .zip(presence_timeout_parts(seconds))
        {
            field.update(cx, |field, cx| {
                field.set_picker_input(value.to_string(), window, cx)
            });
        }
    }

    fn read_presence_timeout(&self, cx: &App) -> Option<NonZeroU32> {
        let [minutes, seconds] = self
            .presence_timeout
            .each_ref()
            .map(|field| field.read(cx).picker_input_text());
        parse_presence_timeout(minutes, seconds)
    }

    /// Validates the timeout and asks the status view to save the settings.
    fn save_presence(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(absence_timeout_seconds) = self.read_presence_timeout(cx) else {
            self.presence_validation = Some(PRESENCE_TIMEOUT_HINT);
            cx.notify();
            return;
        };
        self.presence_validation = None;
        cx.emit(StatusPickerEvent::SavePresence {
            settings: PresenceSettings {
                enabled,
                absence_timeout_seconds,
            },
        });
        cx.notify();
    }

    /// Camera display sleep settings and status.
    pub(super) fn display_sleep_page(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.display_sleep_content(cx))
    }

    fn display_sleep_content(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let presence = self.presence.read(cx);
        let enabled = presence.presence_settings().enabled;
        let status = presence.presence_status_text();
        let muted = |text: &'static str| div().text_color(rgb(PICKER_MUTED)).child(text);
        div()
            .id("display-sleep-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_5()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .max_w(px(720.))
                    .child(picker_heading("Display sleep"))
                    .child(muted(
                        "Use a camera to sleep this display when no person is in view. \
                         The display wakes when a person returns. The computer stays awake.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(PICKER_BORDER))
                            .bg(rgb(PICKER_SURFACE))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Privacy"))
                            .child(muted(
                                "The camera stays off until you turn on display sleep. \
                                 A person detector built into the app checks frames on this \
                                 device. Frames are never saved or uploaded. The camera light \
                                 stays on while detection runs.",
                            ))
                            .child(muted(
                                "Person detector: YOLOX-Nano by Megvii, Apache License 2.0.",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(
                                button(
                                    "toggle-display-sleep",
                                    if enabled {
                                        "Turn off display sleep"
                                    } else {
                                        "Turn on display sleep"
                                    },
                                    if enabled {
                                        ButtonTone::Normal
                                    } else {
                                        ButtonTone::Primary
                                    },
                                )
                                .aria_selected(enabled)
                                .on_click(cx.listener(
                                    move |picker, _, _, cx| {
                                        picker.save_presence(!enabled, cx);
                                    },
                                )),
                            )
                            .child(div().child(if enabled {
                                "Display sleep is on."
                            } else {
                                "Display sleep is off."
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Sleep after no person is seen for"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_end()
                                    .gap_2()
                                    .children(PRESENCE_TIMEOUT_FIELDS.iter().enumerate().map(
                                        |(index, &(label, limit))| {
                                            self.number_field(
                                                &self.presence_timeout[index],
                                                label,
                                                limit,
                                                cx,
                                            )
                                        },
                                    ))
                                    .child(
                                        button(
                                            "save-display-sleep-time",
                                            "Save time",
                                            ButtonTone::Normal,
                                        )
                                        .on_click(
                                            cx.listener(move |picker, _, _, cx| {
                                                picker.save_presence(enabled, cx);
                                            }),
                                        ),
                                    ),
                            )
                            .children(self.presence_validation.map(validation_notice)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .border_t_1()
                            .border_color(rgb(PICKER_BORDER))
                            .pt_3()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Status"))
                            .child(div().id("display-sleep-status").child(status)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_fields_round_trip() {
        assert_eq!(presence_timeout_parts(300), [5, 0]);
        assert_eq!(presence_timeout_parts(95), [1, 35]);
        assert_eq!(
            parse_presence_timeout("1", "35").map(NonZeroU32::get),
            Some(95)
        );
        assert_eq!(
            parse_presence_timeout("", "10").map(NonZeroU32::get),
            Some(10)
        );
        assert_eq!(
            parse_presence_timeout("1440", "").map(NonZeroU32::get),
            Some(86_400)
        );
    }

    #[test]
    fn timeout_fields_reject_out_of_range_values() {
        for (minutes, seconds) in [("0", "9"), ("", ""), ("1", "60"), ("1440", "1"), ("x", "0")] {
            assert_eq!(
                parse_presence_timeout(minutes, seconds),
                None,
                "{minutes}:{seconds}"
            );
        }
    }
}
