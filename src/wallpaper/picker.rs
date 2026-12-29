//! Wallpaper gallery and slideshow editor.

mod advanced;
mod controls;
mod frame;
mod gallery;
mod import;
pub(crate) mod input;
mod slideshows;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Pixels, RenderImage, ScrollHandle,
    Subscription, Window,
};

use crate::{
    platform::{PresenceSettings, StatusPresence},
    wallpaper::import::{ImportedWallpaper, WallpaperId},
    wallpaper::playlist::{PlaylistChoice, PlaylistSettings, StatusPlayback},
    wallpaper::style::StatusStyleName,
};

use self::{
    controls::{
        ButtonTone, artwork_status, button, numeric_inputs, picker_column, picker_heading,
        picker_heading_row, read_numeric_input, selected_tone, validation_notice, wallpaper_card,
        wallpaper_grid, wallpaper_thumbnail, wrapping_picker_row, write_numeric_inputs,
    },
    input::PickerInput,
    slideshows::{INTERVAL_FIELDS, NameForm},
};

const PICKER_BG: u32 = 0x10151e;
const PICKER_SURFACE: u32 = 0x1a2330;
const PICKER_HOVER: u32 = 0x2a394a;
const PICKER_SELECTED: u32 = 0x203e54;
const PICKER_BORDER: u32 = 0x364454;
const PICKER_TEXT: u32 = 0xe8edf2;
const PICKER_MUTED: u32 = 0xa3b3c4;
const PICKER_FOCUS: u32 = 0x8dd6ff;
const PICKER_ERROR: u32 = 0xffb3ab;
/// User actions that affect the status display or saved slideshow settings.
pub enum StatusPickerEvent {
    /// Open the wallpaper file chooser.
    Browse,
    /// Show a style and its wallpaper in full-screen preview.
    Preview {
        wallpaper: WallpaperId,
        draft: Option<ImportedWallpaper>,
    },
    /// Persist edits to Favorites and custom slideshows.
    Save {
        /// The full slideshow collection after the edit.
        settings: PlaylistSettings,
        /// The old and new names when the edit renames a custom slideshow.
        rename: Option<(String, String)>,
    },
    /// Start playing the selected slideshow.
    Play {
        /// Slideshow to start.
        choice: PlaylistChoice,
        /// Settings to persist with the playback selection.
        settings: PlaylistSettings,
    },
    /// Persist and apply the camera sleep settings.
    SavePresence { settings: PresenceSettings },
    /// Persist and apply the hide app icon choice.
    SaveAppIcon { hidden: bool },
    /// Persist and apply the release candidate choice.
    SaveReleaseCandidates { enabled: bool },
    /// Switch between fullscreen and a normal window.
    ToggleFullscreen,
    /// Close the picker.
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerPage {
    Styles,
    Presets,
    Import,
    Slideshows,
    AddStyles,
    Advanced,
}

enum WallpaperThumbnail {
    Ready(Arc<RenderImage>),
    Failed,
}

/// Native style picker overlay, with a gallery and a slideshow editor.
pub struct StatusPicker {
    active: WallpaperId,
    presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
    imports: Vec<ImportedWallpaper>,
    thumbnails: HashMap<WallpaperId, WallpaperThumbnail>,
    import: Option<import::WallpaperImportForm>,
    settings: PlaylistSettings,
    page: PickerPage,
    playlist: PlaylistChoice,
    name_form: Option<NameForm>,
    focus: FocusHandle,
    name: Entity<PickerInput>,
    interval: [Entity<PickerInput>; 3],
    presence: Entity<StatusPresence>,
    presence_timeout: [Entity<PickerInput>; 2],
    presence_validation: Option<&'static str>,
    active_hours: [Entity<PickerInput>; 4],
    active_hours_validation: Option<&'static str>,
    /// Whether the status window is fullscreen. The dashboard sets it for each frame.
    pub(crate) status_fullscreen: bool,
    /// Hide the Dock icon or taskbar button.
    app_icon_hidden: bool,
    /// Offer release candidates in the update check.
    release_candidates: bool,
    list_scroll: ScrollHandle,
    search: Entity<PickerInput>,
    search_query: String,
    _search_changes: Subscription,
    gallery_scroll: ScrollHandle,
    gallery_press: Option<(Pixels, Pixels)>,
    gallery_dragged: bool,
    validation: Option<&'static str>,
    save_error: Option<String>,
    _presence_changes: Subscription,
}

impl EventEmitter<StatusPickerEvent> for StatusPicker {}

impl StatusPicker {
    /// Opens the style picker and starts decoding wallpaper thumbnails on a background thread.
    pub fn new(
        active: WallpaperId,
        presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
        state: StatusPlayback,
        presence: Entity<StatusPresence>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let StatusPlayback {
            hide_app_icon: app_icon_hidden,
            release_candidates,
            settings,
            imports,
            ..
        } = state;
        let focus = cx.focus_handle();
        let presence_changes = cx.observe(&presence, |_, _, cx| cx.notify());
        focus.focus(window, cx);
        let page = if presets.is_some() {
            PickerPage::Presets
        } else {
            PickerPage::Styles
        };
        let search =
            cx.new(|cx| PickerInput::new("Search wallpapers", "Search wallpapers…", false, cx));
        let search_changes = cx.observe(&search, |picker, input, cx| {
            let query = input.read(cx).picker_input_text().trim().to_lowercase();
            if picker.search_query != query {
                picker.search_query = query;
                picker.gallery_scroll.set_offset(Default::default());
            }
            cx.notify();
        });
        let mut picker = Self {
            search,
            search_query: String::new(),
            _search_changes: search_changes,
            active,
            presets,
            imports,
            import: None,
            thumbnails: HashMap::new(),
            settings,
            page,
            playlist: PlaylistChoice::Favorites,
            name_form: None,
            focus,
            name: cx.new(|cx| PickerInput::new("Slideshow name", "Name", false, cx)),
            interval: numeric_inputs(INTERVAL_FIELDS, cx),
            presence,
            presence_timeout: numeric_inputs(advanced::PRESENCE_TIMEOUT_FIELDS, cx),
            presence_validation: None,
            active_hours: numeric_inputs(advanced::ACTIVE_HOURS_FIELDS, cx),
            active_hours_validation: None,
            status_fullscreen: false,
            app_icon_hidden,
            release_candidates,
            list_scroll: ScrollHandle::new(),
            gallery_scroll: ScrollHandle::new(),
            gallery_press: None,
            gallery_dragged: false,
            validation: None,
            save_error: None,
            _presence_changes: presence_changes,
        };
        picker.reset_interval(window, cx);
        picker.load_thumbnails(cx);
        cx.on_release(|picker, cx| {
            picker
                .presence
                .update(cx, |presence, cx| presence.set_presence_preview(false, cx));
            for thumbnail in picker.thumbnails.values() {
                if let WallpaperThumbnail::Ready(image) = thumbnail {
                    cx.drop_image(image.clone(), None);
                }
            }
        })
        .detach();
        picker
    }

