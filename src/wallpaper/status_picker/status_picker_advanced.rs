//! Advanced page of the Settings menu.
//!
//! Sleep: a switch for camera detection and, while it is on, the camera and
//! the time with no person before the display sleeps. App icon: a switch that
//! hides the Dock icon or taskbar button, where the platform supports it.

use std::{num::NonZeroU32, sync::Arc};

use gpui::{
    App, Context, Div, FontWeight, ObjectFit, RenderImage, Role, SharedString, Stateful,
    StyledImage as _, Toggled, Window, div, img, prelude::*, px, rgb,
};

use super::{
    ButtonTone, PICKER_BG, PICKER_BORDER, PICKER_ERROR, PICKER_FOCUS, PICKER_MUTED, PICKER_SURFACE,
    PICKER_TEXT, StatusPicker, StatusPickerEvent, button, picker_column, read_numeric_input,
    selected_tone, wrapping_picker_row, write_numeric_inputs,
};
use crate::platform::{
    AppIconText, HIDE_APP_ICON_TEXT, MAX_PRESENCE_TIMEOUT_SECONDS, MIN_PRESENCE_TIMEOUT_SECONDS,
    PresenceCameraChoice, PresenceSettings,
};

const SECONDS_PER_MINUTE: u32 = 60;
/// Labels and upper limits of the sleep time fields.
pub(super) const PRESENCE_TIMEOUT_FIELDS: [(&str, u32); 2] = [
    ("Minutes", MAX_PRESENCE_TIMEOUT_SECONDS / SECONDS_PER_MINUTE),
    ("Seconds", SECONDS_PER_MINUTE - 1),
];
const PRESENCE_TIMEOUT_HINT: &str = "Enter 10 seconds to 24 hours. Use 0–59 seconds.";
/// Upstream license of the bundled YOLOX-Nano model, pinned to the copied commit.
const YOLOX_LICENSE_URL: &str = "https://github.com/Megvii-BaseDetection/YOLOX/blob/6ddff4824372906469a7fae2dc3206c7aa4bbaee/LICENSE";
const SETTINGS_CARD_PADDING: f32 = 16.;
/// Limit line length and keep switches near their labels.
const SETTINGS_CARD_WIDTH: f32 = 640. + 2. * (SETTINGS_CARD_PADDING + 1.);
/// Fits both timeout inputs and Save side by side before the columns stack.
const SLEEP_CONTROLS_WIDTH: f32 = 320.;
const CAMERA_CHECK_WIDTH: f32 = 256.;
const SWITCH_WIDTH: f32 = 44.;
const SWITCH_HEIGHT: f32 = 24.;
/// Reserve two lines for the changing camera status.
const CAMERA_STATUS_HEIGHT: f32 = 40.;
const SWITCH_KNOB: f32 = 18.;

/// Splits a sleep time into minutes and seconds for the fields.
fn presence_timeout_parts(seconds: u32) -> [u32; 2] {
    [seconds / SECONDS_PER_MINUTE, seconds % SECONDS_PER_MINUTE]
}

/// Reads the minutes and seconds fields. Empty fields count as zero.
fn parse_presence_timeout(minutes: &str, seconds: &str) -> Option<NonZeroU32> {
    let (minutes, seconds) = (read_numeric_input(minutes)?, read_numeric_input(seconds)?);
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

/// Camera button labels. Cameras with the same name get a number, such as `Webcam (2)`.
fn presence_camera_labels(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(index, &name)| {
            let earlier = names[..index]
                .iter()
                .filter(|&&other| other == name)
                .count();
            if earlier == 0 {
                name.to_owned()
            } else {
                format!("{name} ({})", earlier + 1)
            }
        })
        .collect()
}

/// True for the camera the worker opens: the saved camera, or the first camera.
fn presence_camera_selected(saved: Option<&str>, index: usize, id: &str) -> bool {
    saved.map_or(index == 0, |saved| saved == id)
}

