//! Search, thumbnail loading and gallery interactions shared by the wallpaper pages.

use std::path::PathBuf;

use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Role,
    SharedString, Size, Stateful, Window, div, point, prelude::*, px, rgb,
};

use super::{
    ButtonTone, PICKER_FOCUS, PICKER_HOVER, PICKER_MUTED, PickerPage, StatusPicker,
    StatusPickerEvent, WallpaperThumbnail, artwork_status, button, picker_column,
    picker_heading_row, wallpaper_card, wallpaper_grid, wallpaper_thumbnail, wrapping_picker_row,
};
use crate::wallpaper::{
    status_import::WallpaperId, status_playlist::preset_slideshow_styles,
    status_style::ALL_STATUS_STYLES, status_wallpaper::load_status_wallpaper,
};

fn gallery_columns(width: f32) -> u16 {
    1 + [384., 612., 816., 1060.]
        .into_iter()
        .map(|min| u16::from(width >= min))
        .sum::<u16>()
}

impl StatusPicker {
    fn next_thumbnail(&self) -> Option<(WallpaperId, PathBuf)> {
        let pending = |id| {
            if self.thumbnails.contains_key(&id) {
                return None;
            }
            self.wallpaper_path(id).map(|path| (id, path.to_owned()))
        };
        let visible = match self.page {
            PickerPage::Slideshows => self
                .selected_playlist()
                .and_then(|playlist| playlist.styles.iter().copied().find_map(pending)),
            PickerPage::Presets | PickerPage::Styles | PickerPage::AddStyles => {
                self.gallery_entries().find_map(pending)
            }
            PickerPage::Advanced | PickerPage::Import => None,
        };
        // All uses the same order as the preset gallery.
        visible
            .or_else(|| preset_slideshow_styles(self.presets.as_deref()).find_map(pending))
            .or_else(|| {
                self.imports
                    .iter()
                    .find_map(|entry| pending(WallpaperId::Imported(entry.id)))
            })
    }

