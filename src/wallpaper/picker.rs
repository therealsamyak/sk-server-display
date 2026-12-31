//! Settings: the wallpaper gallery, the slideshow editor and the Advanced page.

mod advanced;
mod controls;
mod frame;
mod gallery;
mod import;
mod input;
mod slideshows;

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, RenderImage, ScrollHandle, Task,
    Window,
};

use self::{
    advanced::AdvancedPage,
    controls::NumberForm,
    import::ImportForm,
    input::{InputKind, PickerInput},
    slideshows::NameForm,
};
use super::{import::WallpaperId, playlist::PlaylistChoice, presets::PresetFiles};
use crate::{
    config::{CameraSleepConfig, ImportedWallpaper, StatusConfig, WallpapersConfig},
    platform::StatusPresence,
};

/// One edit by the user. It runs on the newest settings in the file, so it must
/// change nothing else.
type WallpapersChange = Box<dyn Fn(&mut WallpapersConfig) -> anyhow::Result<()>>;
type CameraSleepChange = Box<dyn Fn(&mut CameraSleepConfig)>;

/// User actions that affect the status display or saved settings.
pub enum StatusPickerEvent {
    /// Open the wallpaper file chooser.
    Browse,
    /// Show a style and its wallpaper in full-screen preview.
    Preview {
        wallpaper: WallpaperId,
        draft: Option<ImportedWallpaper>,
    },
    /// Save one edit of Favorites or a custom slideshow.
    ChangeWallpapers(WallpapersChange),
    /// Start a slideshow, and save this time per slide.
    Play {
        choice: PlaylistChoice,
        interval: Option<NonZeroU32>,
    },
    /// Save and apply one camera sleep change.
    ChangeCameraSleep(CameraSleepChange),
    SaveAppIcon {
        hidden: bool,
    },
    SaveReleaseCandidates {
        enabled: bool,
    },
    /// Switch between fullscreen and a normal window.
    ToggleFullscreen,
    /// Start the dashboard again.
    Reload,
    /// Close the app.
    Quit,
    /// Close the picker.
    Cancel,
}

