//! Shared GPUI elements for dashboard panels and overlays.

use gpui::{
    Bounds, Canvas, Div, Hsla, Pixels, Role, ScrollHandle, Stateful, Window, canvas, div,
    prelude::*, relative,
};

use super::theme::{Scale, StatusTheme, threshold_color};
use crate::scroll_bar::ScrollBarShape;

/// Row with vertically centered children.
pub(super) fn centered_row() -> Div {
    div().flex().items_center()
}

pub(super) fn status_column() -> Div {
    div().flex().flex_col()
}

pub(super) fn status_text(size: Pixels, color: Hsla) -> Div {
    div().text_size(size).text_color(color)
}

pub(super) fn colored(color: Hsla, content: impl IntoElement) -> Div {
    div().text_color(color).child(content)
}

/// Text that takes the rest of its row and ends with an ellipsis.
pub(super) fn rest_of_row(text: impl IntoElement) -> Div {
    div().flex_1().min_w_0().truncate().child(text)
}

/// End-aligned cell with a fixed width.
pub(super) fn end_cell(width: Pixels) -> Div {
    div().w(width).flex_none().flex().justify_end()
}

/// Canvas that only paints.
pub(super) fn painted(paint: impl FnOnce(Bounds<Pixels>, &mut Window) + 'static) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| paint(bounds, window),
    )
}

/// The rest of a column, which scrolls.
pub(super) fn scroll_area(id: &'static str, scroll: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
}

/// Scroll bar in the space at the right of an area, this far from it.
pub(super) fn dashboard_scroll_bar(s: Scale, offset: f32) -> ScrollBarShape {
    ScrollBarShape {
        offset: s(offset),
        width: s(3.),
        min_height: s(24.),
    }
}

/// Meter of a used fraction. Without a reading it is empty.
pub(super) fn usage_meter(theme: StatusTheme, height: Pixels, fraction: Option<f32>) -> Div {
    let fraction = fraction.unwrap_or(0.).clamp(0., 1.);
    let bar = || div().h(height).rounded(height / 2.);
    bar().flex_1().bg(theme.track()).child(
        bar()
            .w(relative(fraction))
            .bg(threshold_color(theme, fraction)),
    )
}

/// A label, a meter and a value. Label and value have a design width.
pub(super) fn meter_row(s: Scale, label: (f32, Div), meter: Div, value: (f32, Div)) -> Div {
    centered_row()
        .child(label.1.w(s(label.0)).flex_none())
        .child(meter)
        .child(end_cell(s(value.0)).child(value.1))
}

/// Centered text in place of missing data, with the error that explains it.
pub(super) fn missing_data_note(
    s: Scale,
    theme: StatusTheme,
    text: &'static str,
    error: Option<&str>,
) -> Div {
    let error = error.map(|error| {
        status_text(s(13.), theme.faint())
            .max_w_full()
            .child(error.to_owned())
    });
    status_column()
        .flex_1()
        .justify_center()
        .gap(s(4.))
        .child(status_text(s(16.), theme.muted()).child(text))
        .children(error)
}

pub(super) fn panel_button(s: Scale, id: &'static str, height: f32) -> Stateful<Div> {
    centered_row()
        .id(id)
        .role(Role::Button)
        .flex_none()
        .h(s(height))
        .px(s(8.))
        .text_size(s(13.))
        .cursor_pointer()
}

/// Add the panel border and hover fill to a panel button.
pub(super) fn outlined_panel_button(
    button: Stateful<Div>,
    theme: StatusTheme,
    radius: Pixels,
) -> Stateful<Div> {
    button
        .rounded(radius)
        .border_1()
        .border_color(theme.panel_border())
        .hover(move |button| button.bg(theme.track()))
}
