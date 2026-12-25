use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use anyhow::Context as _;
use rand::{Rng, seq::SliceRandom as _};

use crate::wallpaper::status_style::StatusStyle;

use super::{
    ALL_SLIDESHOW_NAME, ImportedWallpaper, PlaylistChoice, PlaylistSettings, StatusPlayback,
    StatusPlaybackMode, StatusPlaylist, StatusStyleName, WallpaperId, preset_slideshow_styles,
};

#[cfg(test)]
mod tests;

/// Runtime selection and timing shared by replacement status windows.
pub struct StatusCarousel {
    pub state: StatusPlayback,
    pub state_path: Option<PathBuf>,
    pub presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
    pub current: WallpaperId,
    pub last_switch: Instant,
    failed: HashSet<WallpaperId>,
    all_playlist: StatusPlaylist,
}

impl StatusCarousel {
    /// Open the saved slideshow at its first available wallpaper.
    pub fn new_status_carousel(
        state: StatusPlayback,
        state_path: Option<PathBuf>,
        presets: Option<HashMap<StatusStyleName, PathBuf>>,
    ) -> Self {
        let mut carousel = Self {
            state,
            state_path,
            presets: presets.map(Arc::new),
            current: WallpaperId::PLAIN,
            last_switch: Instant::now(),
            failed: HashSet::new(),
            all_playlist: StatusPlaylist::empty_playlist(ALL_SLIDESHOW_NAME),
        };
        carousel.select_initial_slide();
        carousel
    }

    /// Start the selected slideshow and persist the selection with its settings.
    pub fn play_status_playlist(
        &mut self,
        choice: PlaylistChoice,
        settings: PlaylistSettings,
    ) -> anyhow::Result<()> {
        let mut next = self.state.clone();
        next.settings = settings;
        next.playback = StatusPlaybackMode::Slideshow(choice);
        self.update_status_playback(next)?;
        self.select_initial_slide();
        Ok(())
    }

    fn select_initial_slide(&mut self) {
        if self.state.playback == StatusPlaybackMode::Slideshow(PlaylistChoice::All) {
            self.failed
                .retain(|id| matches!(id, WallpaperId::Imported(_)));
            self.refresh_all_playlist(&mut rand::rng());
        }
        self.select_first_available_slide();
    }

    fn select_first_available_slide(&mut self) {
        self.current = match &self.state.playback {
            StatusPlaybackMode::Fixed(style) if self.available(*style) => *style,
            StatusPlaybackMode::Fixed(_) => WallpaperId::PLAIN,
            StatusPlaybackMode::Slideshow(_) => {
                self.slide_from(None, true).unwrap_or(WallpaperId::PLAIN)
            }
        };
        self.last_switch = Instant::now();
    }

    fn refresh_all_playlist(&mut self, rng: &mut impl Rng) {
        self.all_playlist.styles = preset_slideshow_styles(self.presets.as_deref()).collect();
        self.all_playlist.styles.shuffle(rng);
    }

    /// Return the active slideshow, including the current shuffled order for All.
    pub fn playing_playlist(&self) -> Option<&StatusPlaylist> {
        match &self.state.playback {
            StatusPlaybackMode::Slideshow(PlaylistChoice::All) => Some(&self.all_playlist),
            StatusPlaybackMode::Fixed(_)
            | StatusPlaybackMode::Slideshow(
                PlaylistChoice::Favorites | PlaylistChoice::Custom(_),
            ) => self.state.playing_saved_playlist(),
        }
    }

    fn available(&self, style: WallpaperId) -> bool {
        style == WallpaperId::PLAIN || self.wallpaper_path(style).is_some()
    }

    /// Refresh the preset gallery and retry failed preset artwork.
    pub fn replace_wallpaper_presets(
        &mut self,
        presets: Option<HashMap<StatusStyleName, PathBuf>>,
    ) -> bool {
        let changed = self.presets.as_deref() != presets.as_ref();
        let playing_all = self.state.playback == StatusPlaybackMode::Slideshow(PlaylistChoice::All);
        let retry_failed_presets = self
            .failed
            .iter()
            .any(|id| matches!(id, WallpaperId::Preset(_)));
        if !changed && !retry_failed_presets {
            return false;
        }
        self.presets = presets.map(Arc::new);
        self.failed
            .retain(|id| matches!(id, WallpaperId::Imported(_)));
        if playing_all && changed {
            self.refresh_all_playlist(&mut rand::rng());
        }
        let fallback = self.current == WallpaperId::PLAIN
            && match self.state.playback {
                StatusPlaybackMode::Fixed(id) => id != WallpaperId::PLAIN,
                StatusPlaybackMode::Slideshow(_) => self
                    .playing_playlist()
                    .is_none_or(|list| !list.styles.contains(&WallpaperId::PLAIN)),
            };
        if fallback || !self.available(self.current) {
            self.select_first_available_slide();
        }
        true
    }

