//! Dialog frame around the Settings pages: header, tabs and keyboard handling.

use gpui::{
    Context, Div, FontWeight, KeyDownEvent, Render, Role, Window, div, prelude::*, px, rgb, rgba,
};

use super::{GalleryKind, PickerPage, StatusPicker, StatusPickerEvent, controls::*};
use crate::fonts::STATUS_SANS_FONT_FAMILY;

type OpenPage = fn(&mut StatusPicker, &mut Window, &mut Context<StatusPicker>);

impl StatusPicker {
    fn picker_header(&self, cx: &mut Context<Self>) -> Div {
        let header = picker_heading_row()
            .flex_wrap()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(rgb(PICKER_BORDER));
        let close = |label| button("close-style-picker", label, ButtonTone::Normal);
        let on_close = cx.listener(|picker, _, window, cx| picker.close_picker(window, cx));
        if let PickerPage::Import(form) = &self.page {
            let title = match form.existing {
                Some(_) => "Edit wallpaper",
                None => "Import wallpaper",
            };
            return header
                .child(picker_heading(title))
                .child(close("Cancel").on_click(on_close));
        }
        let title = wrapping_picker_row()
            .items_center()
            .gap_5()
            .child(picker_heading("Settings"))
            .child(self.picker_tabs(cx));
        let import = matches!(self.page, PickerPage::Gallery(GalleryKind::Own)).then(|| {
            button("import-wallpaper", "Import image", ButtonTone::Primary).on_click(cx.listener(
                |picker, _, window, cx| {
                    picker.open_import_form(None, window, cx);
                },
            ))
        });
        let action = |id, label, event: fn() -> StatusPickerEvent| {
            button(id, label, ButtonTone::Normal)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(event())))
        };
        let window_label = if self.status_fullscreen {
            "Windowed"
        } else {
            "Fullscreen"
        };
        let actions = wrapping_picker_row()
            .children(import)
            .child(action("reload-app", "Reload", || StatusPickerEvent::Reload))
            .child(action("quit-app", "Quit", || StatusPickerEvent::Quit))
            .child(action("toggle-fullscreen", window_label, || {
                StatusPickerEvent::ToggleFullscreen
            }))
            .child(close("Close").on_click(on_close));
        header.child(title).child(actions)
    }

    fn picker_tabs(&self, cx: &mut Context<Self>) -> Div {
        let selected = match self.page {
            PickerPage::Gallery(GalleryKind::Presets) => "Presets",
            PickerPage::Slideshows(_)
            | PickerPage::NameSlideshow(_)
            | PickerPage::Gallery(GalleryKind::AddToSlideshow) => "Slideshows",
            PickerPage::Gallery(GalleryKind::Own) | PickerPage::Import(_) => "Wallpapers",
            PickerPage::Advanced(_) => "Advanced",
        };
        let tab = |label: &'static str, open: OpenPage| {
            choice_button(label, label, label == selected)
                .when(label != selected, |tab| {
                    tab.bg(rgb(PICKER_BG))
                        .border_color(rgb(PICKER_BG))
                        .text_color(rgb(PICKER_MUTED))
                })
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |picker, _, window, cx| open(picker, window, cx)))
        };
        let presets = self.presets.is_some().then(|| {
            tab("Presets", |picker, window, cx| {
                picker.set_page(PickerPage::Gallery(GalleryKind::Presets), window, cx);
            })
        });
        wrapping_picker_row()
            .children(presets)
            .child(tab("Slideshows", Self::open_slideshows))
            .child(tab("Wallpapers", |picker, window, cx| {
                picker.set_page(PickerPage::Gallery(GalleryKind::Own), window, cx);
            }))
            .child(tab("Advanced", Self::open_advanced))
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "f" if (modifiers.control || modifiers.platform) && self.has_gallery_search() => {
                self.search
                    .update(cx, |input, cx| input.focus_picker_input(window, cx));
                window.prevent_default();
            }
            "escape" => self.close_picker(window, cx),
            "tab" if modifiers.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            _ => return,
        }
        cx.stop_propagation();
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
        let page = match &self.page {
            PickerPage::Gallery(kind) => self.gallery(*kind, width, cx),
            PickerPage::Import(form) => self.import_editor(form, cx),
            PickerPage::Slideshows(interval) => {
                self.slideshows(self.slideshow_editor(interval, compact, cx), compact, cx)
            }
            PickerPage::NameSlideshow(form) => {
                self.slideshows(Self::name_editor(form, cx), compact, cx)
            }
            PickerPage::Advanced(page) => self.advanced_page(page, cx),
        };
        let save_error = self.save_error.clone();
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
            .on_key_down(cx.listener(Self::handle_key))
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
                    .children(save_error.map(|error| validation_notice(error).px_5().py_2()))
                    .child(page),
            )
    }
}
