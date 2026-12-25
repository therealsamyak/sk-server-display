//! Slideshow list, name form and the selected slideshow's settings.

use gpui::{Context, Div, ElementId, Stateful, div, prelude::*, px, rgb};

use super::super::{
    ButtonTone, PICKER_BORDER, PICKER_MUTED, StatusPicker, button, picker_column, picker_heading,
    picker_heading_row, selected_tone, validation_notice, wallpaper_card, wallpaper_grid,
    wrapping_picker_row,
};
use super::{INTERVAL_FIELDS, NameForm};
use crate::wallpaper::status_playlist::{
    ALL_SLIDESHOW_NAME, PlaylistChoice, StatusPlaylist, preset_slideshow_styles,
};

impl StatusPicker {
    pub(in crate::wallpaper::status_picker) fn slideshows(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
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
                        .child(style.wallpaper_title(&self.imports)),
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
}