impl StatusPicker {
    /// Shows the saved sleep time and lists the cameras again.
    pub(super) fn open_advanced_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.presence_validation = None;
        self.reset_presence_timeout(window, cx);
        self.presence
            .update(cx, |presence, cx| presence.refresh_presence_cameras(cx));
    }

    /// Shows the saved sleep time in the minutes and seconds fields.
    pub(super) fn reset_presence_timeout(&self, window: &Window, cx: &mut Context<Self>) {
        let seconds = self
            .presence
            .read(cx)
            .presence_settings()
            .absence_timeout_seconds;
        self.show_presence_timeout(seconds, window, cx);
    }

    /// Writes a sleep time into the minutes and seconds fields.
    fn show_presence_timeout(&self, seconds: NonZeroU32, window: &Window, cx: &mut Context<Self>) {
        write_numeric_inputs(
            &self.presence_timeout,
            presence_timeout_parts(seconds.get()),
            window,
            cx,
        );
    }

    fn read_presence_timeout(&self, cx: &App) -> Option<NonZeroU32> {
        let [minutes, seconds] = self
            .presence_timeout
            .each_ref()
            .map(|field| field.read(cx).picker_input_text());
        parse_presence_timeout(minutes, seconds)
    }

    fn save_presence(&mut self, settings: PresenceSettings, cx: &mut Context<Self>) {
        cx.emit(StatusPickerEvent::SavePresence { settings });
        cx.notify();
    }

    /// Turns camera detection on or off and shows the saved sleep time again.
    fn toggle_camera_detection(&mut self, window: &Window, cx: &mut Context<Self>) {
        let mut settings = self.presence.read(cx).presence_settings().clone();
        settings.enabled = !settings.enabled;
        self.save_presence(settings, cx);
        self.presence_validation = None;
        self.reset_presence_timeout(window, cx);
    }

    /// Validates the minutes and seconds fields and saves the sleep time.
    fn save_presence_timeout(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(absence_timeout_seconds) = self.read_presence_timeout(cx) else {
            self.presence_validation = Some(PRESENCE_TIMEOUT_HINT);
            cx.notify();
            return;
        };
        self.presence_validation = None;
        let settings = PresenceSettings {
            absence_timeout_seconds,
            ..self.presence.read(cx).presence_settings().clone()
        };
        self.save_presence(settings, cx);
        // The status view applies the saved settings later, so show the new time directly.
        self.show_presence_timeout(absence_timeout_seconds, window, cx);
    }

    /// Advanced page: Sleep, and the app icon switch where the platform supports it.
    pub(super) fn advanced_page(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.advanced_page_content(cx))
    }

    fn advanced_page_content(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("advanced-page")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(
                picker_column()
                    .gap_4()
                    .w_full()
                    .max_w(px(SETTINGS_CARD_WIDTH))
                    .mx_auto()
                    .child(self.sleep_section(cx))
                    .children(HIDE_APP_ICON_TEXT.map(|text| self.app_icon_section(text, cx))),
            )
    }

    /// Camera detection switch, description, camera, and sleep time.
    fn sleep_section(&self, cx: &mut Context<Self>) -> Div {
        let presence = self.presence.read(cx);
        let settings = presence.presence_settings().clone();
        let cameras = presence.presence_cameras().to_vec();
        let notice = presence.presence_notice_text();
        let status = presence.presence_status_text();
        let preview = presence.presence_preview_image();
        settings_card("Sleep")
            .child(settings_switch_row(
                "Use camera detection",
                settings_switch(
                    "camera-detection-switch",
                    "Use camera detection",
                    settings.enabled,
                )
                .on_click(cx.listener(|picker, _, window, cx| {
                    picker.toggle_camera_detection(window, cx);
                })),
            ))
            .child(
                picker_column()
                    .max_w(px(520.))
                    .gap_2()
                    .child(settings_help(
                        "Wake the display when people are detected nearby. When everyone leaves, the display sleeps after a delay.",
                    ))
                    .child(settings_help(
                        "Detection runs on this device. The app discards camera frames after use.",
                    )),
            )
            .when(settings.enabled, |section| {
                let controls = picker_column()
                    .w(px(SLEEP_CONTROLS_WIDTH))
                    .max_w_full()
                    .min_w_0()
                    .flex_grow_1()
                    .gap_4()
                    .when(!cameras.is_empty(), |controls| {
                        controls.child(self.camera_choices(&settings, &cameras, cx))
                    })
                    .child(self.sleep_after_fields(cx));
                section
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_4()
                            .border_t_1()
                            .border_color(rgb(PICKER_BORDER))
                            .pt_4()
                            .child(controls)
                            .child(camera_check(status, preview)),
                    )
                    .children(notice.map(|notice| {
                        div()
                            .id("sleep-notice")
                            .text_color(rgb(PICKER_ERROR))
                            .child(notice)
                    }))
                    .child(model_license_line())
            })
    }

    /// Hide Dock icon on macOS, or hide taskbar button on Windows.
    fn app_icon_section(&self, text: AppIconText, cx: &mut Context<Self>) -> Div {
        let AppIconText { title, label } = text;
        let hidden = self.app_icon_hidden;
        settings_card(title).child(settings_switch_row(
            label,
            settings_switch("hide-app-icon-switch", label, hidden).on_click(cx.listener(
                move |picker, _, _, cx| {
                    picker.app_icon_hidden = !hidden;
                    cx.emit(StatusPickerEvent::SaveAppIcon { hidden: !hidden });
                    cx.notify();
                },
            )),
        ))
    }

    /// Shows the saved app icon choice after a failed save.
    pub fn show_app_icon_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.app_icon_hidden = hidden;
        cx.notify();
    }

    fn camera_choices(
        &self,
        settings: &PresenceSettings,
        cameras: &[PresenceCameraChoice],
        cx: &mut Context<Self>,
    ) -> Div {
        picker_column()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Camera"))
            .child(
                wrapping_picker_row().children(
                    cameras
                        .iter()
                        .zip(presence_camera_labels(
                            &cameras
                                .iter()
                                .map(|camera| camera.name.as_str())
                                .collect::<Vec<_>>(),
                        ))
                        .enumerate()
                        .map(|(index, (camera, label))| {
                            let selected = presence_camera_selected(
                                settings.camera.as_deref(),
                                index,
                                &camera.id,
                            );
                            let choice = PresenceSettings {
                                camera: Some(camera.id.clone()),
                                ..settings.clone()
                            };
                            button(
                                SharedString::from(format!("sleep-camera-{index}")),
                                label,
                                selected_tone(selected),
                            )
                            .max_w_full()
                            .aria_selected(selected)
                            .on_click(cx.listener(
                                move |picker, _, _, cx| {
                                    picker.save_presence(choice.clone(), cx);
                                },
                            ))
                        }),
                ),
            )
    }

    fn sleep_after_fields(&self, cx: &mut Context<Self>) -> Div {
        let editor = Self::duration_editor(
            "Sleep after",
            self.presence_timeout.iter().zip(PRESENCE_TIMEOUT_FIELDS),
            (
                button("save-sleep-time", "Save", ButtonTone::Primary).on_click(cx.listener(
                    |picker, _, window, cx| {
                        picker.save_presence_timeout(window, cx);
                    },
                )),
                self.presence_validation,
            ),
            cx,
        );
        picker_column().gap_2().child(editor).child(settings_help(
            "Time without anyone in view before the display sleeps. Choose 10 seconds to 24 hours.",
        ))
    }
}

