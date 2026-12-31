//! Buttons, headings, cards, switches and number fields of the Settings pages.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, BoxShadow, Context, Div, ElementId, Entity, FontWeight, ObjectFit,
    RenderImage, Role, ScrollHandle, SharedString, Stateful, StyledImage as _, Toggled, div, img,
    prelude::*, px, rgb,
};

use super::{
    StatusPicker,
    input::{InputKind, PickerInput},
};
use crate::scroll_bar::{ScrollBarShape, scroll_bar};

pub(super) const PICKER_BG: u32 = 0x10151e;
pub(super) const PICKER_SURFACE: u32 = 0x1a2330;
pub(super) const PICKER_HOVER: u32 = 0x2a394a;
pub(super) const PICKER_SELECTED: u32 = 0x203e54;
pub(super) const PICKER_BORDER: u32 = 0x364454;
pub(super) const PICKER_TEXT: u32 = 0xe8edf2;
pub(super) const PICKER_MUTED: u32 = 0xa3b3c4;
pub(super) const PICKER_FOCUS: u32 = 0x8dd6ff;
pub(super) const PICKER_ERROR: u32 = 0xffb3ab;

const SWITCH_WIDTH: f32 = 44.;
const SWITCH_HEIGHT: f32 = 24.;
const SWITCH_KNOB: f32 = 18.;

/// Bar in the margin at the right of a Settings page, or of a list in it.
pub(super) fn picker_scroll_bar(id: &'static str, scroll: &ScrollHandle) -> impl IntoElement {
    let shape = ScrollBarShape {
        offset: px(-8.),
        width: px(4.),
        min_height: px(24.),
    };
    scroll_bar(id, scroll, shape, rgb(PICKER_MUTED).into())
}

