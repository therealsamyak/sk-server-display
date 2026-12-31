//! Slideshow list, name form, and the interval and play order of the selected slideshow.

use std::{num::NonZeroU32, sync::Arc};

use gpui::{
    App, AppContext as _, Context, Div, ElementId, Entity, Render, RenderImage, SharedString,
    Stateful, Window, div, prelude::*, px, rgb,
};

use super::{
    GalleryKind, InputKind, PickerInput, PickerPage, StatusPicker, StatusPickerEvent, Thumbnail,
    controls::*,
};
use crate::{
    config::{StatusPlaylist, default_interval_minutes, slideshow_name_problem},
    fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::{import::WallpaperId, playlist::PlaylistChoice, style::StatusStyleName},
};

const HOUR: u32 = 60;
const DAY: u32 = 24 * HOUR;
const INTERVAL_HINT: &str = "Enter at least one minute. Use 0–23 hours and 0–59 minutes.";

pub(super) struct NameForm {
    /// Current name of the slideshow to rename. `None` creates a slideshow.
    renames: Option<String>,
    input: Entity<PickerInput>,
    problem: Option<&'static str>,
}

fn interval_minutes([days, hours, minutes]: [u32; 3]) -> Option<NonZeroU32> {
    NonZeroU32::new((days * DAY).checked_add(hours * HOUR + minutes)?)
}

impl NumberForm<3> {
    pub(super) fn for_interval(interval: NonZeroU32, cx: &mut App) -> Self {
        let minutes = interval.get();
        let fields = [
            ("Days", u32::MAX / DAY, minutes / DAY),
            ("Hours", 23, minutes % DAY / HOUR),
            ("Minutes", 59, minutes % HOUR),
        ];
        Self::new(fields, cx)
    }
}

impl StatusPicker {
    /// Saved play order of the selected slideshow. All has none.
    pub(super) fn selected_items(&self) -> &[WallpaperId] {
        let list = self.config.wallpapers.slideshow(&self.playlist);
        list.map_or(&[], |list| list.items)
    }

    pub(super) fn slideshow_page(&self, cx: &mut Context<Self>) -> PickerPage {
        let interval = self.config.wallpapers.slideshow_interval(&self.playlist);
        PickerPage::Slideshows(NumberForm::for_interval(interval, cx))
    }