    /// Restores keyboard focus when returning from a full-screen preview.
    pub fn focus_status_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub(crate) fn undo_rename(&mut self, old: &str, new: &str) {
        if let Some(list) = self
            .settings
            .slideshows
            .iter_mut()
            .find(|list| list.name == new)
        {
            list.name = old.to_owned();
            self.playlist = PlaylistChoice::Custom(old.to_owned());
        }
    }

    /// Shows a slideshow persistence error above the current picker page.
    pub fn set_save_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.save_error = error;
        cx.notify();
    }

    fn wallpaper_path(&self, style: WallpaperId) -> Option<&Path> {
        style.wallpaper_path(self.presets.as_deref(), &self.imports)
    }

    fn preview_available(&self, style: WallpaperId) -> bool {
        style == WallpaperId::PLAIN
            || (self.wallpaper_path(style).is_some()
                && !matches!(
                    self.thumbnails.get(&style),
                    Some(WallpaperThumbnail::Failed)
                ))
    }

    fn save(&self, rename: Option<(String, String)>, cx: &mut Context<Self>) {
        cx.emit(StatusPickerEvent::Save {
            settings: self.settings.clone(),
            rename,
        });
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == PickerPage::Import {
            self.set_page(PickerPage::Styles, window, cx);
        } else {
            cx.emit(StatusPickerEvent::Cancel);
        }
    }

    fn set_page(&mut self, page: PickerPage, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != page {
            self.search.update(cx, |input, cx| {
                input.set_picker_input(String::new(), window, cx)
            });
            self.gallery_scroll.set_offset(Default::default());
        }
        self.page = page;
        self.gallery_press = None;
        self.gallery_dragged = false;
        self.import = None;
        self.clear_name_form();
        if page == PickerPage::Advanced {
            self.open_advanced_page(window, cx);
        }
        self.presence.update(cx, |presence, cx| {
            presence.set_presence_preview(page == PickerPage::Advanced, cx)
        });
        self.focus_status_picker(window, cx);
        cx.notify();
    }
}