fn settings_card(title: &'static str) -> Div {
    picker_column()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(PICKER_BORDER))
        .bg(rgb(PICKER_SURFACE))
        .p(px(SETTINGS_CARD_PADDING))
        .child(
            div()
                .text_size(px(18.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn settings_switch_row(label: &'static str, switch: Stateful<Div>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(switch)
}

fn settings_help(text: &'static str) -> Div {
    div().text_sm().text_color(rgb(PICKER_MUTED)).child(text)
}

/// On/off switch. Add the click handler at the call site.
fn settings_switch(id: &'static str, label: &'static str, on: bool) -> Stateful<Div> {
    let inset = (SWITCH_HEIGHT - SWITCH_KNOB) / 2.;
    div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .flex_none()
        .relative()
        .w(px(SWITCH_WIDTH))
        .h(px(SWITCH_HEIGHT))
        .rounded_full()
        .border_1()
        .border_color(rgb(if on { PICKER_FOCUS } else { PICKER_BORDER }))
        .bg(rgb(if on { PICKER_FOCUS } else { PICKER_BG }))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus_visible(|style| style.border_color(rgb(PICKER_TEXT)))
        .child(
            div()
                .absolute()
                .top(px(inset - 1.))
                .left(px(if on {
                    SWITCH_WIDTH - SWITCH_KNOB - inset - 1.
                } else {
                    inset - 1.
                }))
                .size(px(SWITCH_KNOB))
                .rounded_full()
                .bg(rgb(PICKER_TEXT)),
        )
}

/// Camera check: the newest camera frame and what the detector sees in it.
/// It helps the user check the camera, its permission, and its view.
fn camera_check(status: Option<String>, preview: Option<Arc<RenderImage>>) -> Div {
    let frame = div()
        .id("camera-preview")
        .relative()
        .w_full()
        .aspect_ratio(4. / 3.)
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(rgb(PICKER_SURFACE))
        .border_1()
        .border_color(rgb(PICKER_BORDER));
    let frame = match preview {
        Some(image) => frame.child(
            img(image)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain),
        ),
        None => frame
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(rgb(PICKER_MUTED))
            .child("No camera image"),
    };
    picker_column()
        .w(px(CAMERA_CHECK_WIDTH))
        .max_w_full()
        .flex_none()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(PICKER_BORDER))
        .bg(rgb(PICKER_BG))
        .p_3()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Camera check"),
        )
        .child(frame)
        .child(
            div()
                .id("camera-status")
                .min_h(px(CAMERA_STATUS_HEIGHT))
                .text_sm()
                .text_color(rgb(PICKER_MUTED))
                .children(status),
        )
}