    pub(super) fn open_slideshows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_page(self.slideshow_page(cx), window, cx);
    }

    /// Keeps the keyboard focus on the button of the slideshow.
    fn select_slideshow(&mut self, choice: PlaylistChoice, cx: &mut Context<Self>) {
        self.playlist = choice;
        self.page = self.slideshow_page(cx);
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    /// Adds a wallpaper to a slideshow or removes it.
    pub(super) fn set_in_slideshow(
        &mut self,
        choice: PlaylistChoice,
        id: WallpaperId,
        member: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_wallpapers(
            move |wallpapers| {
                let (items, _) = wallpapers.slideshow_mut(&choice)?;
                items.retain(|item| *item != id);
                if member {
                    items.push(id);
                }
                Ok(())
            },
            cx,
        );
    }

    /// The typed interval. Shows a hint if it is not valid.
    fn checked_interval(&mut self, cx: &mut Context<Self>) -> Option<NonZeroU32> {
        let PickerPage::Slideshows(form) = &mut self.page else {
            return None;
        };
        cx.notify();
        form.check(interval_minutes, INTERVAL_HINT, cx)
    }

    fn save_interval(&mut self, cx: &mut Context<Self>) {
        if let Some(interval) = self.checked_interval(cx) {
            let choice = self.playlist.clone();
            self.change_wallpapers(
                move |wallpapers| {
                    *wallpapers.slideshow_mut(&choice)?.1 = interval;
                    Ok(())
                },
                cx,
            );
        }
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let interval = self.checked_interval(cx);
        let choice = self.playlist.clone();
        if choice == PlaylistChoice::All {
            cx.emit(StatusPickerEvent::Play {
                choice,
                interval: None,
            });
        } else if interval.is_some() {
            cx.emit(StatusPickerEvent::Play { choice, interval });
        }
    }

    fn open_name_form(
        &mut self,
        renames: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = renames.clone().unwrap_or_default();
        let input =
            cx.new(|cx| PickerInput::new("Slideshow name", "Name", InputKind::Text, name, cx));
        let form = NameForm {
            renames,
            input: input.clone(),
            problem: None,
        };
        self.set_page(PickerPage::NameSlideshow(form), window, cx);
        input.update(cx, |input, cx| input.focus_picker_input(window, cx));
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let PickerPage::NameSlideshow(form) = &mut self.page else {
            return;
        };
        let name = form.input.read(cx).picker_input_text().trim().to_owned();
        let renames = form.renames.clone();
        let names = self.config.wallpapers.slideshows.iter();
        let others = names
            .map(|list| list.name.as_str())
            .filter(|other| Some(*other) != renames.as_deref());
        form.problem = slideshow_name_problem(&name, others);
        if form.problem.is_some() {
            cx.notify();
            return;
        }
        self.playlist = PlaylistChoice::Custom(name.clone());
        self.change_wallpapers(
            move |wallpapers| {
                let name = name.clone();
                let Some(old_name) = &renames else {
                    wallpapers.slideshows.push(StatusPlaylist {
                        name,
                        items: Vec::new(),
                        interval_minutes: default_interval_minutes(),
                    });
                    return Ok(());
                };
                wallpapers.custom_slideshow_mut(old_name)?.name = name.clone();
                if wallpapers.play == Some(PlaylistChoice::Custom(old_name.clone())) {
                    wallpapers.play = Some(PlaylistChoice::Custom(name));
                }
                Ok(())
            },
            cx,
        );
        self.open_slideshows(window, cx);
    }

    pub(super) fn slideshows(&self, editor: Div, compact: bool, cx: &mut Context<Self>) -> Div {
        let creating =
            matches!(&self.page, PickerPage::NameSlideshow(form) if form.renames.is_none());
        let choice = |id: ElementId, choice: PlaylistChoice, cx: &mut Context<Self>| {
            let name = choice.slideshow_name().to_owned();
            choice_button(id, name, !creating && choice == self.playlist)
                .justify_start()
                .on_click(cx.listener(move |picker, _, _, cx| {
                    picker.select_slideshow(choice.clone(), cx);
                }))
        };
        let new = choice_button("new-slideshow", "+ New slideshow", creating)
            .aria_label("New slideshow")
            .justify_start()
            .on_click(cx.listener(|picker, _, window, cx| {
                picker.open_name_form(None, window, cx);
            }));
        let slideshows = self.config.wallpapers.slideshows.iter();
        let navigation = scroll_area("slideshow-list", &self.slideshow_names_scroll)
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(choice("all-slideshow".into(), PlaylistChoice::All, cx))
            .child(choice(
                "slideshow-Favorites".into(),
                PlaylistChoice::Favorites,
                cx,
            ))
            .child(new)
            .children(slideshows.map(|list| {
                let id = SharedString::from(format!("slideshow-{}", list.name));
                choice(id.into(), PlaylistChoice::Custom(list.name.clone()), cx)
            }));
        let navigation = picker_column()
            .flex_none()
            .min_h_0()
            .border_color(rgb(PICKER_BORDER))
            .child(navigation)
            .child(picker_scroll_bar(
                "slideshow-names-scroll-bar",
                &self.slideshow_names_scroll,
            ));
        let (body, navigation) = if compact {
            let navigation = navigation.h(px(188.)).border_b_1();
            (picker_column(), navigation)
        } else {
            (div().flex(), navigation.w(px(224.)).border_r_1())
        };
        body.flex_1()
            .min_h_0()
            .child(navigation)
            .child(
                scroll_area("slideshow-editor", &self.scroll)
                    .p_5()
                    .child(editor),
            )
            .child(picker_scroll_bar("slideshow-scroll-bar", &self.scroll))
    }

    pub(super) fn slideshow_editor(
        &self,
        interval: &NumberForm<3>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let grid = wallpaper_grid(if compact { 2 } else { 4 });
        let all: Vec<_>;
        let items = if self.playlist == PlaylistChoice::All {
            all = StatusStyleName::artworks()
                .map(WallpaperId::Preset)
                .filter(|&id| self.preview_available(id))
                .collect();
            &all[..]
        } else {
            self.selected_items()
        };
        let can_play = items.iter().any(|&id| self.preview_available(id));
        let tone = if can_play {
            ButtonTone::Primary
        } else {
            ButtonTone::Disabled
        };
        let play = button("play-slideshow", "Play", tone).when(can_play, |button| {
            button.on_click(cx.listener(|picker, _, _, cx| picker.play(cx)))
        });
        let heading = picker_heading(self.playlist.slideshow_name().to_owned());
        let page = picker_column().gap_4();
        if self.playlist == PlaylistChoice::All {
            return page
                .child(picker_heading_row().child(heading).child(play))
                .when(!can_play, |page| {
                    let notice = "No preset wallpapers available.";
                    page.child(div().text_color(rgb(PICKER_MUTED)).child(notice))
                })
                .child(grid.children(items.iter().map(|&id| {
                    let title = div().truncate().px_2().py_1().text_sm();
                    wallpaper_card()
                        .child(self.wallpaper_artwork(id))
                        .child(title.child(id.wallpaper_title(&[])))
                })));
        }
        let rename = match &self.playlist {
            PlaylistChoice::Custom(name) => Some(name.clone()),
            PlaylistChoice::All | PlaylistChoice::Favorites => None,
        };
        let rename = rename.map(|name| {
            button("rename-slideshow", "Rename", ButtonTone::Normal).on_click(cx.listener(
                move |picker, _, window, cx| picker.open_name_form(Some(name.clone()), window, cx),
            ))
        });
        let save = button(
            "save-slideshow-interval",
            "Save interval",
            ButtonTone::Normal,
        )
        .on_click(cx.listener(|picker, _, _, cx| picker.save_interval(cx)));
        page.child(
            picker_heading_row()
                .flex_wrap()
                .child(heading)
                .child(wrapping_picker_row().children(rename).child(play)),
        )
        .child(interval.editor("Time per wallpaper", save))
        .child(self.play_order(items, grid, cx))
    }

    pub(super) fn name_editor(form: &NameForm, cx: &mut Context<Self>) -> Div {
        let (title, action) = match form.renames {
            None => ("New slideshow", "Create"),
            Some(_) => ("Rename slideshow", "Save name"),
        };
        let save = button("save-slideshow-name", action, ButtonTone::Primary)
            .on_click(cx.listener(|picker, _, window, cx| picker.save_name(window, cx)));
        let cancel = button("cancel-name-form", "Cancel", ButtonTone::Normal)
            .on_click(cx.listener(|picker, _, window, cx| picker.open_slideshows(window, cx)));
        picker_column()
            .gap_3()
            .max_w(px(480.))
            .child(picker_heading(title))
            .child(settings_help("Slideshow name"))
            .child(form.input.clone())
            .children(form.problem.map(validation_notice))
            .child(div().flex().gap_2().child(save).child(cancel))
    }

    fn play_order(&self, items: &[WallpaperId], grid: Div, cx: &mut Context<Self>) -> Div {
        let muted = || div().text_color(rgb(PICKER_MUTED));
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(semibold("Play order"))
            .when(items.len() > 1, |heading| {
                heading.child(muted().truncate().child("Drag to reorder"))
            });
        let (tone, hint) = match (items, &self.playlist) {
            ([_, ..], _) => (ButtonTone::Normal, None),
            ([], PlaylistChoice::Favorites) => (
                ButtonTone::Primary,
                Some("Choose Favorite on a wallpaper or add wallpapers here."),
            ),
            ([], PlaylistChoice::All | PlaylistChoice::Custom(_)) => (
                ButtonTone::Primary,
                Some("Add wallpapers to start this slideshow."),
            ),
        };
        let add = button("add-slideshow-styles", "Add wallpapers", tone).on_click(cx.listener(
            |picker, _, window, cx| {
                picker.set_page(PickerPage::Gallery(GalleryKind::AddToSlideshow), window, cx);
            },
        ));
        let tiles = items.iter().enumerate();
        picker_column()
            .gap_2()
            .border_t_1()
            .border_color(rgb(PICKER_BORDER))
            .pt_3()
            .child(picker_heading_row().flex_wrap().child(title).child(add))
            .children(hint.map(|hint| {
                muted()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(PICKER_BORDER))
                    .p_5()
                    .child(hint)
            }))
            .child(grid.children(tiles.map(|(index, &id)| self.play_order_tile(index, id, cx))))
    }

    fn play_order_tile(
        &self,
        index: usize,
        id: WallpaperId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = id.wallpaper_title(&self.config.wallpapers.images);
        let thumbnail = self
            .wallpaper_path(id)
            .and_then(|path| self.thumbnails.get(path));
        let dragged = DraggedTile {
            wallpaper: id,
            title: title.clone(),
            image: match thumbnail {
                Some(Thumbnail::Ready(image)) => Some(image.clone()),
                Some(Thumbnail::Failed) | None => None,
            },
        };
        let remove = button("remove-from-slideshow", "×", ButtonTone::Normal)
            .aria_label(format!("Remove {title}"))
            .absolute()
            .top_1()
            .right_1()
            .size(px(32.))
            .px_0()
            .rounded_full()
            .bg(rgb(PICKER_BG))
            .on_click(cx.listener(move |picker, _, _, cx| {
                picker.set_in_slideshow(picker.playlist.clone(), id, false, cx);
            }));
        let number = div()
            .flex_none()
            .text_color(rgb(PICKER_MUTED))
            .child((index + 1).to_string());
        wallpaper_card()
            .id(id.wallpaper_key())
            .relative()
            .flex()
            .flex_col()
            .cursor_grab()
            .on_drag(dragged, |tile, _, _, cx| cx.new(|_| tile.clone()))
            .drag_over::<DraggedTile>(|style, _, _, _| {
                style.border_color(rgb(PICKER_FOCUS)).bg(rgb(PICKER_HOVER))
            })
            .on_drop(cx.listener(move |picker, tile: &DraggedTile, _, cx| {
                let (choice, moved) = (picker.playlist.clone(), tile.wallpaper);
                picker.change_wallpapers(
                    move |wallpapers| {
                        move_slide(wallpapers.slideshow_mut(&choice)?.0, moved, id);
                        Ok(())
                    },
                    cx,
                );
            }))
            .child(self.wallpaper_artwork(id))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .child(number)
                    .child(div().min_w_0().truncate().child(title)),
            )
            .child(remove)
    }
}

