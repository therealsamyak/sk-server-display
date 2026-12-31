//! Buttons, headings, cards and numeric fields shared by every picker page.

use std::sync::Arc;

use gpui::{
    AppContext as _, BoxShadow, Context, Div, ElementId, Entity, FontWeight, ObjectFit,
    RenderImage, Role, ScrollHandle, SharedString, Stateful, StyledImage as _, Window, div, img,
    prelude::*, px, rgb,
};

use super::{
    PICKER_BG, PICKER_BORDER, PICKER_ERROR, PICKER_FOCUS, PICKER_HOVER, PICKER_MUTED,
    PICKER_SELECTED, PICKER_SURFACE, PICKER_TEXT, StatusPicker, input::PickerInput,
};
use crate::scroll_bar::{ScrollBarShape, scroll_bar};

/// Bar in the margin at the right of a Settings page, or of a list in it.
pub(super) fn picker_scroll_bar(id: &'static str, scroll: &ScrollHandle) -> impl IntoElement {
    let shape = ScrollBarShape {
        offset: px(-8.),
        width: px(4.),
        min_height: px(24.),
    };
    scroll_bar(id, scroll, shape, rgb(PICKER_MUTED).into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonTone {
    Normal,
    Selected,
    Primary,
    Disabled,
}

impl StatusPicker {
    pub(super) fn duration_editor<'a>(
        title: &'static str,
        fields: impl IntoIterator<Item = (&'a Entity<PickerInput>, (&'static str, u32))>,
        (save, validation): (Stateful<Div>, Option<&'static str>),
        cx: &mut Context<Self>,
    ) -> Div {
        picker_column()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                wrapping_picker_row()
                    .items_end()
                    .children(
                        fields.into_iter().map(|(input, (label, limit))| {
                            Self::number_field(input, label, limit, cx)
                        }),
                    )
                    .child(save),
            )
            .children(validation.map(validation_notice))
    }

    fn number_field(
        input: &Entity<PickerInput>,
        label: &'static str,
        limit: u32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(label)
            .flex()
            .flex_col()
            .gap_1()
            .w(px(96.))
            .child(div().text_sm().text_color(rgb(PICKER_MUTED)).child(label))
            .child(input.clone())
            .child(
                div().flex().justify_between().gap_1().children(
                    [("Decrease", "−"), ("Increase", "+")]
                        .into_iter()
                        .map(|(action, glyph)| {
                            let field = input.clone();
                            button(action, glyph, ButtonTone::Normal)
                                .w(px(46.))
                                .aria_label(format!("{action} {}", label.to_lowercase()))
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    field.update(cx, |field, cx| {
                                        let previous =
                                            bounded_input(field.picker_input_text(), limit);
                                        let value = if glyph == "+" {
                                            previous.saturating_add(1)
                                        } else {
                                            previous.saturating_sub(1)
                                        }
                                        .min(limit);
                                        field.set_picker_input(value.to_string(), window, cx);
                                    });
                                }))
                        }),
                ),
            )
    }
}

pub(super) fn picker_column() -> Div {
    div().flex().flex_col()
}

pub(super) fn wrapping_picker_row() -> Div {
    div().flex().flex_wrap().gap_2()
}

pub(super) fn picker_heading_row() -> Div {
    div().flex().items_center().justify_between().gap_2()
}

pub(super) fn wallpaper_grid(columns: u16) -> Div {
    div().grid().grid_cols(columns).gap_3()
}

pub(super) fn wallpaper_card() -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(rgb(PICKER_BORDER))
        .bg(rgb(PICKER_SURFACE))
}

pub(super) fn wallpaper_thumbnail(image: &Arc<RenderImage>) -> impl IntoElement {
    img(image.clone()).size_full().object_fit(ObjectFit::Cover)
}

pub(super) fn numeric_inputs<const N: usize>(
    fields: [(&'static str, u32); N],
    cx: &mut Context<StatusPicker>,
) -> [Entity<PickerInput>; N] {
    fields.map(|(label, _)| cx.new(|cx| PickerInput::new(label, "0", true, cx)))
}

pub(super) fn write_numeric_inputs<const N: usize>(
    fields: &[Entity<PickerInput>; N],
    values: [u32; N],
    window: &Window,
    cx: &mut Context<StatusPicker>,
) {
    for (field, value) in fields.iter().zip(values) {
        field.update(cx, |field, cx| {
            field.set_picker_input(value.to_string(), window, cx)
        });
    }
}

fn bounded_input(text: &str, limit: u32) -> u32 {
    match text.parse::<u32>() {
        Ok(value) => value.min(limit),
        Err(error) if *error.kind() == std::num::IntErrorKind::PosOverflow => limit,
        Err(_) => 0,
    }
}

pub(super) fn read_numeric_input(text: &str) -> Option<u32> {
    if text.is_empty() {
        Some(0)
    } else {
        text.parse().ok()
    }
}

pub(super) fn artwork_status(label: &'static str) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .bg(rgb(PICKER_BG))
                .text_color(rgb(PICKER_MUTED))
                .text_xs()
                .rounded_md()
                .px_2()
                .py_1()
                .child(label),
        )
}

pub(super) fn picker_heading(label: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .max_w_full()
        .truncate()
        .text_size(px(24.))
        .line_height(px(30.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

pub(super) fn validation_notice(label: impl Into<SharedString>) -> Div {
    div().text_color(rgb(PICKER_ERROR)).child(label.into())
}

pub(super) fn settings_help(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .text_color(rgb(PICKER_MUTED))
        .child(text.into())
}

pub(super) const fn selected_tone(selected: bool) -> ButtonTone {
    if selected {
        ButtonTone::Selected
    } else {
        ButtonTone::Normal
    }
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: ButtonTone,
) -> Stateful<Div> {
    let label = label.into();
    let (background, ink) = match tone {
        ButtonTone::Normal => (PICKER_SURFACE, PICKER_TEXT),
        ButtonTone::Selected => (PICKER_SELECTED, PICKER_FOCUS),
        ButtonTone::Primary => (PICKER_FOCUS, PICKER_BG),
        ButtonTone::Disabled => (PICKER_BG, PICKER_MUTED),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .h(px(44.))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_md()
        .border_1()
        .border_color(rgb(match tone {
            ButtonTone::Selected | ButtonTone::Primary => PICKER_FOCUS,
            _ => PICKER_BORDER,
        }))
        .bg(rgb(background))
        .text_color(rgb(ink))
        .text_sm()
        .px_3()
        .child(div().truncate().child(label))
        .when(tone != ButtonTone::Disabled, |button| {
            let hover = if tone == ButtonTone::Primary {
                PICKER_TEXT
            } else {
                PICKER_HOVER
            };
            button
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .hover(move |style| style.bg(rgb(hover)))
                .focus_visible(|style| {
                    style.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), rgb(PICKER_TEXT).into())
                            .spread_radius(px(2.)),
                    ])
                })
        })
}
