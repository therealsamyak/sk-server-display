use gpui::{Context, Div, FontWeight, KeyDownEvent, Role, Stateful, div, prelude::*, px};

use crate::{
    dashboard::elements::{centered_row, status_text},
    fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::PLAIN_STATUS_STYLE,
};

use super::super::{StatusTheme, StatusView, layout::StatusControls};
use super::StatusUpdateDialog;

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
        let (title, detail, close_label) = match dialog {
            StatusUpdateDialog::Available(update) => (
                format!("Version {} is available", update.version),
                Some("Download the build for this device and restart the app.".into()),
                Some("Cancel"),
            ),
            StatusUpdateDialog::Downloading => ("Downloading update…".into(), None, None),
            StatusUpdateDialog::Reloading => ("Reloading app…".into(), None, None),
            StatusUpdateDialog::Notice(title, detail) => {
                ((*title).into(), detail.clone(), Some("OK"))
            }
        };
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
                        if matches!(view.update_dialog, Some(StatusUpdateDialog::Available(_))) {
                            let focus = &view.update_focus;
                            let next = if focus.close.is_focused(window) {
                                &focus.install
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
                            .when(
                                matches!(dialog, StatusUpdateDialog::Available(_)),
                                |actions| {
                                    actions.child(
                                        controls
                                            .control_button(
                                                "install-update",
                                                "Update and restart",
                                                cx.listener(|view, _, window, cx| {
                                                    view.install_release(window, cx)
                                                }),
                                            )
                                            .track_focus(&self.update_focus.install)
                                            .focus_visible(|style| style.border_color(theme.text()))
                                            .h(px(44.))
                                            .border_color(theme.info().opacity(0.65))
                                            .text_color(theme.text()),
                                    )
                                },
                            )
                    })),
            )
    }
}
