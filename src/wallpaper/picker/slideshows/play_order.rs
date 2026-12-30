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
    fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::{import::WallpaperId, playlist::PlaylistChoice},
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
        let title = style.wallpaper_title(&self.wallpapers.images);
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
            .id(SharedString::from(style.wallpaper_key()))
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
                    if picker.playlist != playlist || !tile.comes_from(cx.entity_id(), &playlist) {
                        return;
                    }
                    let (choice, moved) = (playlist.clone(), tile.wallpaper);
                    picker.change_wallpapers(
                        move |wallpapers| {
                            move_slide(wallpapers.slideshow_items_mut(&choice)?, moved, style);
                            Ok(())
                        },
                        cx,
                    );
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
                    .on_click(cx.listener(move |picker, _, _, cx| picker.remove_style(style, cx))),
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
    fn comes_from(&self, owner: EntityId, playlist: &PlaylistChoice) -> bool {
        self.owner == owner && &self.playlist == playlist
    }
}

/// Moves a slide to the place of another one. Nothing moves if one is gone.
fn move_slide(items: &mut Vec<WallpaperId>, moved: WallpaperId, target: WallpaperId) {
    let place = |id| items.iter().position(|&item| item == id);
    if let (Some(source), Some(destination)) = (place(moved), place(target)) {
        items.remove(source);
        items.insert(destination, moved);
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
    use super::*;

    #[test]
    fn drag_moves_live_slides_only_in_the_originating_picker_and_playlist() {
        let owner = EntityId::from(1);
        let playlist = PlaylistChoice::Custom("A".into());
        let first = WallpaperId::PLAIN;
        let second = WallpaperId::from_text("lake");
        let third = WallpaperId::from_text("forest");
        let drag = DraggedPlaylistTile {
            owner,
            playlist: playlist.clone(),
            wallpaper: first,
            title: "Solid background".into(),
            image: None,
        };
        assert!(drag.comes_from(owner, &playlist));
        assert!(!drag.comes_from(EntityId::from(2), &playlist));
        assert!(!drag.comes_from(owner, &PlaylistChoice::Favorites));

        let mut items = vec![first, second, third];
        move_slide(&mut items, first, third);
        assert_eq!(items, [second, third, first]);
        move_slide(&mut items, first, second);
        assert_eq!(items, [first, second, third]);
        // The slide or its target can be gone when the drag ends.
        items.remove(2);
        move_slide(&mut items, first, third);
        assert_eq!(items, [first, second]);
        items.remove(0);
        move_slide(&mut items, first, second);
        assert_eq!(items, [second]);
    }
}
