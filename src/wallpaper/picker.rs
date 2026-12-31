//! Wallpaper gallery and slideshow editor.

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
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, RenderImage, ScrollHandle,
    Subscription, Task, Window,
};

use crate::{
    config::{CameraSleepConfig, ImportedWallpaper, StatusConfig, UpdatesConfig, WallpapersConfig},
    platform::StatusPresence,
    wallpaper::import::WallpaperId,
    wallpaper::playlist::PlaylistChoice,
    wallpaper::style::StatusStyleName,
};

use self::{
    controls::{
        ButtonTone, artwork_status, button, numeric_inputs, picker_column, picker_heading,
        picker_heading_row, picker_scroll_bar, read_numeric_input, selected_tone,
        validation_notice, wallpaper_card, wallpaper_grid, wallpaper_thumbnail,
        wrapping_picker_row, write_numeric_inputs,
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
/// One edit by the user. It runs on the newest settings in the file, so it must
/// change nothing else.
type WallpapersChange = Box<dyn Fn(&mut WallpapersConfig) -> anyhow::Result<()>>;
type CameraSleepChange = Box<dyn Fn(&mut CameraSleepConfig)>;

/// User actions that affect the status display or saved slideshow settings.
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
    /// Start playing the selected slideshow.
    Play {
        /// Slideshow to start.
        choice: PlaylistChoice,
        /// Time per slide to save with the selection.
        interval: Option<NonZeroU32>,
    },
    /// Save and apply one camera sleep change.
    ChangeCameraSleep(CameraSleepChange),
    /// Persist and apply the hide app icon choice.
    SaveAppIcon { hidden: bool },
    /// Persist and apply the release candidate choice.
    SaveReleaseCandidates { enabled: bool },
    /// Switch between fullscreen and a normal window.
    ToggleFullscreen,
    /// Start the dashboard again.
    Reload,
    /// Close the app.
    Quit,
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
    thumbnails: HashMap<WallpaperId, WallpaperThumbnail>,
    thumbnail_loader: Task<()>,
    import: Option<import::WallpaperImportForm>,
    wallpapers: WallpapersConfig,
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
    updates: UpdatesConfig,
    list_scroll: ScrollHandle,
    slideshow_names_scroll: ScrollHandle,
    /// Advanced and the import form, which never show together.
    form_scroll: ScrollHandle,
    search: Entity<PickerInput>,
    search_query: String,
    _search_changes: Subscription,
    gallery_scroll: ScrollHandle,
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
        config: &StatusConfig,
        presence: Entity<StatusPresence>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            import: None,
            thumbnails: HashMap::new(),
            thumbnail_loader: Task::ready(()),
            wallpapers: config.wallpapers.clone(),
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
            app_icon_hidden: config.window.hide_app_icon,
            updates: config.updates.clone(),
            list_scroll: ScrollHandle::new(),
            slideshow_names_scroll: ScrollHandle::new(),
            form_scroll: ScrollHandle::new(),
            gallery_scroll: ScrollHandle::new(),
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

    /// Shows the wallpaper settings in use again after a failed save.
    pub(crate) fn show_saved_wallpapers(
        &mut self,
        wallpapers: WallpapersConfig,
        cx: &mut Context<Self>,
    ) {
        // A failed rename keeps the slideshow in its place.
        let index = self.selected_custom_slideshow();
        self.wallpapers = wallpapers;
        if self.wallpapers.slideshow_interval(&self.playlist).is_none() {
            self.playlist = index
                .and_then(|index| self.wallpapers.slideshows.get(index))
                .map_or(PlaylistChoice::Favorites, |list| {
                    PlaylistChoice::Custom(list.name.clone())
                });
        }
        cx.notify();
    }

    /// Shows settings that changed in the file. Text that the user types in
    /// another field stays.
    pub(crate) fn show_changed_settings(
        &mut self,
        old: &StatusConfig,
        new: &StatusConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.app_icon_hidden = new.window.hide_app_icon;
        self.updates = new.updates.clone();
        self.show_changed_camera_sleep(&old.camera_sleep, &new.camera_sleep, window, cx);
        cx.notify();
    }

    /// Shows wallpapers and slideshows that changed in the file.
    pub(crate) fn show_changed_wallpapers(
        &mut self,
        active: WallpaperId,
        presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
        wallpapers: WallpapersConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.thumbnails.keys().map(|&id| {
            let path = self.wallpaper_path(id).map(Path::to_owned);
            (id, path)
        });
        let old_paths: Vec<_> = shown.collect();
        let interval = self.wallpapers.slideshow_interval(&self.playlist);
        self.active = active;
        self.presets = presets;
        self.show_saved_wallpapers(wallpapers, cx);
        if self.wallpapers.slideshow_interval(&self.playlist) != interval {
            self.reset_interval(window, cx);
        }
        for (id, path) in old_paths {
            if self.wallpaper_path(id) != path.as_deref()
                && let Some(WallpaperThumbnail::Ready(image)) = self.thumbnails.remove(&id)
            {
                cx.drop_image(image, Some(window));
            }
        }
        self.load_thumbnails(cx);
        if self.page == PickerPage::Presets && self.presets.is_none() {
            self.set_page(PickerPage::Styles, window, cx);
        }
    }

    /// Shows a slideshow persistence error above the current picker page.
    pub fn set_save_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.save_error = error;
        cx.notify();
    }

    fn wallpaper_path(&self, style: WallpaperId) -> Option<&Path> {
        style.wallpaper_path(self.presets.as_deref(), &self.wallpapers.images)
    }

    fn preview_available(&self, style: WallpaperId) -> bool {
        style == WallpaperId::PLAIN
            || (self.wallpaper_path(style).is_some()
                && !matches!(
                    self.thumbnails.get(&style),
                    Some(WallpaperThumbnail::Failed)
                ))
    }

    /// Shows an edit in the picker and asks the dashboard to save it.
    fn change_wallpapers(
        &mut self,
        change: impl Fn(&mut WallpapersConfig) -> anyhow::Result<()> + 'static,
        cx: &mut Context<Self>,
    ) {
        match change(&mut self.wallpapers) {
            Ok(()) => cx.emit(StatusPickerEvent::ChangeWallpapers(Box::new(change))),
            Err(error) => self.save_error = Some(format!("{error:#}")),
        }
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
            self.form_scroll.set_offset(Default::default());
        }
        self.page = page;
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
