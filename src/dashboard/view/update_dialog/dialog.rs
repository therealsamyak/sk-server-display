use gpui::{Context, Div, FontWeight, KeyDownEvent, Role, Stateful, div, prelude::*, px};

use crate::{
    dashboard::elements::{centered_row, status_text},
    fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::PLAIN_STATUS_STYLE,
};

use super::super::{StatusTheme, StatusView, layout::StatusControls};
use super::{StatusUpdateDialog, UpdateDialogText};

impl StatusView {
    pub(in super::super) fn render_update_dialog(
        &self,
        dialog: &StatusUpdateDialog,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = StatusTheme(PLAIN_STATUS_STYLE.palette);
        let controls = StatusControls {
            s: &px,
            theme,
            button_width: None,
        };
        let UpdateDialogText {
            title,
            detail,
            close_label,
            action_label,
        } = dialog.update_dialog_text();
        div()
            .id("update-dialog")
            .role(Role::Dialog)
            .aria_label(title.clone())
            .track_focus(&self.update_focus.dialog)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    // The dashboard's Escape binding is off while Settings is open.
                    "escape" => view.close_update_dialog(cx),
                    // With two buttons at most, Tab and Shift-Tab both pick the other.
                    "tab" => {
                        let has_action = |dialog: &StatusUpdateDialog| {
                            dialog.update_dialog_text().action_label.is_some()
                        };
                        if view.update_dialog.as_ref().is_some_and(has_action) {
                            let focus = &view.update_focus;
                            let next = if focus.close.is_focused(window) {
                                &focus.action
                            } else {
                                &focus.close
                            };
                            next.focus(window, cx);
                        }
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(theme.background().opacity(0.68))
            .font_family(STATUS_SANS_FONT_FAMILY)
            .text_color(theme.text())
            .child(
                div()
                    .w_full()
                    .max_w(px(480.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.panel_border())
                    .bg(theme.background())
                    .child(
                        div()
                            .text_size(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .children(detail.map(|text| status_text(px(15.), theme.muted()).child(text)))
                    .children(close_label.map(|label| {
                        centered_row()
                            .justify_end()
                            .gap_2()
                            .child(
                                controls
                                    .control_button(
                                        "close-update-dialog",
                                        label,
                                        cx.listener(|view, _, _, cx| view.close_update_dialog(cx)),
                                    )
                                    .track_focus(&self.update_focus.close)
                                    .focus_visible(|style| style.border_color(theme.text()))
                                    .h(px(44.)),
                            )
                            .children(action_label.map(|label| {
                                controls
                                    .control_button(
                                        "confirm-update-dialog",
                                        label,
                                        cx.listener(|view, _, window, cx| {
                                            view.confirm_update_dialog(window, cx)
                                        }),
                                    )
                                    .track_focus(&self.update_focus.action)
                                    .focus_visible(|style| style.border_color(theme.text()))
                                    .h(px(44.))
                                    .border_color(theme.info().opacity(0.65))
                                    .text_color(theme.text())
                            }))
                    })),
            )
    }
}