/// Credit line for the bundled person detector, with a link to its license.
fn model_license_line() -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .text_sm()
        .text_color(rgb(PICKER_MUTED))
        .child("Uses YOLOX-Nano by Megvii.")
        .child(
            div()
                .id("yolox-license-link")
                .role(Role::Link)
                .aria_label("View license")
                .text_color(rgb(PICKER_FOCUS))
                .underline()
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus_visible(|style| style.text_color(rgb(PICKER_TEXT)))
                .child("View license")
                .on_click(|_, _, cx| cx.open_url(YOLOX_LICENSE_URL)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_fields_round_trip_and_show_five_minutes_by_default() {
        let default = PresenceSettings::default().absence_timeout_seconds.get();
        assert_eq!(presence_timeout_parts(default), [5, 0]);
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
    fn camera_labels_number_repeated_names() {
        assert_eq!(
            presence_camera_labels(&["Webcam", "Front", "Webcam"]),
            ["Webcam", "Front", "Webcam (2)"]
        );
    }

    #[test]
    fn first_camera_is_selected_until_the_user_chooses_one() {
        assert!(presence_camera_selected(None, 0, "front"));
        assert!(!presence_camera_selected(None, 1, "usb"));
        assert!(presence_camera_selected(Some("usb"), 1, "usb"));
        assert!(!presence_camera_selected(Some("usb"), 0, "front"));
        // A missing saved camera selects no button.
        assert!(!presence_camera_selected(Some("gone"), 0, "front"));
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
