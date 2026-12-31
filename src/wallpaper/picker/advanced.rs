//! Advanced page: camera detection, updates and the app icon.

use std::num::NonZeroU32;

use gpui::{
    App, Context, Div, ObjectFit, Role, SharedString, StyledImage as _, div, img, prelude::*, px,
    rgb,
};

use super::{PickerPage, StatusPicker, StatusPickerEvent, controls::*};
use crate::{
    config::{
        ActiveHours, CameraSleepConfig, MAX_ABSENCE_TIMEOUT_SECONDS, MIN_ABSENCE_TIMEOUT_SECONDS,
    },
    platform::{CAN_HIDE_APP_ICON, StatusPresence, TimeOfDay, stay_signed_in_supported},
};

/// Upstream license of the bundled YOLOX-Nano model, pinned to the copied commit.
const YOLOX_LICENSE_URL: &str = "https://github.com/Megvii-BaseDetection/YOLOX/blob/6ddff4824372906469a7fae2dc3206c7aa4bbaee/LICENSE";
const ACTIVE_HOURS_HINT: &str =
    "Use hours 0–23 and minutes 0–59. The start and the end must differ.";
const TIMEOUT_HINT: &str = "Enter 10 seconds to 24 hours. Use 0–59 seconds.";
const CARD_PADDING: f32 = 16.;
/// Limit line length and keep switches near their labels.
const CARD_WIDTH: f32 = 640. + 2. * (CARD_PADDING + 1.);
/// Fits both timeout inputs and Save side by side before the columns stack.
const SLEEP_CONTROLS_WIDTH: f32 = 320.;
const CAMERA_CHECK_WIDTH: f32 = 256.;
/// Reserve two lines for the changing camera status.
const CAMERA_STATUS_HEIGHT: f32 = 40.;

pub(super) struct AdvancedPage {
    timeout: NumberForm<2>,
    active_hours: NumberForm<4>,
}

impl AdvancedPage {
    /// Shows settings that changed in the file or that a failed save did not keep.
    pub(super) fn show_changes(
        &mut self,
        old: &CameraSleepConfig,
        new: &CameraSleepConfig,
        cx: &mut App,
    ) {
        if new.absence_timeout_seconds != old.absence_timeout_seconds {
            self.timeout = timeout_form(new.absence_timeout_seconds, cx);
        }
        if let Some(hours) = new.active_hours
            && old.active_hours != Some(hours)
        {
            self.active_hours = active_hours_form(hours, cx);
        }
    }
}

fn timeout_form(timeout: NonZeroU32, cx: &mut App) -> NumberForm<2> {
    let seconds = timeout.get();
    let fields = [
        ("Minutes", MAX_ABSENCE_TIMEOUT_SECONDS / 60, seconds / 60),
        ("Seconds", 59, seconds % 60),
    ];
    NumberForm::new(fields, cx)
}

fn timeout_seconds([minutes, seconds]: [u32; 2]) -> Option<NonZeroU32> {
    let total = minutes * 60 + seconds;
    let allowed = MIN_ABSENCE_TIMEOUT_SECONDS..=MAX_ABSENCE_TIMEOUT_SECONDS;
    NonZeroU32::new(total).filter(|_| allowed.contains(&total))
}

fn active_hours_form(hours: ActiveHours, cx: &mut App) -> NumberForm<4> {
    let [start_hour, start_minute] = hours.start.hour_minute();
    let [end_hour, end_minute] = hours.end.hour_minute();
    let fields = [
        ("Start hour", 23, start_hour),
        ("Start minute", 59, start_minute),
        ("End hour", 23, end_hour),
        ("End minute", 59, end_minute),
    ];
    NumberForm::new(fields, cx)
}

fn active_hours([start_hour, start_minute, end_hour, end_minute]: [u32; 4]) -> Option<ActiveHours> {
    let start = TimeOfDay::from_hour_minute(start_hour, start_minute)?;
    let end = TimeOfDay::from_hour_minute(end_hour, end_minute)?;
    (start != end).then_some(ActiveHours { start, end })
}

/// Camera button labels. A repeated name gets a number, such as `Webcam (2)`.
fn camera_labels(names: &[&str]) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for (index, &name) in names.iter().enumerate() {
        let mut label = name.to_owned();
        let mut number = 2;
        while labels.contains(&label) || (number > 2 && names[index..].contains(&&*label)) {
            label = format!("{name} ({number})");
            number += 1;
        }
        labels.push(label);
    }
    labels
}

impl StatusPicker {
    pub(super) fn open_advanced(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let hours = self.presence.read(cx).last_active_hours();
        let timeout = self.config.camera_sleep.absence_timeout_seconds;
        let page = AdvancedPage {
            timeout: timeout_form(timeout, cx),
            active_hours: active_hours_form(hours, cx),
        };
        self.set_page(PickerPage::Advanced(page), window, cx);
        self.presence
            .update(cx, StatusPresence::refresh_presence_cameras);
    }

