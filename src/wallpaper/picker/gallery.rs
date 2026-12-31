//! Wallpaper gallery: search, thumbnails and cards.

use std::path::PathBuf;

use gpui::{App, AppContext as _, Context, Div, Role, Size, Stateful, div, prelude::*, px, rgb};

use super::{GalleryKind, PickerPage, StatusPicker, StatusPickerEvent, Thumbnail, controls::*};
use crate::wallpaper::{
    import::WallpaperId, load_status_wallpaper, playlist::PlaylistChoice, style::StatusStyleName,
};

fn gallery_columns(width: f32) -> u16 {
    let wide_enough = [384., 612., 816., 1060.].map(|min| u16::from(width >= min));
    1 + wide_enough.into_iter().sum::<u16>()
}

impl StatusPicker {
    /// The next image to decode. The open page comes first.
    fn next_thumbnail(&self, cx: &App) -> Option<PathBuf> {
        let page = match self.page {
            PickerPage::Gallery(kind) => self.gallery_entries(kind, cx),
            PickerPage::Slideshows(_) => self.selected_items().to_vec(),
            PickerPage::Import(_) | PickerPage::NameSlideshow(_) | PickerPage::Advanced(_) => {
                Vec::new()
            }
        };
        page.into_iter()
            .chain(StatusStyleName::artworks().map(WallpaperId::Preset))
            .chain(self.imported_wallpapers())
            .filter_map(|id| self.wallpaper_path(id))
            .find(|path| !self.thumbnails.contains_key(*path))
            .map(ToOwned::to_owned)
    }

    /// Decodes one image at a time, and looks for the most urgent one after each.
    pub(super) fn load_thumbnails(&mut self, cx: &mut Context<Self>) {
        self.thumbnail_loader = cx.spawn(async move |picker, cx| {
            while let Ok(Some(path)) = picker.read_with(cx, Self::next_thumbnail) {
                let source = path.clone();
                let decode = async move { load_status_wallpaper(&source, Size::new(352, 198)) };
                let thumbnail = match cx.background_spawn(decode).await {
                    Ok(image) => Thumbnail::Ready(image),
                    Err(error) => {
                        log::warn!("cannot load thumbnail {}: {error:#}", path.display());
                        Thumbnail::Failed
                    }
                };
                let stored = picker.update(cx, |picker, cx| {
                    picker.thumbnails.insert(path, thumbnail);
                    cx.notify();
                });
                if stored.is_err() {
                    return;
                }
            }
        });
    }

    fn imported_wallpapers(&self) -> impl Iterator<Item = WallpaperId> {
        let images = self.config.wallpapers.images.iter();
        images.map(|image| WallpaperId::Imported(image.id))
    }

    /// The wallpapers of a gallery page that match the search.
    fn gallery_entries(&self, kind: GalleryKind, cx: &App) -> Vec<WallpaperId> {
        let own = std::iter::once(WallpaperId::PLAIN).chain(self.imported_wallpapers());
        let presets = StatusStyleName::artworks().map(WallpaperId::Preset);
        let mut entries: Vec<_> = match kind {
            GalleryKind::Presets => presets.collect(),
            GalleryKind::Own => own.collect(),
            GalleryKind::AddToSlideshow => own
                .chain(presets.filter(|&id| self.wallpaper_path(id).is_some()))
                .collect(),
        };
        let query = self.search.read(cx).picker_input_text();
        let query = query.trim().to_lowercase();
        entries.retain(|id| {
            let title = id.wallpaper_title(&self.config.wallpapers.images);
            title.to_lowercase().contains(&query)
        });
        entries
    }

    pub(super) fn has_gallery_search(&self) -> bool {
        let PickerPage::Gallery(kind) = self.page else {
            return false;
        };
        kind != GalleryKind::Own || !self.config.wallpapers.images.is_empty()
    }

    fn gallery_search(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let empty = self.search.read(cx).picker_input_text().is_empty();
        let clear = (!empty).then(|| {
            button("clear-search", "Clear", ButtonTone::Normal).on_click(cx.listener(
                |picker, _, window, cx| {
                    picker.search.update(cx, |input, cx| {
                        input.set_picker_input(String::new(), cx);
                        input.focus_picker_input(window, cx);
                    });
                },
            ))
        });
        wrapping_picker_row()
            .items_center()
            .flex_none()
            .child(div().w(px(320.)).max_w_full().child(self.search.clone()))
            .children(clear)
            .child(settings_help(match count {
                0 => "No matches".to_owned(),
                1 => "1 wallpaper".to_owned(),
                count => format!("{count} wallpapers"),
            }))
    }