    /// The real wallpaper path for a style, if decoding has succeeded or is untried.
    pub fn wallpaper_path(&self, style: WallpaperId) -> Option<&Path> {
        if self.failed.contains(&style) {
            return None;
        }
        self.wallpaper_preview_path(style)
    }

    /// The saved path for a wallpaper the user chose to preview. This also
    /// retries art that failed earlier, because the file may be back.
    pub fn wallpaper_preview_path(&self, style: WallpaperId) -> Option<&Path> {
        style.wallpaper_path(self.presets.as_deref(), &self.state.imports)
    }

    /// Resolve the layout and palette belonging to a wallpaper.
    pub fn wallpaper_style(&self, wallpaper: WallpaperId) -> StatusStyle {
        wallpaper.resolve_wallpaper_style(&self.state.imports)
    }

    /// Save an import or edit and show it as a fixed wallpaper.
    pub fn apply_imported_wallpaper(&mut self, import: ImportedWallpaper) -> anyhow::Result<()> {
        let id = WallpaperId::Imported(import.id);
        let mut next = self.state.clone();
        if let Some(existing) = next
            .imports
            .iter_mut()
            .find(|existing| existing.id == import.id)
        {
            *existing = import;
        } else {
            next.imports.push(import);
        }
        self.save_fixed_wallpaper(id, next)
    }

    /// Show a saved wallpaper after its preview loaded.
    pub fn apply_saved_wallpaper(&mut self, id: WallpaperId) -> anyhow::Result<()> {
        self.save_fixed_wallpaper(id, self.state.clone())
    }

    fn save_fixed_wallpaper(
        &mut self,
        id: WallpaperId,
        mut next: StatusPlayback,
    ) -> anyhow::Result<()> {
        next.playback = StatusPlaybackMode::Fixed(id);
        self.update_status_playback(next)?;
        self.failed.remove(&id);
        self.current = id;
        Ok(())
    }

    /// True when saved playback requests art and none of it can be displayed.
    pub fn playback_art_unavailable(&self) -> bool {
        if self.current != WallpaperId::PLAIN {
            return false;
        }
        match &self.state.playback {
            StatusPlaybackMode::Fixed(id) => *id != WallpaperId::PLAIN,
            StatusPlaybackMode::Slideshow(choice) => {
                self.playing_playlist().is_some_and(|playlist| {
                    (matches!(choice, PlaylistChoice::All) || !playlist.styles.is_empty())
                        && self.slide_from(None, true).is_none()
                })
            }
        }
    }

    /// Find the nearest slideshow entry with an available wallpaper.
    fn slide_from(&self, current: Option<WallpaperId>, forward: bool) -> Option<WallpaperId> {
        self.playing_playlist()?
            .adjacent_playlist_slide(current, forward, |style| self.available(style))
    }

    /// The slideshow wallpaper that a step forward or back shows, with wraparound.
    pub fn adjacent_slide(&self, forward: bool) -> Option<WallpaperId> {
        self.slide_from(Some(self.current), forward)
    }

    /// Show the next or previous slideshow wallpaper and restart its slide timer.
    pub fn step_slideshow(&mut self, forward: bool) {
        if self.playing_playlist().is_none() {
            return;
        }
        if let Some(step) = self.adjacent_slide(forward) {
            self.current = step;
        }
        self.last_switch = Instant::now();
    }

    /// Exclude bad art from later rotation. If it is showing, move to the next
    /// usable slide, or to the solid background.
    pub fn skip_failed_wallpaper(&mut self, style: WallpaperId) {
        self.failed.insert(style);
        if style == self.current {
            self.current = self
                .slide_from(Some(style), true)
                .unwrap_or(WallpaperId::PLAIN);
            self.last_switch = Instant::now();
        }
    }

    /// Save edited slideshows. If the running slideshow no longer has the
    /// current slide, show its first available one.
    pub fn update_slideshow_settings(&mut self, next: StatusPlayback) -> anyhow::Result<()> {
        self.update_status_playback(next)?;
        if matches!(self.state.playback, StatusPlaybackMode::Slideshow(_))
            && self
                .playing_playlist()
                .is_none_or(|list| !list.styles.contains(&self.current))
        {
            self.select_first_available_slide();
        }
        Ok(())
    }

    /// Save changes. The current wallpaper and its slide timer stay as they are.
    pub fn update_status_playback(&mut self, next: StatusPlayback) -> anyhow::Result<()> {
        let path = self
            .state_path
            .as_deref()
            .context("no slideshow state path")?;
        next.save_status_playback(path)?;
        self.state = next;
        Ok(())
    }
}
