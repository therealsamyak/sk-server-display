//! Drag-to-reorder play order of the selected slideshow.

use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Div, FontWeight, Render, RenderImage, Role, SharedString, Stateful,
    Window, div, prelude::*, px, rgb,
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
        let title = self.wallpaper_title(style);
        let dragged = DraggedPlaylistTile {
            index,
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
                    picker.move_style(tile.index, index, cx);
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
                div()
                    .id("remove-from-slideshow")
                    .role(Role::Button)
                    .aria_label(format!("Remove {title}"))
                    .absolute()
                    .top_1()
                    .right_1()
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(PICKER_BORDER))
                    .bg(rgb(PICKER_BG))
                    .text_color(rgb(PICKER_TEXT))
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(|button| button.border_color(rgb(PICKER_FOCUS)))
                    .cursor_pointer()
                    .hover(|button| button.bg(rgb(PICKER_HOVER)))
                    .on_click(cx.listener(move |picker, _, _, cx| picker.remove_style(index, cx)))
                    .child("×"),
            )
    }
}

/// Slideshow tile being dragged to reorder the play order, also shown as the drag preview.
#[derive(Clone)]
struct DraggedPlaylistTile {
    index: usize,
    title: String,
    image: Option<Arc<RenderImage>>,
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