    pub(super) fn load_thumbnails(&self, cx: &mut Context<Self>) {
        // Re-evaluate after each decode so a new search or playlist takes priority
        // without keeping several full-size source images in memory.
        cx.spawn(async move |picker, cx| {
            while let Ok(Some((style, path))) =
                picker.read_with(cx, |picker, _| picker.next_thumbnail())
            {
                let thumbnail = cx
                    .background_spawn(
                        async move { load_status_wallpaper(&path, Size::new(352, 198)) },
                    )
                    .await;
                let updated = picker.update(cx, |picker, cx| {
                    let thumbnail = match thumbnail {
                        Ok(image) => WallpaperThumbnail::Ready(image),
                        Err(error) => {
                            log::warn!(
                                "cannot load thumbnail for {}: {error:#}",
                                style.wallpaper_key()
                            );
                            WallpaperThumbnail::Failed
                        }
                    };
                    picker.thumbnails.insert(style, thumbnail);
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn scroll_gallery(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((start_y, start_offset)) = self.gallery_press.filter(|_| event.dragging()) else {
            return;
        };
        let delta = event.position.y - start_y;
        if self.gallery_dragged || delta.abs() >= px(12.) {
            self.gallery_dragged = true;
            let y = (start_offset + delta).clamp(-self.gallery_scroll.max_offset().y, px(0.));
            self.gallery_scroll.set_offset(point(px(0.), y));
            cx.notify();
        }
    }

    fn release_gallery(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.gallery_press = None;
    }

    fn gallery_click_allowed(&self, event: &ClickEvent) -> bool {
        !self.gallery_dragged || matches!(event, ClickEvent::Keyboard(_))
    }

    fn gallery_entries(&self) -> impl Iterator<Item = WallpaperId> + '_ {
        let adding = self.page == PickerPage::AddStyles;
        let show_presets = self.page == PickerPage::Presets;
        let imported = self
            .imports
            .iter()
            .map(|entry| WallpaperId::Imported(entry.id));
        let presets = ALL_STATUS_STYLES
            .into_iter()
            .map(WallpaperId::Preset)
            .filter(move |&id| {
                id != WallpaperId::PLAIN
                    && (show_presets || (adding && self.wallpaper_path(id).is_some()))
            });
        let query = self.search_query.as_str();
        std::iter::once(WallpaperId::PLAIN)
            .chain(imported)
            .filter(move |_| !show_presets)
            .chain(presets)
            .filter(move |&id| {
                query.is_empty() || self.wallpaper_title(id).to_lowercase().contains(query)
            })
    }

    pub(super) fn has_gallery_search(&self) -> bool {
        matches!(self.page, PickerPage::Presets | PickerPage::AddStyles)
            || (self.page == PickerPage::Styles && !self.imports.is_empty())
    }

    fn gallery_search(&self, count: usize, cx: &mut Context<Self>) -> Div {
        wrapping_picker_row()
            .items_center()
            .px_5()
            .pt_4()
            .flex_none()
            .child(div().w(px(320.)).max_w_full().child(self.search.clone()))
            .when(
                !self.search.read(cx).picker_input_text().is_empty(),
                |row| {
                    row.child(
                        button("clear-search", "Clear", ButtonTone::Normal).on_click(cx.listener(
                            |picker, _, window, cx| {
                                picker.search.update(cx, |input, cx| {
                                    input.set_picker_input(String::new(), window, cx);
                                    input.focus_picker_input(window, cx);
                                });
                            },
                        )),
                    )
                },
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(PICKER_MUTED))
                    .child(match count {
                        0 => "No matches".to_owned(),
                        1 => "1 wallpaper".to_owned(),
                        count => format!("{count} wallpapers"),
                    }),
            )
    }

    pub(super) fn gallery(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let columns = gallery_columns(width);
        let adding = self.page == PickerPage::AddStyles;
        let entries = self.gallery_entries().collect::<Vec<_>>();

        let styles = if adding {
            self.selected_playlist()
                .map_or(&[][..], |playlist| playlist.styles.as_slice())
        } else {
            &self.settings.favorites.styles
        };
        picker_column()
            .flex_1()
            .min_h_0()
            .child(if self.has_gallery_search() {
                self.gallery_search(entries.len(), cx)
            } else {
                div()
                    .px_5()
                    .pt_4()
                    .text_color(rgb(PICKER_MUTED))
                    .child("Import a local PNG or JPEG, or choose the solid background.")
            })
            .when(adding, |body| {
                let name = self
                    .selected_playlist()
                    .map_or("", |playlist| playlist.name.as_str());
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_5()
                        .pt_3()
                        .child(
                            div()
                                .text_lg()
                                .truncate()
                                .child(format!("Add wallpapers to {name}")),
                        )
                        .child(
                            button("finish-adding-styles", "Done", ButtonTone::Primary).on_click(
                                cx.listener(|picker, _, window, cx| {
                                    picker.set_page(PickerPage::Slideshows, window, cx);
                                }),
                            ),
                        ),
                )
            })
            .child(
                div()
                    .id("styles-gallery")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.gallery_scroll)
                    .capture_any_mouse_down(cx.listener(|picker, event: &MouseDownEvent, _, _| {
                        if event.button == MouseButton::Left {
                            picker.gallery_dragged = false;
                            picker.gallery_press =
                                Some((event.position.y, picker.gallery_scroll.offset().y));
                        }
                    }))
                    .on_mouse_move(
                        cx.listener(|picker, event, _, cx| picker.scroll_gallery(event, cx)),
                    )
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::release_gallery))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_gallery))
                    .child(wallpaper_grid(columns).flex_none().p_5().children(
                        entries.into_iter().map(|style| {
                            self.style_card(style, styles.contains(&style), adding, cx)
                        }),
                    )),
            )
    }

    /// Wallpaper thumbnail at 16:9, or a status line while it is missing or loading.
    pub(super) fn wallpaper_artwork(&self, style: WallpaperId) -> Div {
        let thumbnail = self.thumbnails.get(&style);
        let swatch = style
            .resolve_wallpaper_style(&self.imports)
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

    fn style_card(
        &self,
        style: WallpaperId,
        in_list: bool,
        adding: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = self.wallpaper_title(style);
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
            .id(SharedString::from(style.wallpaper_key().into_owned()))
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
                        !adding && style.find_imported_wallpaper(&self.imports).is_some(),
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

#[cfg(test)]
mod tests {
    use super::gallery_columns;

    #[test]
    fn gallery_adds_columns_at_each_width_threshold() {
        for (width, count) in [(384., 2), (612., 3), (816., 4), (1060., 5)] {
            assert_eq!(gallery_columns(width - 1.), count - 1);
            assert_eq!(gallery_columns(width), count);
        }
    }
}