    /// Shows a camera sleep change and asks the dashboard to save and apply it.
    fn change_camera_sleep(
        &mut self,
        change: impl Fn(&mut CameraSleepConfig) + 'static,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.config.camera_sleep);
        cx.emit(StatusPickerEvent::ChangeCameraSleep(Box::new(change)));
        cx.notify();
    }

    fn save_active_hours(&mut self, cx: &mut Context<Self>) {
        let PickerPage::Advanced(page) = &mut self.page else {
            return;
        };
        cx.notify();
        if let Some(hours) = page.active_hours.check(active_hours, ACTIVE_HOURS_HINT, cx) {
            page.active_hours = active_hours_form(hours, cx);
            self.change_camera_sleep(move |settings| settings.active_hours = Some(hours), cx);
        }
    }

    fn save_timeout(&mut self, cx: &mut Context<Self>) {
        let PickerPage::Advanced(page) = &mut self.page else {
            return;
        };
        cx.notify();
        if let Some(timeout) = page.timeout.check(timeout_seconds, TIMEOUT_HINT, cx) {
            page.timeout = timeout_form(timeout, cx);
            self.change_camera_sleep(
                move |settings| settings.absence_timeout_seconds = timeout,
                cx,
            );
        }
    }

    pub(super) fn advanced_page(&self, page: &AdvancedPage, cx: &mut Context<Self>) -> Div {
        let updates = self.config.updates.check.then(|| {
            let switch = SettingSwitch {
                id: "release-candidates-switch",
                label: "Get release candidates",
                on: self.config.updates.release_candidates,
                set: |picker, enabled, cx| {
                    picker.config.updates.release_candidates = enabled;
                    cx.emit(StatusPickerEvent::SaveReleaseCandidates { enabled });
                },
            };
            settings_card("Updates")
                .child(switch.row(cx))
                .child(settings_help(
                    "Offers new versions early, before their final release. They can have more problems.",
                ))
        });
        let app_icon = CAN_HIDE_APP_ICON.then(|| {
            let switch = SettingSwitch {
                id: "hide-app-icon-switch",
                label: "Hide app icon",
                on: self.config.window.hide_app_icon,
                set: |picker, hidden, cx| {
                    picker.config.window.hide_app_icon = hidden;
                    cx.emit(StatusPickerEvent::SaveAppIcon { hidden });
                },
            };
            settings_card("App icon")
                .child(switch.row(cx))
                .child(settings_help(
                    "Removes the app from the Dock or the taskbar while it is open.",
                ))
        });
        let cards = picker_column()
            .gap_4()
            .w_full()
            .max_w(px(CARD_WIDTH))
            .mx_auto()
            .child(self.sleep_card(page, cx))
            .children(updates)
            .children(app_icon);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                scroll_area("advanced-page", &self.scroll)
                    .p_4()
                    .child(cards),
            )
            .child(picker_scroll_bar("advanced-scroll-bar", &self.scroll))
    }

    fn sleep_card(&self, page: &AdvancedPage, cx: &mut Context<Self>) -> Div {
        let settings = &self.config.camera_sleep;
        let switch = SettingSwitch {
            id: "camera-detection-switch",
            label: "Use camera detection",
            on: settings.enabled,
            set: |picker, on, cx| {
                picker.change_camera_sleep(move |settings| settings.enabled = on, cx);
            },
        };
        let card = settings_card("Sleep").child(switch.row(cx)).child(
            picker_column()
                .max_w(px(520.))
                .gap_2()
                .child(settings_help(
                    "The screen turns on when people are detected nearby and off after everyone leaves. While the camera is on, Stay awake has no effect.",
                ))
                .child(settings_help(
                    "Detection runs on this device. The app discards camera frames after use.",
                )),
        );
        if !settings.enabled {
            return card;
        }
        let save = button("save-sleep-time", "Save", ButtonTone::Primary)
            .on_click(cx.listener(|picker, _, _, cx| picker.save_timeout(cx)));
        let sleep_after = picker_column()
            .gap_2()
            .child(page.timeout.editor("Sleep after", save))
            .child(settings_help(
                "Time without anyone in view before the display sleeps. Choose 10 seconds to 24 hours.",
            ));
        let controls = picker_column()
            .w(px(SLEEP_CONTROLS_WIDTH))
            .max_w_full()
            .min_w_0()
            .flex_grow_1()
            .gap_4()
            .children(self.camera_choices(cx))
            .child(sleep_after);
        let stay_signed_in = stay_signed_in_supported().then(|| {
            let switch = SettingSwitch {
                id: "stay-signed-in-switch",
                label: "Stay signed in",
                on: settings.stay_signed_in,
                set: |picker, on, cx| {
                    picker.change_camera_sleep(move |settings| settings.stay_signed_in = on, cx);
                },
            };
            picker_column()
                .gap_2()
                .child(switch.row(cx))
                .child(settings_help(
                    "The computer does not lock while the camera has the screen off. Anyone the camera sees can then use it.",
                ))
        });
        let notice = self.presence.read(cx).presence_notice_text();
        card.child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_4()
                .border_t_1()
                .border_color(rgb(PICKER_BORDER))
                .pt_4()
                .child(controls)
                .child(self.camera_check(cx)),
        )
        .child(self.active_hours_setting(&page.active_hours, cx))
        .children(stay_signed_in)
        .children(notice.map(validation_notice))
        .child(model_license_line(cx))
    }

    /// Active hours switch, and the start and end while it is on.
    fn active_hours_setting(&self, form: &NumberForm<4>, cx: &mut Context<Self>) -> Div {
        let hours = self.config.camera_sleep.active_hours;
        let switch = SettingSwitch {
            id: "active-hours-switch",
            label: "Active hours",
            on: hours.is_some(),
            set: |picker, on, cx| {
                let hours = on.then(|| picker.presence.read(cx).last_active_hours());
                picker.change_camera_sleep(move |settings| settings.active_hours = hours, cx);
            },
        };
        let setting = picker_column().gap_2().child(switch.row(cx));
        let Some(ActiveHours { start, end }) = hours else {
            return setting.child(settings_help(
                "Keep the screen always on during part of the day. At other times, the camera turns it on and off.",
            ));
        };
        let next_day = if end < start { " the next day" } else { "" };
        let save = button("save-active-hours", "Save hours", ButtonTone::Primary)
            .on_click(cx.listener(|picker, _, _, cx| picker.save_active_hours(cx)));
        setting
            .child(settings_help(format!(
                "The screen is always on from {start} to {end}{next_day}, and the camera is off. At other times, the camera turns the screen on and off.",
            )))
            .child(form.editor("Always on", save))
    }

    fn camera_choices(&self, cx: &mut Context<Self>) -> Option<Div> {
        let cameras = self.presence.read(cx).presence_cameras().to_vec();
        if cameras.is_empty() {
            return None;
        }
        let names: Vec<_> = cameras.iter().map(|camera| camera.name.as_str()).collect();
        let labels = camera_labels(&names);
        let saved = self.config.camera_sleep.camera.as_ref();
        // Without a saved camera, the app opens the first one.
        let used = saved.unwrap_or(&cameras[0].id);
        let buttons = cameras.iter().zip(labels).enumerate();
        let buttons = buttons.map(|(index, (camera, label))| {
            let id = camera.id.clone();
            let element = SharedString::from(format!("sleep-camera-{index}"));
            choice_button(element, label, camera.id == *used)
                .max_w_full()
                .on_click(cx.listener(move |picker, _, _, cx| {
                    let id = Some(id.clone());
                    picker.change_camera_sleep(move |settings| settings.camera = id.clone(), cx);
                }))
        });
        let buttons = wrapping_picker_row().children(buttons);
        Some(
            picker_column()
                .gap_2()
                .child(semibold("Camera"))
                .child(buttons),
        )
    }

    /// The newest camera frame and what the detector sees in it. It helps the user
    /// check the camera, its permission, and its view.
    fn camera_check(&self, cx: &App) -> Div {
        let presence = self.presence.read(cx);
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
        let frame = match presence.presence_preview_image() {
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
        let status = div()
            .min_h(px(CAMERA_STATUS_HEIGHT))
            .text_sm()
            .text_color(rgb(PICKER_MUTED))
            .children(presence.presence_status_text());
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
            .child(semibold("Camera check"))
            .child(frame)
            .child(status)
    }
}

