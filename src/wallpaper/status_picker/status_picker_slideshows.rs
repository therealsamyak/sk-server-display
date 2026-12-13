//! Slideshow navigation, interval editing and drag-and-drop play order.

use gpui::{
    App, AppContext as _, Context, Div, ElementId, FontWeight, Render, RenderImage, Role,
    SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use std::{num::NonZeroU32, sync::Arc};

use super::{
    ButtonTone, PICKER_BG, PICKER_BORDER, PICKER_FOCUS, PICKER_HOVER, PICKER_MUTED,
    PICKER_SELECTED, PICKER_TEXT, PickerPage, StatusPicker, StatusPickerEvent, WallpaperThumbnail,
    button, picker_column, picker_heading, picker_heading_row, read_numeric_input, selected_tone,
    validation_notice, wallpaper_card, wallpaper_grid, wallpaper_thumbnail, wrapping_picker_row,
    write_numeric_inputs,
};
use crate::{
    status_fonts::STATUS_SANS_FONT_FAMILY,
    wallpaper::{
        status_import::WallpaperId,
        status_playlist::{
            ALL_SLIDESHOW_NAME, PlaylistChoice, StatusPlaylist, preset_slideshow_styles,
        },
    },
};

const MINUTES_PER_HOUR: u32 = 60;
const MINUTES_PER_DAY: u32 = 24 * MINUTES_PER_HOUR;
pub(super) const INTERVAL_FIELDS: [(&str, u32); 3] = [
    ("Days", u32::MAX / MINUTES_PER_DAY),
    ("Hours", 23),
    ("Minutes", MINUTES_PER_HOUR - 1),
];

#[derive(Clone, Copy)]
pub(super) enum NameForm {
    Create,
    Rename,
}

impl StatusPicker {
    fn select_playlist(&mut self, choice: PlaylistChoice, window: &Window, cx: &mut Context<Self>) {
        self.playlist = choice;
        self.clear_name_form();
        self.reset_interval(window, cx);
        self.list_scroll.set_offset(Default::default());
        cx.notify();
    }

    pub(super) fn reset_interval(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(playlist) = self.selected_playlist() {
            let minutes = playlist.interval_minutes.get();
            let parts = [
                minutes / MINUTES_PER_DAY,
                minutes % MINUTES_PER_DAY / MINUTES_PER_HOUR,
                minutes % MINUTES_PER_HOUR,
            ];
            write_numeric_inputs(&self.interval, parts, window, cx);
        }
    }

    fn read_interval(&self, cx: &App) -> Option<NonZeroU32> {
        let [days, hours, minutes] = self
            .interval
            .each_ref()
            .map(|field| read_numeric_input(field.read(cx).picker_input_text()));
        let (days, hours, minutes) = (days?, hours?, minutes?);
        if hours >= 24 || minutes >= MINUTES_PER_HOUR {
            return None;
        }
        let minutes = days
            .checked_mul(MINUTES_PER_DAY)?
            .checked_add(hours * MINUTES_PER_HOUR + minutes)?;
        NonZeroU32::new(minutes)
    }

    fn apply_interval(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(interval) = self.read_interval(cx) else {
            self.validation = Some("Enter at least one minute. Use 0–23 hours and 0–59 minutes.");
            cx.notify();
            return false;
        };
        self.validation = None;
        let Some(playlist) = self.selected_playlist_mut() else {
            return false;
        };
        playlist.interval_minutes = interval;
        cx.notify();
        true
    }

    fn save_interval(&mut self, cx: &mut Context<Self>) {
        if self.apply_interval(cx) {
            self.save(None, cx);
        }
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        if self.playlist == PlaylistChoice::All || self.apply_interval(cx) {
            cx.emit(StatusPickerEvent::Play {
                choice: self.playlist.clone(),
                settings: self.settings.clone(),
            });
        }
    }

    pub(super) fn clear_name_form(&mut self) {
        self.name_form = None;
        self.validation = None;
    }

    fn show_name_form(&mut self, form: NameForm, window: &mut Window, cx: &mut Context<Self>) {
        self.list_scroll.set_offset(Default::default());
        let name = match form {
            NameForm::Create => String::new(),
            NameForm::Rename => {
                let Some(playlist) = self.selected_playlist() else {
                    return;
                };
                playlist.name.clone()
            }
        };
        self.name_form = Some(form);
        self.validation = None;
        self.name.update(cx, |input, cx| {
            input.set_picker_input(name, window, cx);
            input.focus_picker_input(window, cx);
        });
        cx.notify();
    }

    fn save_name(&mut self, form: NameForm, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).picker_input_text().trim();
        if name.is_empty() {
            self.validation = Some("Enter a slideshow name.");
            cx.notify();
            return;
        }
        let normalized = name.to_lowercase();
        let taken = name.eq_ignore_ascii_case(ALL_SLIDESHOW_NAME)
            || normalized == self.settings.favorites.name.to_lowercase()
            || self.settings.slideshows.iter().any(|playlist| {
                let same_list = matches!(form, NameForm::Rename)
                    && matches!(&self.playlist, PlaylistChoice::Custom(name) if name == &playlist.name);
                !same_list && playlist.name.to_lowercase() == normalized
            });
        if taken {
            self.validation = Some("A slideshow already uses this name.");
            cx.notify();
            return;
        }
        let name = name.to_owned();
        let rename = match form {
            NameForm::Create => {
                self.settings
                    .slideshows
                    .push(StatusPlaylist::empty_playlist(name.clone()));
                None
            }
            NameForm::Rename => {
                let Some(playlist) = self.selected_playlist_mut() else {
                    return;
                };
                if playlist.name == name {
                    None
                } else {
                    let old_name = std::mem::replace(&mut playlist.name, name.clone());
                    Some((old_name, name.clone()))
                }
            }
        };
        self.select_playlist(PlaylistChoice::Custom(name), window, cx);
        self.focus_status_picker(window, cx);
        self.save(rename, cx);
    }

    /// Moves a slideshow entry to another position in the play order (drag to reorder).
    fn move_style(&mut self, index: usize, destination: usize, cx: &mut Context<Self>) {
        if let Some(playlist) = self.selected_playlist_mut()
            && index != destination
            && index < playlist.styles.len()
            && destination < playlist.styles.len()
        {
            let style = playlist.styles.remove(index);
            playlist.styles.insert(destination, style);
            self.save(None, cx);
        }
    }

    fn remove_style(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(playlist) = self.selected_playlist_mut()
            && index < playlist.styles.len()
        {
            playlist.styles.remove(index);
            self.save(None, cx);
        }
    }

    pub(super) fn slideshows(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let favorites = self.settings.favorites.name.as_str();
        let navigation = div()
            .id("slideshow-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .overflow_y_scroll()
            .child(self.slideshow_choice(
                "all-slideshow",
                ALL_SLIDESHOW_NAME,
                PlaylistChoice::All,
                cx,
            ))
            .child(self.slideshow_choice(
                "slideshow-Favorites",
                favorites,
                PlaylistChoice::Favorites,
                cx,
            ))
            .child(
                button(
                    "new-slideshow",
                    "+ New slideshow",
                    selected_tone(matches!(self.name_form, Some(NameForm::Create))),
                )
                .aria_label("New slideshow")
                .justify_start()
                .on_click(cx.listener(|picker, _, window, cx| {
                    picker.show_name_form(NameForm::Create, window, cx);
                })),
            )
            .children(self.settings.slideshows.iter().map(|playlist| {
                self.slideshow_choice(
                    format!("slideshow-{}", playlist.name),
                    &playlist.name,
                    PlaylistChoice::Custom(playlist.name.clone()),
                    cx,
                )
            }));
        let columns = if compact { 2 } else { 4 };
        let editor = div()
            .id("slideshow-editor")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .p_5()
            .children(if let Some(form) = self.name_form {
                Some(self.name_editor(form, cx))
            } else if self.playlist == PlaylistChoice::All {
                Some(self.all_slideshow(columns, cx))
            } else {
                self.selected_playlist()
                    .map(|playlist| self.playlist_editor(playlist, columns, cx))
            });

        div()
            .flex()
            .when(compact, |body| body.flex_col())
            .flex_1()
            .min_h_0()
            .child(
                picker_column()
                    .flex_none()
                    .min_h_0()
                    .when(compact, |nav| nav.h(px(188.)).border_b_1())
                    .when(!compact, |nav| nav.w(px(224.)).border_r_1())
                    .border_color(rgb(PICKER_BORDER))
                    .child(navigation),
            )
            .child(editor)
    }

    fn slideshow_choice(
        &self,
        id: impl Into<ElementId>,
        name: &str,
        choice: PlaylistChoice,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = choice == self.playlist && !matches!(self.name_form, Some(NameForm::Create));
        button(id, name.to_owned(), selected_tone(selected))
            .aria_selected(selected)
            .justify_start()
            .on_click(cx.listener(move |picker, _, window, cx| {
                picker.select_playlist(choice.clone(), window, cx);
            }))
    }

    fn all_slideshow(&self, columns: u16, cx: &mut Context<Self>) -> Div {
        let styles = preset_slideshow_styles(self.presets.as_deref())
            .filter(|&style| self.preview_available(style));
        let can_play = styles.clone().next().is_some();
        picker_column()
            .gap_4()
            .child(
                picker_heading_row()
                    .child(picker_heading(ALL_SLIDESHOW_NAME))
                    .child(self.play_slideshow_button(can_play, cx)),
            )
            .when(!can_play, |editor| {
                editor.child(
                    div()
                        .text_color(rgb(PICKER_MUTED))
                        .child("No preset wallpapers available."),
                )
            })
            .child(wallpaper_grid(columns).children(styles.map(|style| {
                wallpaper_card().child(self.wallpaper_artwork(style)).child(
                    div()
                        .truncate()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .child(self.wallpaper_title(style)),
                )
            })))
    }

    fn play_slideshow_button(&self, can_play: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        button(
            "play-slideshow",
            "Play",
            if can_play {
                ButtonTone::Primary
            } else {
                ButtonTone::Disabled
            },
        )
        .when(can_play, |button| {
            button.on_click(cx.listener(|picker, _, _, cx| picker.play(cx)))
        })
    }

    fn name_editor(&self, form: NameForm, cx: &mut Context<Self>) -> Div {
        let (title, action) = match form {
            NameForm::Create => ("New slideshow", "Create"),
            NameForm::Rename => ("Rename slideshow", "Save name"),
        };
        picker_column()
            .gap_3()
            .max_w(px(480.))
            .child(picker_heading(title))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(PICKER_MUTED))
                    .child("Slideshow name"),
            )
            .child(self.name.clone())
            .children(self.validation.map(validation_notice))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("save-slideshow-name", action, ButtonTone::Primary).on_click(
                            cx.listener(move |picker, _, window, cx| {
                                picker.save_name(form, window, cx);
                            }),
                        ),
                    )
                    .child(
                        button("cancel-name-form", "Cancel", ButtonTone::Normal).on_click(
                            cx.listener(|picker, _, window, cx| {
                                picker.clear_name_form();
                                picker.focus_status_picker(window, cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
    }

    fn playlist_editor(
        &self,
        playlist: &StatusPlaylist,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> Div {
        let can_play = playlist
            .styles
            .iter()
            .any(|style| self.preview_available(*style));
        let actions = wrapping_picker_row()
            .when(self.playlist != PlaylistChoice::Favorites, |row| {
                row.child(
                    button("rename-slideshow", "Rename", ButtonTone::Normal).on_click(cx.listener(
                        |picker, _, window, cx| {
                            picker.show_name_form(NameForm::Rename, window, cx);
                        },
                    )),
                )
            })
            .child(self.play_slideshow_button(can_play, cx));
        let save = button(
            "save-slideshow-interval",
            "Save interval",
            ButtonTone::Normal,
        )
        .on_click(cx.listener(|picker, _, _, cx| picker.save_interval(cx)));
        picker_column()
            .gap_4()
            .child(
                picker_heading_row()
                    .flex_wrap()
                    .child(picker_heading(playlist.name.clone()))
                    .child(actions),
            )
            .child(Self::duration_editor(
                "Time per wallpaper",
                self.interval.iter().zip(INTERVAL_FIELDS),
                (save, self.validation),
                cx,
            ))
            .child(self.play_order_editor(&playlist.styles, columns, cx))
    }

    fn play_order_editor(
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
