//! Shared GPUI elements for dashboard panels and overlays.

use gpui::{
    Div, Hsla, InteractiveElement as _, ParentElement as _, Pixels, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, relative,
};

use super::theme::{Scale, StatusTheme};
use crate::scroll_bar::ScrollBarShape;

/// Row with vertically centered children.
pub(super) fn centered_row() -> Div {
    div().flex().items_center()
}

/// Scroll bar in the space at the right of an area, this far from it.
pub(super) fn dashboard_scroll_bar(s: Scale, offset: f32) -> ScrollBarShape {
    ScrollBarShape {
        offset: s(offset),
        width: s(3.),
        min_height: s(24.),
    }
}

pub(super) fn status_column() -> Div {
    div().flex().flex_col()
}

pub(super) fn status_text(size: Pixels, color: Hsla) -> Div {
    div().text_size(size).text_color(color)
}

/// End-aligned row with a preferred width. Use `flex_none` to prevent shrinking.
pub(super) fn end_cell(width: Pixels) -> Div {
    div().w(width).flex().justify_end()
}

/// Meter track and fill. The fill fraction is clamped to `0..=1`.
pub(super) fn status_meter(theme: StatusTheme, height: Pixels, fraction: f32, color: Hsla) -> Div {
    div()
        .flex_1()
        .h(height)
        .rounded(height / 2.)
        .bg(theme.track())
        .child(
            div()
                .h_full()
                .rounded(height / 2.)
                .w(relative(fraction.clamp(0., 1.)))
                .bg(color),
        )
}

pub(super) fn panel_button(s: super::theme::Scale, id: &'static str, height: f32) -> Stateful<Div> {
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