    pub(super) fn gallery(&self, kind: GalleryKind, width: f32, cx: &mut Context<Self>) -> Div {
        let adding = kind == GalleryKind::AddToSlideshow;
        let entries = self.gallery_entries(kind, cx);
        let intro = if self.has_gallery_search() {
            self.gallery_search(entries.len(), cx)
        } else {
            div()
                .text_color(rgb(PICKER_MUTED))
                .child("Import a local PNG or JPEG, or choose the solid background.")
        };
        let destination = adding.then(|| {
            let name = self.playlist.slideshow_name();
            let title = format!("Add wallpapers to {name}");
            let done = button("finish-adding-styles", "Done", ButtonTone::Primary)
                .on_click(cx.listener(|picker, _, window, cx| picker.open_slideshows(window, cx)));
            picker_heading_row()
                .gap_3()
                .px_5()
                .pt_3()
                .child(div().text_lg().truncate().child(title))
                .child(done)
        });
        let cards = entries
            .into_iter()
            .map(|id| self.wallpaper_choice(id, adding, cx));
        let grid = wallpaper_grid(gallery_columns(width))
            .flex_none()
            .px_5()
            .pt_1()
            .pb_5()
            .children(cards);
        picker_column()
            .flex_1()
            .min_h_0()
            .child(intro.px_5().pt_4())
            .children(destination)
            .child(
                scroll_area("styles-gallery", &self.scroll)
                    // Scrolled cards end here, and not at the search field.
                    .mt_4()
                    .flex()
                    .flex_col()
                    .child(grid),
            )
            .child(picker_scroll_bar("gallery-scroll-bar", &self.scroll))
    }

    /// Wallpaper thumbnail at 16:9, or a status line while it is missing or loading.
    pub(super) fn wallpaper_artwork(&self, id: WallpaperId) -> Div {
        let style = id.resolve_wallpaper_style(&self.config.wallpapers.images);
        let artwork = div()
            .relative()
            .aspect_ratio(16. / 9.)
            .w_full()
            .overflow_hidden()
            .bg(style.palette.background.status_color());
        let status = match self.wallpaper_path(id) {
            Some(path) => match self.thumbnails.get(path) {
                Some(Thumbnail::Ready(image)) => return artwork.child(wallpaper_thumbnail(image)),
                Some(Thumbnail::Failed) => "Cannot read wallpaper",
                None => "Loading wallpaper",
            },
            None if id == WallpaperId::PLAIN => "Solid background",
            None => "Missing wallpaper",
        };
        let label = div()
            .bg(rgb(PICKER_BG))
            .text_color(rgb(PICKER_MUTED))
            .text_xs()
            .rounded_md()
            .px_2()
            .py_1()
            .child(status);
        artwork.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(label),
        )
    }

    /// Card with the buttons to preview, collect and edit a wallpaper.
    fn wallpaper_choice(
        &self,
        id: WallpaperId,
        adding: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = id.wallpaper_title(&self.config.wallpapers.images);
        let available = self.preview_available(id);
        let current = id == self.active;
        let choice = if adding {
            self.playlist.clone()
        } else {
            PlaylistChoice::Favorites
        };
        let list = self.config.wallpapers.slideshow(&choice);
        let in_list = list.is_some_and(|list| list.items.contains(&id));
        let (list_label, list_action) = match (adding, in_list) {
            (true, true) => ("Remove", "Remove from slideshow"),
            (true, false) => ("Add", "Add to slideshow"),
            (false, true) => ("Favorited", "Remove from Favorites"),
            (false, false) => ("Favorite", "Add to Favorites"),
        };
        let list_tone = match (in_list, available) {
            (true, _) => ButtonTone::Selected,
            (false, true) => ButtonTone::Normal,
            (false, false) => ButtonTone::Disabled,
        };
        let artwork = self
            .wallpaper_artwork(id)
            .id("preview-wallpaper-image")
            .when(available, |image| {
                image
                    .role(Role::Button)
                    .aria_label(format!("Preview {title}"))
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .focus_visible(|style| style.border_2().border_color(rgb(PICKER_FOCUS)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(StatusPickerEvent::Preview {
                            wallpaper: id,
                            draft: None,
                        });
                    }))
            });
        let membership = button("style-membership", list_label, list_tone)
            .h(px(36.))
            .aria_label(format!("{list_action} · {title}"))
            .aria_selected(in_list)
            .when(available || in_list, |button| {
                button.on_click(cx.listener(move |picker, _, _, cx| {
                    picker.set_in_slideshow(choice.clone(), id, !in_list, cx);
                }))
            });
        let imported = id.find_imported_wallpaper(&self.config.wallpapers.images);
        let edit = imported.filter(|_| !adding).map(|image| {
            let image = image.clone();
            button("edit-wallpaper", "Edit", ButtonTone::Normal)
                .h(px(36.))
                .aria_label(format!("Edit {title}"))
                .on_click(cx.listener(move |picker, _, window, cx| {
                    picker.open_import_form(Some(&image), window, cx);
                }))
        });
        let heading = picker_heading_row()
            .px_3()
            .pt_2()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .children(current.then(|| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(PICKER_FOCUS))
                    .child("Current")
            }));
        wallpaper_card()
            .id(id.wallpaper_key())
            .flex()
            .flex_col()
            .when(current, |card| card.border_color(rgb(PICKER_FOCUS)))
            .when(available, |card| {
                card.hover(|style| style.bg(rgb(PICKER_HOVER)))
            })
            .child(artwork)
            .child(heading)
            .child(wrapping_picker_row().p_2().child(membership).children(edit))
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