#[derive(Clone)]
struct DraggedTile {
    wallpaper: WallpaperId,
    title: String,
    image: Option<Arc<RenderImage>>,
}

/// Moves a slide to the place of another one. Nothing moves if one is gone.
fn move_slide(items: &mut Vec<WallpaperId>, moved: WallpaperId, target: WallpaperId) {
    let place = |id| items.iter().position(|&item| item == id);
    if let (Some(source), Some(destination)) = (place(moved), place(target)) {
        items.remove(source);
        items.insert(destination, moved);
    }
}

impl Render for DraggedTile {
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
    fn a_drag_moves_a_slide_only_while_both_slides_are_there() {
        let [a, b, c] = ["plain", "lake", "forest"].map(WallpaperId::from_text);
        for (mut items, moved, target, result) in [
            (vec![a, b, c], a, c, vec![b, c, a]),
            (vec![b, c, a], a, b, vec![a, b, c]),
            (vec![a, b], a, c, vec![a, b]),
            (vec![b], a, b, vec![b]),
        ] {
            move_slide(&mut items, moved, target);
            assert_eq!(items, result);
        }
    }

    #[test]
    fn intervals_are_one_minute_or_longer() {
        assert_eq!(interval_minutes([0, 0, 0]), None);
        assert_eq!(interval_minutes([7, 0, 1]), NonZeroU32::new(10_081));
        assert_eq!(interval_minutes([u32::MAX / DAY, 23, 59]), None);
    }
}
