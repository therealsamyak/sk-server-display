//! Drag-to-reorder play order of the selected slideshow.

use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Div, EntityId, FontWeight, Render, RenderImage, SharedString,
    Stateful, Window, div, prelude::*, px, rgb,
};

use super::super::{
    ButtonTone, PICKER_BG, PICKER_BORDER, PICKER_FOCUS, PICKER_HOVER, PICKER_MUTED,
    PICKER_SELECTED, PICKER_TEXT, PickerPage, StatusPicker, WallpaperThumbnail, button,
    picker_column, picker_heading_row, wallpaper_card, wallpaper_grid, wallpaper_thumbnail,
};
use crate::{
    status_fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::{status_import::WallpaperId, status_playlist::PlaylistChoice},
};

impl StatusPicker {
    pub(super) fn play_order_editor(
        &self,
        styles: &[WallpaperId],
        columns: u16,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Play order"))
            .when(styles.len() > 1, |heading| {
                heading.child(
                    div()
                        .truncate()
                        .text_color(rgb(PICKER_MUTED))
                        .child("Drag to reorder"),
                )
            });
        let add = button(
            "add-slideshow-styles",
            "Add wallpapers",
            if styles.is_empty() {
                ButtonTone::Primary
            } else {
                ButtonTone::Normal
            },
        )
        .on_click(cx.listener(|picker, _, window, cx| {
            picker.set_page(PickerPage::AddStyles, window, cx);
        }));
        picker_column()
            .gap_2()
            .border_t_1()
            .border_color(rgb(PICKER_BORDER))
            .pt_3()
            .child(picker_heading_row().flex_wrap().child(title).child(add))
            .when(styles.is_empty(), |list| {
                list.child(
                    div()
                        .text_color(rgb(PICKER_MUTED))
                        .rounded_lg()
                        .border_1()
                        .border_color(rgb(PICKER_BORDER))
                        .p_5()
                        .child(if self.playlist == PlaylistChoice::Favorites {
                            "Choose Favorite on a wallpaper or add wallpapers here."
                        } else {
                            "Add wallpapers to start this slideshow."
                        }),
                )
            })
            .child(
                wallpaper_grid(columns).children(
                    styles
                        .iter()
                        .enumerate()
                        .map(|(index, &style)| self.playlist_tile(index, style, cx)),
                ),
            )
    }

    fn playlist_tile(
        &self,
        index: usize,
        style: WallpaperId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = style.wallpaper_title(&self.imports);
        let playlist = self.playlist.clone();
        let dragged = DraggedPlaylistTile {
            owner: cx.entity_id(),
            playlist: playlist.clone(),
            wallpaper: style,
            title: title.clone(),
            image: match self.thumbnails.get(&style) {
                Some(WallpaperThumbnail::Ready(image)) => Some(image.clone()),
                _ => None,
            },
        };
        wallpaper_card()
            .id(SharedString::from(style.wallpaper_key().into_owned()))
            .relative()
            .flex()
            .flex_col()
            .cursor_grab()
            .on_drag(dragged, |tile, _, _, cx| cx.new(|_| tile.clone()))
            .drag_over::<DraggedPlaylistTile>(|style, _, _, _| {
                style.border_color(rgb(PICKER_FOCUS)).bg(rgb(PICKER_HOVER))
            })
            .on_drop(
                cx.listener(move |picker, tile: &DraggedPlaylistTile, _, cx| {
                    if picker.playlist == playlist
                        && let Some(selected) = picker.selected_playlist_mut()
                        && tile.move_within(cx.entity_id(), &playlist, &mut selected.styles, style)
                    {
                        picker.save(None, cx);
                    }
                }),
            )
            .child(self.wallpaper_artwork(style))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(PICKER_MUTED))
                            .child((index + 1).to_string()),
                    )
                    .child(div().min_w_0().truncate().child(title.clone())),
            )
            .child(
                button("remove-from-slideshow", "×", ButtonTone::Normal)
                    .aria_label(format!("Remove {title}"))
                    .absolute()
                    .top_1()
                    .right_1()
                    .size(px(32.))
                    .px_0()
                    .rounded_full()
                    .bg(rgb(PICKER_BG))
                    .on_click(cx.listener(move |picker, _, _, cx| picker.remove_style(index, cx))),
            )
    }
}

#[derive(Clone)]
struct DraggedPlaylistTile {
    owner: EntityId,
    playlist: PlaylistChoice,
    wallpaper: WallpaperId,
    title: String,
    image: Option<Arc<RenderImage>>,
}

impl DraggedPlaylistTile {
    fn move_within(
        &self,
        owner: EntityId,
        playlist: &PlaylistChoice,
        styles: &mut Vec<WallpaperId>,
        target: WallpaperId,
    ) -> bool {
        if self.owner != owner || &self.playlist != playlist || self.wallpaper == target {
            return false;
        }
        let Some(source) = styles.iter().position(|&style| style == self.wallpaper) else {
            return false;
        };
        let Some(destination) = styles.iter().position(|&style| style == target) else {
            return false;
        };
        styles.remove(source);
        styles.insert(destination, self.wallpaper);
        true
    }
}

impl Render for DraggedPlaylistTile {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let preview = div()
            .w(px(160.))
            .aspect_ratio(16. / 9.)
            .overflow_hidden()
            .rounded_md()
            .border_2()
            .border_color(rgb(PICKER_FOCUS))
            .bg(rgb(PICKER_SELECTED))
            .opacity(0.9);
        match &self.image {
            Some(image) => preview.child(wallpaper_thumbnail(image)),
            None => preview
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_color(rgb(PICKER_TEXT))
                .font_family(STATUS_SANS_FONT_FAMILY)
                .text_sm()
                .child(div().truncate().child(self.title.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn drag_resolves_live_wallpapers_only_in_the_originating_picker_and_playlist() {
        let owner = EntityId::from(1);
        let playlist = PlaylistChoice::Custom("A".into());
        let first = WallpaperId::PLAIN;
        let second = WallpaperId::Imported(NonZeroU32::new(1).unwrap());
        let third = WallpaperId::Imported(NonZeroU32::new(2).unwrap());
        let drag = DraggedPlaylistTile {
            owner,
            playlist: playlist.clone(),
            wallpaper: first,
            title: "Solid background".into(),
            image: None,
        };
        let mut styles = vec![first, second, third];
        assert!(!drag.move_within(EntityId::from(2), &playlist, &mut styles, third));
        assert!(!drag.move_within(owner, &PlaylistChoice::Favorites, &mut styles, third));
        assert_eq!(styles, [first, second, third]);
        assert!(drag.move_within(owner, &playlist, &mut styles, third));
        assert_eq!(styles, [second, third, first]);
        assert!(drag.move_within(owner, &playlist, &mut styles, second));
        assert_eq!(styles, [first, second, third]);
        styles.remove(2);
        assert!(!drag.move_within(owner, &playlist, &mut styles, third));
        styles.remove(0);
        assert!(!drag.move_within(owner, &playlist, &mut styles, second));
        assert_eq!(styles, [second]);
    }
}
