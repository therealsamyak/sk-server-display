//! Shared GPUI elements for dashboard panels and overlays.

use gpui::{
    Div, Hsla, InteractiveElement as _, ParentElement as _, Pixels, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, relative,
};

use super::status_theme::StatusTheme;

/// Row with vertically centered children.
pub(super) fn centered_row() -> Div {
    div().flex().items_center()
}

/// Vertical stack of dashboard elements.
pub(super) fn status_column() -> Div {
    div().flex().flex_col()
}

/// Dashboard text container with its size and color.
pub(super) fn status_text(size: Pixels, color: Hsla) -> Div {
    div().text_size(size).text_color(color)
}

/// Fixed-width row with content aligned to the end.
pub(super) fn end_cell(width: Pixels) -> Div {
    div().w(width).flex().justify_end()
}

/// Meter track and fill. The caller supplies the clamped fraction and fill color.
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
                .w(relative(fraction))
                .bg(color),
        )
}

/// Base button for controls inside a dashboard panel.
pub(super) fn panel_button(
    s: super::status_theme::Scale,
    id: &'static str,
    height: f32,
) -> Stateful<Div> {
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