/// Part of a page that scrolls in the space that is left.
pub(super) fn scroll_area(id: &'static str, scroll: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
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

pub(super) fn semibold(label: &'static str) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(label)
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonTone {
    Normal,
    Selected,
    Primary,
    Disabled,
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: ButtonTone,
) -> Stateful<Div> {
    let label = label.into();
    let (background, ink, border, hover) = match tone {
        ButtonTone::Normal => (PICKER_SURFACE, PICKER_TEXT, PICKER_BORDER, PICKER_HOVER),
        ButtonTone::Selected => (PICKER_SELECTED, PICKER_FOCUS, PICKER_FOCUS, PICKER_HOVER),
        ButtonTone::Primary => (PICKER_FOCUS, PICKER_BG, PICKER_FOCUS, PICKER_TEXT),
        ButtonTone::Disabled => (PICKER_BG, PICKER_MUTED, PICKER_BORDER, PICKER_BG),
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
        .border_color(rgb(border))
        .bg(rgb(background))
        .text_color(rgb(ink))
        .text_sm()
        .px_3()
        .child(div().truncate().child(label))
        .when(tone != ButtonTone::Disabled, |button| {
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

/// Button that shows one choice of several.
pub(super) fn choice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let tone = if selected {
        ButtonTone::Selected
    } else {
        ButtonTone::Normal
    };
    button(id, label, tone).aria_selected(selected)
}

/// One on/off setting with its label.
pub(super) struct SettingSwitch {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) on: bool,
    /// Saves the new value.
    pub(super) set: fn(&mut StatusPicker, bool, &mut Context<StatusPicker>),
}

impl SettingSwitch {
    pub(super) fn row(self, cx: &mut Context<StatusPicker>) -> Div {
        let Self { id, label, on, set } = self;
        let inset = (SWITCH_HEIGHT - SWITCH_KNOB) / 2. - 1.;
        let (color, toggled, knob) = if on {
            let knob = SWITCH_WIDTH - SWITCH_KNOB - inset - 2.;
            ([PICKER_FOCUS; 2], Toggled::True, knob)
        } else {
            ([PICKER_BORDER, PICKER_BG], Toggled::False, inset)
        };
        let switch = div()
            .id(id)
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(toggled)
            .flex_none()
            .relative()
            .w(px(SWITCH_WIDTH))
            .h(px(SWITCH_HEIGHT))
            .rounded_full()
            .border_1()
            .border_color(rgb(color[0]))
            .bg(rgb(color[1]))
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| style.border_color(rgb(PICKER_TEXT)))
            .child(
                div()
                    .absolute()
                    .top(px(inset))
                    .left(px(knob))
                    .size(px(SWITCH_KNOB))
                    .rounded_full()
                    .bg(rgb(PICKER_TEXT)),
            )
            .on_click(cx.listener(move |picker, _, _, cx| {
                set(picker, !on, cx);
                cx.notify();
            }));
        picker_heading_row()
            .gap_4()
            .child(semibold(label).min_w_0())
            .child(switch)
    }
}

/// A setting that the user types as `N` numbers, such as minutes and seconds.
pub(super) struct NumberForm<const N: usize> {
    fields: [NumberField; N],
    problem: Option<&'static str>,
}

#[derive(Clone)]
struct NumberField {
    label: &'static str,
    limit: u32,
    input: Entity<PickerInput>,
}

impl<const N: usize> NumberForm<N> {
    /// Each field has a label, an upper limit and a value.
    pub(super) fn new(fields: [(&'static str, u32, u32); N], cx: &mut App) -> Self {
        Self {
            fields: fields.map(|(label, limit, value)| NumberField {
                label,
                limit,
                input: cx.new(|cx| {
                    PickerInput::new(label, "0", InputKind::Digits, value.to_string(), cx)
                }),
            }),
            problem: None,
        }
    }

    /// The typed setting. Shows the `hint` if `convert` does not accept it.
    pub(super) fn check<T>(
        &mut self,
        convert: fn([u32; N]) -> Option<T>,
        hint: &'static str,
        cx: &App,
    ) -> Option<T> {
        let numbers = self.fields.each_ref().map(|field| field.number(cx));
        let mut limits = self.fields.iter().map(|field| field.limit);
        let valid = numbers.iter().all(|number| limits.next() >= Some(*number));
        let setting = valid.then(|| convert(numbers)).flatten();
        self.problem = setting.is_none().then_some(hint);
        setting
    }

    pub(super) fn editor(&self, title: &'static str, save: Stateful<Div>) -> Div {
        picker_column()
            .gap_2()
            .child(semibold(title))
            .child(
                wrapping_picker_row()
                    .items_end()
                    .children(self.fields.iter().map(NumberField::editor))
                    .child(save),
            )
            .children(self.problem.map(validation_notice))
    }
}

impl NumberField {
    /// An empty field counts as zero. The field takes only digits, so another
    /// text that is not a `u32` is too large.
    fn number(&self, cx: &App) -> u32 {
        match self.input.read(cx).picker_input_text() {
            "" => 0,
            text => text.parse().unwrap_or(u32::MAX),
        }
    }

    fn editor(&self) -> Stateful<Div> {
        let step = |action: &'static str, glyph, change: fn(u32, u32) -> u32| {
            let field = self.clone();
            button(action, glyph, ButtonTone::Normal)
                .w(px(46.))
                .aria_label(format!("{action} {}", self.label.to_lowercase()))
                .on_click(move |_, _, cx| {
                    let value = change(field.number(cx).min(field.limit), 1).min(field.limit);
                    field.input.update(cx, |input, cx| {
                        input.set_picker_input(value.to_string(), cx);
                    });
                })
        };
        div()
            .id(self.label)
            .flex()
            .flex_col()
            .gap_1()
            .w(px(96.))
            .child(settings_help(self.label))
            .child(self.input.clone())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_1()
                    .child(step("Decrease", "−", u32::saturating_sub))
                    .child(step("Increase", "+", u32::saturating_add)),
            )
    }
}
