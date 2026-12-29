//! Slideshow selection, naming, interval editing and play order changes.

mod page;
mod play_order;

use std::num::NonZeroU32;

use gpui::{App, Context, Window};

use super::{
    PickerPage, StatusPicker, StatusPickerEvent, read_numeric_input, write_numeric_inputs,
};
use crate::{
    config::{StatusPlaylist, slideshow_name_problem},
    wallpaper::{import::WallpaperId, playlist::PlaylistChoice},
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
    /// Play order of the selected slideshow. All has none.
    pub(super) fn selected_items(&self) -> Option<&[WallpaperId]> {
        self.wallpapers.slideshow_items(&self.playlist)
    }

    /// Position of the selected slideshow in the user's list.
    pub(super) fn selected_custom_slideshow(&self) -> Option<usize> {
        let PlaylistChoice::Custom(name) = &self.playlist else {
            return None;
        };
        let slideshows = &self.wallpapers.slideshows;
        slideshows.iter().position(|list| &list.name == name)
    }

    pub(super) fn toggle_style(&mut self, style: WallpaperId, cx: &mut Context<Self>) {
        let choice = match self.page {
            PickerPage::Styles | PickerPage::Presets => PlaylistChoice::Favorites,
            PickerPage::AddStyles => self.playlist.clone(),
            PickerPage::Slideshows | PickerPage::Import | PickerPage::Advanced => return,
        };
        let Some(items) = self.wallpapers.slideshow_items(&choice) else {
            return;
        };
        if items.contains(&style) {
            self.remove_from_slideshow(choice, style, cx);
        } else if self.preview_available(style) {
            self.change_wallpapers(
                move |wallpapers| {
                    let items = wallpapers.slideshow_items_mut(&choice)?;
                    if !items.contains(&style) {
                        items.push(style);
                    }
                    Ok(())
                },
                cx,
            );
        }
    }

    fn remove_from_slideshow(
        &mut self,
        choice: PlaylistChoice,
        style: WallpaperId,
        cx: &mut Context<Self>,
    ) {
        self.change_wallpapers(
            move |wallpapers| {
                wallpapers
                    .slideshow_items_mut(&choice)?
                    .retain(|id| *id != style);
                Ok(())
            },
            cx,
        );
    }

    fn select_playlist(&mut self, choice: PlaylistChoice, window: &Window, cx: &mut Context<Self>) {
        self.playlist = choice;
        self.clear_name_form();
        self.reset_interval(window, cx);
        self.list_scroll.set_offset(Default::default());
        cx.notify();
    }

    pub(super) fn reset_interval(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.playlist != PlaylistChoice::All
            && let Some(minutes) = self.wallpapers.slideshow_interval(&self.playlist)
        {
            let minutes = minutes.get();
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

    /// The entered interval. Shows a hint if it is not valid.
    fn checked_interval(&mut self, cx: &mut Context<Self>) -> Option<NonZeroU32> {
        let interval = self.read_interval(cx);
        self.validation = interval
            .is_none()
            .then_some("Enter at least one minute. Use 0–23 hours and 0–59 minutes.");
        cx.notify();
        interval
    }

    fn save_interval(&mut self, cx: &mut Context<Self>) {
        if let Some(interval) = self.checked_interval(cx) {
            let choice = self.playlist.clone();
            self.change_wallpapers(
                move |wallpapers| wallpapers.set_slideshow_interval(&choice, interval),
                cx,
            );
        }
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let interval = if self.playlist == PlaylistChoice::All {
            None
        } else {
            let Some(interval) = self.checked_interval(cx) else {
                return;
            };
            Some(interval)
        };
        cx.emit(StatusPickerEvent::Play {
            choice: self.playlist.clone(),
            interval,
        });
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
                let PlaylistChoice::Custom(name) = &self.playlist else {
                    return;
                };
                name.clone()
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
        let name = self.name.read(cx).picker_input_text().trim().to_owned();
        let renamed = match form {
            NameForm::Create => None,
            NameForm::Rename => self.selected_custom_slideshow(),
        };
        let slideshows = self.wallpapers.slideshows.iter().enumerate();
        let others = slideshows
            .filter(|(index, _)| Some(*index) != renamed)
            .map(|(_, list)| list.name.as_str());
        if let Some(problem) = slideshow_name_problem(&name, others) {
            self.validation = Some(problem);
            cx.notify();
            return;
        }
        let old_name = renamed.map(|index| self.wallpapers.slideshows[index].name.clone());
        let new_name = name.clone();
        self.change_wallpapers(
            move |wallpapers| {
                let Some(old_name) = &old_name else {
                    let playlist = StatusPlaylist::empty_playlist(new_name.clone());
                    wallpapers.slideshows.push(playlist);
                    return Ok(());
                };
                wallpapers.custom_slideshow_mut(old_name)?.name = new_name.clone();
                if wallpapers.play.as_ref() == Some(&PlaylistChoice::Custom(old_name.clone())) {
                    wallpapers.play = Some(PlaylistChoice::Custom(new_name.clone()));
                }
                Ok(())
            },
            cx,
        );
        self.select_playlist(PlaylistChoice::Custom(name), window, cx);
        self.focus_status_picker(window, cx);
    }

    fn remove_style(&mut self, style: WallpaperId, cx: &mut Context<Self>) {
        self.remove_from_slideshow(self.playlist.clone(), style, cx);
    }
}
