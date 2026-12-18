//! Slideshow selection, naming, interval editing and play order changes.

mod page;
mod play_order;

use std::num::NonZeroU32;

use gpui::{App, Context, Window};

use super::{
    PickerPage, StatusPicker, StatusPickerEvent, read_numeric_input, write_numeric_inputs,
};
use crate::wallpaper::{
    status_import::WallpaperId,
    status_playlist::{ALL_SLIDESHOW_NAME, PlaylistChoice, StatusPlaylist},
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
    pub(super) fn selected_playlist(&self) -> Option<&StatusPlaylist> {
        self.settings.selected_playlist(&self.playlist)
    }

    pub(super) fn selected_playlist_mut(&mut self) -> Option<&mut StatusPlaylist> {
        match &self.playlist {
            PlaylistChoice::All => None,
            PlaylistChoice::Favorites => Some(&mut self.settings.favorites),
            PlaylistChoice::Custom(name) => self
                .settings
                .slideshows
                .iter_mut()
                .find(|playlist| &playlist.name == name),
        }
    }

    pub(super) fn toggle_style(&mut self, style: WallpaperId, cx: &mut Context<Self>) {
        let can_add = self.preview_available(style);
        let styles = match self.page {
            PickerPage::Styles | PickerPage::Presets => &mut self.settings.favorites.styles,
            PickerPage::AddStyles => {
                let Some(playlist) = self.selected_playlist_mut() else {
                    return;
                };
                &mut playlist.styles
            }
            PickerPage::Slideshows | PickerPage::Import | PickerPage::Advanced => return,
        };
        if let Some(index) = styles.iter().position(|entry| *entry == style) {
            styles.remove(index);
        } else if can_add {
            styles.push(style);
        } else {
            return;
        }
        self.save(None, cx);
    }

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
}
