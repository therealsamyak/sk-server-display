//! Local image fields, panel options and preview action.

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, rgb,
};

use super::super::{
    ButtonTone, PICKER_BORDER, PICKER_SURFACE, button, controls::settings_help, picker_column,
    picker_scroll_bar, selected_tone, wrapping_picker_row,
};
use super::{
    PanelAppearance, PanelPlacement, StatusPicker, StatusPickerEvent, WallpaperImportForm,
};

impl StatusPicker {
    /// Render the import fields and the action to preview their combined effect.
    pub(in super::super) fn import_editor(&self, cx: &mut Context<Self>) -> Div {
        let Some(form) = &self.import else {
            return div();
        };
        let placements = [
            (PanelPlacement::Bottom, "Bottom"),
            (PanelPlacement::Left, "Left"),
            (PanelPlacement::Right, "Right"),
            (PanelPlacement::Split, "Split"),
        ];
        let appearances = [
            (PanelAppearance::Glass, "Glass"),
            (PanelAppearance::Opaque, "Opaque"),
        ];
        picker_column()
            .min_h_0()
            .flex_1()
            .child(
                div()
                    .id("wallpaper-editor-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.form_scroll)
                    .p_5()
                    .child(
                        picker_column()
                            .w_full()
                            .max_w(px(680.))
                            .mx_auto()
                            .gap_5()
                            .p_5()
                            .rounded_md()
                            .border_1()
                            .border_color(rgb(PICKER_BORDER))
                            .bg(rgb(PICKER_SURFACE))
                            .child(
                                picker_column()
                                    .gap_4()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).text_lg().child("Local image"))
                                    .child(
                                        field_label("Image file")
                                            .child(form.path.clone())
                                            .child(
                                                button(
                                                    "browse-wallpaper",
                                                    "Browse local files…",
                                                    ButtonTone::Normal,
                                                )
                                                .on_click(cx.listener(|_, _, _, cx| {
                                                    cx.emit(StatusPickerEvent::Browse)
                                                })),
                                            )
                                            .child(settings_help(
                                                "Choose a PNG or JPEG, or enter its path. Keep the file at this location.",
                                            )),
                                    )
                                    .child(field_label("Wallpaper name").child(form.name.clone())),
                            )
                            .child(
                                picker_column()
                                    .gap_4()
                                    .border_t_1()
                                    .border_color(rgb(PICKER_BORDER))
                                    .pt_5()
                                    .child(div().font_weight(FontWeight::SEMIBOLD).text_lg().child("Status panel"))
                                    .child(settings_help("Choose where the status panel appears and how it looks."))
                                    .child(field_label("Placement").child(import_options(
                                        "panel-placement",
                                        placements,
                                        form.placement,
                                        |form| &mut form.placement,
                                        cx,
                                    )))
                                    .child(field_label("Appearance").child(import_options(
                                        "panel-appearance",
                                        appearances,
                                        form.appearance,
                                        |form| &mut form.appearance,
                                        cx,
                                    ))),
                            ),
                    ),
            )
            .child(picker_scroll_bar("import-scroll-bar", &self.form_scroll))
            // Keep the action visible when tabbing through a short window.
            .child(
                div().flex_none().border_t_1().border_color(rgb(PICKER_BORDER)).px_5().py_3()
                    .child(div().flex().w_full().max_w(px(680.)).mx_auto().justify_end().child(
                        button("preview-import", "Preview wallpaper", ButtonTone::Primary)
                            .on_click(cx.listener(|picker, _, _, cx| picker.preview_import(cx))),
                    )),
            )
    }
}

fn import_options<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, &'static str)>,
    selected: T,
    field: fn(&mut WallpaperImportForm) -> &mut T,
    cx: &mut Context<StatusPicker>,
) -> Div {
    wrapping_picker_row().children(options.into_iter().map(|(value, label)| {
        let selected = value == selected;
        button(
            (gpui::ElementId::from(id), label),
            label,
            selected_tone(selected),
        )
        .aria_selected(selected)
        .on_click(cx.listener(move |picker, _, _, cx| {
            if let Some(form) = &mut picker.import {
                *field(form) = value;
                cx.notify();
            }
        }))
    }))
}

fn field_label(label: &'static str) -> Div {
    picker_column().gap_2().child(div().child(label))
}
