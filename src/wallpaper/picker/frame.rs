//! Dialog frame around the picker pages: header, tabs and keyboard handling.

use gpui::{
    Context, Div, FontWeight, KeyDownEvent, Render, Role, Window, div, prelude::*, px, rgb, rgba,
};

use super::{
    ButtonTone, PICKER_BG, PICKER_BORDER, PICKER_MUTED, PICKER_TEXT, PickerPage, StatusPicker,
    StatusPickerEvent, button, picker_column, picker_heading, picker_heading_row, selected_tone,
    validation_notice, wrapping_picker_row,
};
use crate::fonts::STATUS_SANS_FONT_FAMILY;

const PICKER_TABS: [(PickerPage, &str, &str); 4] = [
    (PickerPage::Presets, "presets-tab", "Presets"),
    (PickerPage::Slideshows, "slideshows-tab", "Slideshows"),
    (PickerPage::Styles, "styles-tab", "Wallpapers"),
    (PickerPage::Advanced, "advanced-tab", "Advanced"),
];

impl StatusPicker {
    fn picker_header(&self, cx: &mut Context<Self>) -> Div {
        let title = if self.page == PickerPage::Import {
            let editing = self.import.as_ref().is_some_and(|form| form.is_edit());
            picker_heading(if editing {
                "Edit wallpaper"
            } else {
                "Import wallpaper"
            })
        } else {
            wrapping_picker_row()
                .items_center()
                .gap_5()
                .child(picker_heading("Settings"))
                .child(self.picker_tabs(cx))
        };
        let actions = wrapping_picker_row()
            .when(self.page == PickerPage::Styles, |actions| {
                actions.child(
                    button("import-wallpaper", "Import image", ButtonTone::Primary).on_click(
                        cx.listener(|picker, _, window, cx| {
                            picker.open_import_form(None, window, cx);
                        }),
                    ),
                )
            })
            .when(self.page != PickerPage::Import, |actions| {
                let action = |id, label, event: fn() -> StatusPickerEvent| {
                    button(id, label, ButtonTone::Normal)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(event())))
                };
                let window_label = if self.status_fullscreen {
                    "Windowed"
                } else {
                    "Fullscreen"
                };
                actions
                    .child(action("reload-app", "Reload", || StatusPickerEvent::Reload))
                    .child(action("quit-app", "Quit", || StatusPickerEvent::Quit))
                    .child(action("toggle-fullscreen", window_label, || {
                        StatusPickerEvent::ToggleFullscreen
                    }))
            })
            .child(
                button(
                    "close-style-picker",
                    if self.page == PickerPage::Import {
                        "Cancel"
                    } else {
                        "Close"
                    },
                    ButtonTone::Normal,
                )
                .on_click(cx.listener(|picker, _, window, cx| picker.close_picker(window, cx))),
            );
        picker_heading_row()
            .flex_wrap()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(rgb(PICKER_BORDER))
            .child(title)
            .child(actions)
    }

    fn picker_tabs(&self, cx: &mut Context<Self>) -> Div {
        let selected_page = if self.page == PickerPage::AddStyles {
            PickerPage::Slideshows
        } else {
            self.page
        };
        wrapping_picker_row().children(
            PICKER_TABS
                .into_iter()
                .filter(|(page, _, _)| *page != PickerPage::Presets || self.presets.is_some())
                .map(|(page, id, label)| {
                    let selected = page == selected_page;
                    button(id, label, selected_tone(selected))
                        .aria_selected(selected)
                        .when(!selected, |tab| {
                            tab.bg(rgb(PICKER_BG))
                                .border_color(rgb(PICKER_BG))
                                .text_color(rgb(PICKER_MUTED))
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(move |picker, _, window, cx| {
                            picker.set_page(page, window, cx);
                        }))
                }),
        )
    }
}

impl Render for StatusPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let compact = viewport.width < px(720.);
        let inset = if compact || viewport.height < px(520.) {
            8.
        } else {
            36.
        };
        let width = (f32::from(viewport.width) - 2. * inset).clamp(1., 1232.);
        div()
            .id("status-picker-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x070b13bd))
            .role(Role::Dialog)
            .aria_label("Settings")
            .track_focus(&self.focus)
            .tab_group()
            .on_key_down(cx.listener(|picker, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "f" if (event.keystroke.modifiers.control
                        || event.keystroke.modifiers.platform)
                        && picker.has_gallery_search() =>
                    {
                        picker
                            .search
                            .update(cx, |input, cx| input.focus_picker_input(window, cx));
                        window.prevent_default();
                    }
                    "escape" => picker.close_picker(window, cx),
                    "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                picker_column()
                    .w(px(width))
                    .h((viewport.height - px(2. * inset)).max(px(1.)))
                    .min_h_0()
                    .rounded_xl()
                    .shadow_lg()
                    .border_1()
                    .border_color(rgb(PICKER_BORDER))
                    .bg(rgb(PICKER_BG))
                    .overflow_hidden()
                    .font_family(STATUS_SANS_FONT_FAMILY)
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .text_color(rgb(PICKER_TEXT))
                    .child(self.picker_header(cx))
                    .children(
                        self.save_error.as_ref().map(|error| {
                            div().px_5().py_2().child(validation_notice(error.clone()))
                        }),
                    )
                    .child(match self.page {
                        PickerPage::Styles | PickerPage::Presets | PickerPage::AddStyles => {
                            self.gallery(width, cx)
                        }
                        PickerPage::Import => self.import_editor(cx),
                        PickerPage::Slideshows => self.slideshows(compact, cx),
                        PickerPage::Advanced => self.advanced_page(cx),
                    }),
            )
    }
}
