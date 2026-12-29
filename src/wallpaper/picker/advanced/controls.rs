use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, InteractiveElement, ObjectFit, ParentElement, RenderImage, Role,
    Stateful, StatefulInteractiveElement, Styled, StyledImage as _, Toggled, div, img, px, rgb,
};

use super::super::{
    PICKER_BG, PICKER_BORDER, PICKER_FOCUS, PICKER_MUTED, PICKER_SURFACE, PICKER_TEXT,
    StatusPicker, StatusPickerEvent, picker_column,
};

/// Upstream license of the bundled YOLOX-Nano model, pinned to the copied commit.
const YOLOX_LICENSE_URL: &str = "https://github.com/Megvii-BaseDetection/YOLOX/blob/6ddff4824372906469a7fae2dc3206c7aa4bbaee/LICENSE";
const SETTINGS_CARD_PADDING: f32 = 16.;
/// Limit line length and keep switches near their labels.
pub(super) const SETTINGS_CARD_WIDTH: f32 = 640. + 2. * (SETTINGS_CARD_PADDING + 1.);
const CAMERA_CHECK_WIDTH: f32 = 256.;
const SWITCH_WIDTH: f32 = 44.;
const SWITCH_HEIGHT: f32 = 24.;
/// Reserve two lines for the changing camera status.
const CAMERA_STATUS_HEIGHT: f32 = 40.;
const SWITCH_KNOB: f32 = 18.;

pub(super) fn settings_card(title: &'static str) -> Div {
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

pub(super) fn settings_switch_row(label: &'static str, switch: Stateful<Div>) -> Div {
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

/// On/off switch. Add the click handler at the call site.
pub(super) fn settings_switch(id: &'static str, label: &'static str, on: bool) -> Stateful<Div> {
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
pub(super) fn camera_check(status: Option<String>, preview: Option<Arc<RenderImage>>) -> Div {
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
pub(super) fn model_license_line(cx: &mut Context<StatusPicker>) -> Div {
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
                .on_click(cx.listener(|picker, _, _, cx| {
                    // The fullscreen dashboard would cover the browser.
                    if picker.status_fullscreen {
                        cx.emit(StatusPickerEvent::ToggleFullscreen);
                    }
                    cx.open_url(YOLOX_LICENSE_URL);
                })),
        )
}