fn settings_card(title: &'static str) -> Div {
    picker_column()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(rgb(PICKER_BORDER))
        .bg(rgb(PICKER_SURFACE))
        .p(px(CARD_PADDING))
        .child(semibold(title).text_size(px(18.)).line_height(px(24.)))
}

/// Credit line for the bundled person detector, with a link to its license.
fn model_license_line(cx: &mut Context<StatusPicker>) -> Div {
    let link = div()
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
        .on_click(cx.listener(|picker, _, _, cx| {
            // The fullscreen dashboard would cover the browser.
            if picker.status_fullscreen {
                cx.emit(StatusPickerEvent::ToggleFullscreen);
            }
            cx.open_url(YOLOX_LICENSE_URL);
        }));
    settings_help("Uses YOLOX-Nano by Megvii.")
        .flex()
        .flex_wrap()
        .gap_1()
        .child(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_time_is_ten_seconds_to_one_day() {
        for (fields, seconds) in [
            ([1, 35], Some(95)),
            ([0, 10], Some(10)),
            ([1440, 0], Some(86_400)),
            ([0, 9], None),
            ([1440, 1], None),
        ] {
            assert_eq!(timeout_seconds(fields).map(NonZeroU32::get), seconds);
        }
    }

    #[test]
    fn active_hours_can_end_the_next_day_and_reject_equal_times() {
        let hours = active_hours([22, 0, 6, 30]).unwrap();
        assert_eq!(
            [hours.start, hours.end].map(|time| time.to_string()),
            ["22:00", "06:30"]
        );
        assert_eq!(active_hours([8, 0, 8, 0]), None);
    }

    #[test]
    fn camera_labels_number_repeated_names() {
        assert_eq!(
            camera_labels(&["Webcam", "Webcam", "Webcam (2)", "Webcam", "Front"]),
            ["Webcam", "Webcam (3)", "Webcam (2)", "Webcam (4)", "Front"]
        );
    }
}
