use gpui::{
    Context, Div, FontWeight, InteractiveElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};

use super::super::{
    ButtonTone, PICKER_BORDER, PICKER_ERROR, button, controls::settings_help, picker_column,
    selected_tone, wrapping_picker_row,
};
use super::controls::{
    SETTINGS_CARD_WIDTH, camera_check, model_license_line, settings_card, settings_switch,
    settings_switch_row,
};
use super::{
    ACTIVE_HOURS_FIELDS, PRESENCE_TIMEOUT_FIELDS, StatusPicker, StatusPickerEvent,
    presence_camera_labels, presence_camera_selected,
};
use crate::config::{ActiveHours, CameraSleepConfig};
use crate::platform::{CAN_HIDE_APP_ICON, PresenceCameraChoice, stay_signed_in_supported};

/// Fits both timeout inputs and Save side by side before the columns stack.
const SLEEP_CONTROLS_WIDTH: f32 = 320.;

impl StatusPicker {
    /// Advanced page: Sleep, Updates, the app icon switch where the platform
    /// supports it, and Refresh and Reload.
    pub(in super::super) fn advanced_page(&self, cx: &mut Context<Self>) -> Div {
        let content = div()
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
                    .when(self.updates.check, |page| {
                        page.child(self.updates_section(cx))
                    })
                    .when(CAN_HIDE_APP_ICON, |page| {
                        page.child(self.app_icon_section(cx))
                    })
                    .child(Self::refresh_section(cx)),
            );
        div().flex().flex_1().min_w_0().min_h_0().child(content)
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
                        "The screen turns on when people are detected nearby and off after everyone leaves. While the camera is on, Stay awake has no effect.",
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
                    .child(self.active_hours_section(settings.active_hours, cx))
                    .when(stay_signed_in_supported(), |section| {
                        section.child(Self::stay_signed_in_switch(settings.stay_signed_in, cx))
                    })
                    .children(notice.map(|notice| {
                        div()
                            .id("sleep-notice")
                            .text_color(rgb(PICKER_ERROR))
                            .child(notice)
                    }))
                    .child(model_license_line(cx))
            })
    }

    /// Active hours switch, and the start and end while it is on.
    fn active_hours_section(&self, hours: Option<ActiveHours>, cx: &mut Context<Self>) -> Div {
        let label = "Active hours";
        let help = if let Some(hours) = hours {
            format!(
                "The screen is always on from {} to {}{}, and the camera is off. At other times, the camera turns the screen on and off.",
                hours.start,
                hours.end,
                if hours.end < hours.start {
                    " the next day"
                } else {
                    ""
                },
            )
        } else {
            "Keep the screen always on during part of the day. At other times, the camera turns it on and off.".into()
        };
        picker_column()
            .gap_2()
            .child(settings_switch_row(
                label,
                settings_switch("active-hours-switch", label, hours.is_some()).on_click(
                    cx.listener(|picker, _, window, cx| {
                        picker.toggle_active_hours(window, cx);
                    }),
                ),
            ))
            .child(settings_help(help))
            .when(hours.is_some(), |section| {
                section.child(Self::duration_editor(
                    "Always on",
                    self.active_hours.iter().zip(ACTIVE_HOURS_FIELDS),
                    (
                        button("save-active-hours", "Save hours", ButtonTone::Primary).on_click(
                            cx.listener(|picker, _, window, cx| {
                                picker.save_active_hours(window, cx);
                            }),
                        ),
                        self.active_hours_validation,
                    ),
                    cx,
                ))
            })
    }

    fn stay_signed_in_switch(enabled: bool, cx: &mut Context<Self>) -> Div {
        let label = "Stay signed in";
        picker_column()
            .gap_2()
            .child(settings_switch_row(
                label,
                settings_switch("stay-signed-in-switch", label, enabled)
                    .on_click(cx.listener(|picker, _, _, cx| picker.toggle_stay_signed_in(cx))),
            ))
            .child(settings_help(
                "The computer does not lock while the camera has the screen off. Anyone the camera sees can then use it.",
            ))
    }

    /// Release candidate switch.
    fn updates_section(&self, cx: &mut Context<Self>) -> Div {
        let label = "Get release candidates";
        let enabled = self.updates.release_candidates;
        settings_card("Updates")
            .child(settings_switch_row(
                label,
                settings_switch("release-candidates-switch", label, enabled).on_click(cx.listener(
                    move |picker, _, _, cx| {
                        picker.updates.release_candidates = !enabled;
                        cx.emit(StatusPickerEvent::SaveReleaseCandidates { enabled: !enabled });
                        cx.notify();
                    },
                )),
            ))
            .child(settings_help(
                "Offers new versions early, before their final release. They can have more problems.",
            ))
    }

    /// Refresh and Reload, in case the dashboard misses a change.
    fn refresh_section(cx: &mut Context<Self>) -> Div {
        let row = |id, label, help, event: fn() -> StatusPickerEvent| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(settings_help(help).min_w_0())
                .child(
                    button(id, label, ButtonTone::Normal)
                        .min_w(px(84.))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event()))),
                )
        };
        settings_card("Refresh and reload")
            .child(row(
                "refresh-dashboard",
                "Refresh",
                "Reads the configuration file and all cards again.",
                || StatusPickerEvent::Refresh,
            ))
            .child(row(
                "reload-app",
                "Reload",
                "Starts the dashboard again.",
                || StatusPickerEvent::Reload,
            ))
    }

    fn app_icon_section(&self, cx: &mut Context<Self>) -> Div {
        let label = "Hide app icon";
        let hidden = self.app_icon_hidden;
        settings_card("App icon")
            .child(settings_switch_row(
                label,
                settings_switch("hide-app-icon-switch", label, hidden).on_click(cx.listener(
                    move |picker, _, _, cx| {
                        picker.app_icon_hidden = !hidden;
                        cx.emit(StatusPickerEvent::SaveAppIcon { hidden: !hidden });
                        cx.notify();
                    },
                )),
            ))
            .child(settings_help(
                "Removes the app from the Dock or the taskbar while it is open.",
            ))
    }

    fn camera_choices(
        &self,
        settings: &CameraSleepConfig,
        cameras: &[PresenceCameraChoice],
        cx: &mut Context<Self>,
    ) -> Div {
        let names: Vec<_> = cameras.iter().map(|camera| camera.name.as_str()).collect();
        let buttons = cameras
            .iter()
            .zip(presence_camera_labels(&names))
            .enumerate()
            .map(|(index, (camera, label))| {
                let selected =
                    presence_camera_selected(settings.camera.as_deref(), index, &camera.id);
                let id = camera.id.clone();
                button(
                    SharedString::from(format!("sleep-camera-{index}")),
                    label,
                    selected_tone(selected),
                )
                .max_w_full()
                .aria_selected(selected)
                .on_click(cx.listener(move |picker, _, _, cx| {
                    let id = id.clone();
                    picker.change_camera_sleep(
                        move |settings| settings.camera = Some(id.clone()),
                        cx,
                    );
                }))
            });
        picker_column()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Camera"))
            .child(wrapping_picker_row().children(buttons))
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
