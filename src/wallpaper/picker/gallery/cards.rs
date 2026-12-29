use gpui::{
    Context, Div, FontWeight, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, rgb,
};

use super::super::{
    ButtonTone, PICKER_FOCUS, PICKER_HOVER, StatusPicker, StatusPickerEvent, WallpaperThumbnail,
    artwork_status, button, picker_heading_row, wallpaper_card, wallpaper_thumbnail,
    wrapping_picker_row,
};
use crate::wallpaper::import::WallpaperId;

impl StatusPicker {
    /// Wallpaper thumbnail at 16:9, or a status line while it is missing or loading.
    pub(in crate::wallpaper::picker) fn wallpaper_artwork(&self, style: WallpaperId) -> Div {
        let thumbnail = self.thumbnails.get(&style);
        let swatch = style
            .resolve_wallpaper_style(&self.wallpapers.images)
            .palette
            .background
            .status_color();
        let artwork = div()
            .relative()
            .aspect_ratio(16. / 9.)
            .w_full()
            .overflow_hidden()
            .bg(swatch);
        let status = match thumbnail {
            Some(WallpaperThumbnail::Ready(image)) => {
                return artwork.child(wallpaper_thumbnail(image));
            }
            Some(WallpaperThumbnail::Failed) => "Cannot read wallpaper",
            None if self.wallpaper_path(style).is_some() => "Loading wallpaper",
            None if style == WallpaperId::PLAIN => "Solid background",
            None => "Missing wallpaper",
        };
        artwork.child(artwork_status(status))
    }

    pub(super) fn style_card(
        &self,
        style: WallpaperId,
        in_list: bool,
        adding: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = style.wallpaper_title(&self.wallpapers.images);
        let available = self.preview_available(style);
        let artwork = self
            .wallpaper_artwork(style)
            .id("preview-wallpaper-image")
            .when(available, |image| {
                image
                    .role(Role::Button)
                    .aria_label(format!("Preview {title}"))
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .focus_visible(|style| style.border_2().border_color(rgb(PICKER_FOCUS)))
                    .on_click(cx.listener(move |picker, event, _, cx| {
                        if picker.gallery_click_allowed(event) {
                            cx.emit(StatusPickerEvent::Preview {
                                wallpaper: style,
                                draft: None,
                            });
                        }
                    }))
            });
        let (list_label, list_action) = match (adding, in_list) {
            (true, true) => ("Remove", "Remove from slideshow"),
            (true, false) => ("Add", "Add to slideshow"),
            (false, true) => ("Favorited", "Remove from Favorites"),
            (false, false) => ("Favorite", "Add to Favorites"),
        };
        let list_tone = if in_list {
            ButtonTone::Selected
        } else if available {
            ButtonTone::Normal
        } else {
            ButtonTone::Disabled
        };
        wallpaper_card()
            .id(SharedString::from(style.wallpaper_key()))
            .flex()
            .flex_col()
            .when(style == self.active, |card| {
                card.border_color(rgb(PICKER_FOCUS))
            })
            .when(available, |card| {
                card.hover(|style| style.bg(rgb(PICKER_HOVER)))
            })
            .child(artwork)
            .child(
                picker_heading_row()
                    .px_3()
                    .pt_2()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title.clone()),
                    )
                    .when(style == self.active, |heading| {
                        heading.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(rgb(PICKER_FOCUS))
                                .child("Current"),
                        )
                    }),
            )
            .child(
                wrapping_picker_row()
                    .p_2()
                    .child(
                        button("style-membership", list_label, list_tone)
                            .h(px(36.))
                            .aria_label(format!("{list_action} · {title}"))
                            .aria_selected(in_list)
                            .when(available || in_list, |button| {
                                button.on_click(cx.listener(move |picker, event, _, cx| {
                                    if picker.gallery_click_allowed(event) {
                                        picker.toggle_style(style, cx);
                                    }
                                }))
                            }),
                    )
                    .when(
                        !adding
                            && style
                                .find_imported_wallpaper(&self.wallpapers.images)
                                .is_some(),
                        |row| {
                            row.child(
                                button("edit-wallpaper", "Edit", ButtonTone::Normal)
                                    .h(px(36.))
                                    .aria_label(format!("Edit {title}"))
                                    .on_click(cx.listener(move |picker, event, window, cx| {
                                        if picker.gallery_click_allowed(event) {
                                            picker.open_import_form(Some(style), window, cx);
                                        }
                                    })),
                            )
                        },
                    ),
            )
    }
}
