use gpui::{Context, Div, FontWeight, div, prelude::*, px};

use crate::{
    dashboard::status_elements::{centered_row, status_text},
    status_fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::plain_status_style,
};

use super::super::{StatusTheme, StatusView, status_view_layout::StatusControls};
use super::StatusUpdateDialog;

impl StatusView {
    pub(in super::super) fn render_update_dialog(
        &self,
        dialog: &StatusUpdateDialog,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = StatusTheme(plain_status_style().palette);
        let controls = StatusControls { s: &px, theme };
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
                                                cx.listener(|view, _, _, cx| {
                                                    view.install_release(cx)
                                                }),
                                            )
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