/// The open page with its unsaved input.
enum PickerPage {
    Gallery(GalleryKind),
    Import(ImportForm),
    Slideshows,
    NameSlideshow(NameForm),
    Advanced,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GalleryKind {
    Presets,
    /// The solid background and the user's images.
    Own,
    /// Everything that the selected slideshow can take.
    AddToSlideshow,
}

enum Thumbnail {
    Ready(Arc<RenderImage>),
    Failed,
}

/// Settings overlay on the dashboard.
pub struct StatusPicker {
    page: PickerPage,
    /// The settings with the edits of the user, also while a save runs.
    config: StatusConfig,
    active: WallpaperId,
    presets: Option<Arc<PresetFiles>>,
    /// The slideshow that the user selected last.
    playlist: PlaylistChoice,
    /// Its time per wallpaper, which the user can still edit.
    interval: NumberForm<3>,
    advanced: AdvancedPage,
    presence: Entity<StatusPresence>,
    thumbnails: HashMap<PathBuf, Thumbnail>,
    thumbnail_loader: Task<()>,
    search: Entity<PickerInput>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    slideshow_names_scroll: ScrollHandle,
    /// Whether the status window is fullscreen. The dashboard sets it for each frame.
    pub(crate) status_fullscreen: bool,
    save_error: Option<String>,
}

impl EventEmitter<StatusPickerEvent> for StatusPicker {}

impl StatusPicker {
    /// Opens Settings and starts decoding wallpaper thumbnails on a background thread.
    pub fn new(
        active: WallpaperId,
        presets: Option<Arc<PresetFiles>>,
        config: StatusConfig,
        presence: Entity<StatusPresence>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&presence, |_, _, cx| cx.notify()).detach();
        cx.on_release(|picker, cx| {
            picker
                .presence
                .update(cx, |presence, cx| presence.set_presence_preview(false, cx));
            for thumbnail in picker.thumbnails.values() {
                if let Thumbnail::Ready(image) = thumbnail {
                    cx.drop_image(image.clone(), None);
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut picker = Self {
            page: match presets {
                Some(_) => PickerPage::Gallery(GalleryKind::Presets),
                None => PickerPage::Gallery(GalleryKind::Own),
            },
            interval: NumberForm::for_interval(
                config
                    .wallpapers
                    .slideshow_interval(&PlaylistChoice::Favorites),
                cx,
            ),
            advanced: AdvancedPage::new(&config.camera_sleep, &presence, cx),
            config,
            active,
            presets,
            playlist: PlaylistChoice::Favorites,
            presence,
            thumbnails: HashMap::new(),
            thumbnail_loader: Task::ready(()),
            search: Self::empty_search(cx),
            focus,
            scroll: ScrollHandle::new(),
            slideshow_names_scroll: ScrollHandle::new(),
            status_fullscreen: false,
            save_error: None,
        };
        picker.load_thumbnails(cx);
        picker
    }

    fn empty_search(cx: &mut Context<Self>) -> Entity<PickerInput> {
        let search = cx.new(|cx| {
            let (label, hint) = ("Search wallpapers", "Search wallpapers…");
            PickerInput::new(label, hint, InputKind::Text, String::new(), cx)
        });
        let mut searched = String::new();
        cx.observe(&search, move |picker, search, cx| {
            // The input also notifies when only its cursor moves.
            let text = search.read(cx).picker_input_text();
            if searched != text {
                searched = text.to_owned();
                picker.scroll.set_offset(Default::default());
            }
            cx.notify();
        })
        .detach();
        search
    }

    /// Restores keyboard focus when returning from a full-screen preview.
    pub fn focus_status_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// Shows the settings in use after a failed save or a change in the file. A
    /// field keeps the text that the user types, unless its own setting changed.
    pub(crate) fn show_config(
        &mut self,
        active: WallpaperId,
        presets: Option<Arc<PresetFiles>>,
        config: StatusConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let interval = self.config.wallpapers.slideshow_interval(&self.playlist);
        let old = std::mem::replace(&mut self.config, config);
        self.active = active;
        self.presets = presets;
        self.reconcile_playlist(&old.wallpapers);
        if self.config.wallpapers.slideshow_interval(&self.playlist) != interval {
            self.reset_interval(cx);
        }
        self.advanced
            .show_changes(&old.camera_sleep, &self.config.camera_sleep, cx);
        if matches!(self.page, PickerPage::Gallery(GalleryKind::Presets)) && self.presets.is_none()
        {
            self.set_page(PickerPage::Gallery(GalleryKind::Own), window, cx);
        }
        self.load_thumbnails(cx);
        cx.notify();
    }

    /// Restores the saved wallpapers after a failed edit, keeping any typed interval.
    pub(crate) fn restore_saved_wallpapers(
        &mut self,
        wallpapers: WallpapersConfig,
        cx: &mut Context<Self>,
    ) {
        let old = std::mem::replace(&mut self.config.wallpapers, wallpapers);
        self.reconcile_playlist(&old);
        cx.notify();
    }

    fn reconcile_playlist(&mut self, old: &WallpapersConfig) {
        let saved = &self.config.wallpapers;
        if saved.slideshow(&self.playlist).is_none() {
            // A renamed slideshow keeps its place, also if the rename failed.
            let place = old
                .slideshows
                .iter()
                .position(|list| list.name == self.playlist.slideshow_name());
            let renamed = place.and_then(|place| saved.slideshows.get(place));
            self.playlist = renamed.map_or(PlaylistChoice::Favorites, |list| {
                PlaylistChoice::Custom(list.name.clone())
            });
        }
    }

    /// Shows a problem with a save above the current page.
    pub fn set_save_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.save_error = error;
        cx.notify();
    }

    fn wallpaper_path(&self, id: WallpaperId) -> Option<&Path> {
        id.wallpaper_path(self.presets.as_deref(), &self.config.wallpapers.images)
    }

    fn preview_available(&self, id: WallpaperId) -> bool {
        id == WallpaperId::PLAIN
            || self
                .wallpaper_path(id)
                .is_some_and(|path| !matches!(self.thumbnails.get(path), Some(Thumbnail::Failed)))
    }

    /// Shows an edit in the picker and asks the dashboard to save it.
    fn change_wallpapers(
        &mut self,
        change: impl Fn(&mut WallpapersConfig) -> anyhow::Result<()> + 'static,
        cx: &mut Context<Self>,
    ) {
        match change(&mut self.config.wallpapers) {
            Ok(()) => cx.emit(StatusPickerEvent::ChangeWallpapers(Box::new(change))),
            Err(error) => self.save_error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let PickerPage::Import(_) = self.page {
            self.set_page(PickerPage::Gallery(GalleryKind::Own), window, cx);
        } else {
            cx.emit(StatusPickerEvent::Cancel);
        }
    }

    fn set_page(&mut self, page: PickerPage, window: &mut Window, cx: &mut Context<Self>) {
        self.search = Self::empty_search(cx);
        self.scroll = ScrollHandle::new();
        let advanced = matches!(page, PickerPage::Advanced);
        self.page = page;
        self.presence.update(cx, |presence, cx| {
            presence.set_presence_preview(advanced, cx);
        });
        self.focus_status_picker(window, cx);
        cx.notify();
    }
}
