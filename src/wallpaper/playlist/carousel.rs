use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use rand::{Rng, seq::SliceRandom as _};

use crate::{
    config::{
        CameraSleepConfig, ConfigNotice, ImportedWallpaper, StatusConfig, StatusConfigFile,
        WallpapersConfig,
    },
    wallpaper::style::StatusStyle,
};

use super::{
    PlayingSlideshow, PlaylistChoice, StatusStyleName, WallpaperId, preset_slideshow_styles,
};

#[cfg(test)]
mod tests;

/// The settings in use, and the slideshow selection and timing. Replacement
/// status windows share it.
pub struct StatusCarousel {
    /// The settings that the app applied. The file can have newer ones.
    pub config: StatusConfig,
    pub config_file: StatusConfigFile,
    /// Why the app cannot use the file as it is now.
    pub config_notice: Option<ConfigNotice>,
    pub presets: Option<Arc<HashMap<StatusStyleName, PathBuf>>>,
    pub current: WallpaperId,
    pub last_switch: Instant,
    failed: HashSet<WallpaperId>,
    /// Shuffled play order of All.
    all_items: Vec<WallpaperId>,
    /// The user turned camera sleep off, and the save failed. The camera then
    /// stays off until a save works.
    camera_off_unsaved: bool,
}

impl StatusCarousel {
    /// Open the saved slideshow at its first available wallpaper.
    pub fn new(
        config: StatusConfig,
        config_file: StatusConfigFile,
        presets: Option<HashMap<StatusStyleName, PathBuf>>,
    ) -> Self {
        let mut carousel = Self {
            config,
            config_file,
            config_notice: None,
            presets: presets.map(Arc::new),
            current: WallpaperId::PLAIN,
            last_switch: Instant::now(),
            failed: HashSet::new(),
            all_items: Vec::new(),
            camera_off_unsaved: false,
        };
        carousel.select_initial_slide();
        carousel
    }

    /// Save the selected slideshow and its interval, and start it.
    pub fn play_status_playlist(
        &mut self,
        choice: &PlaylistChoice,
        interval: Option<NonZeroU32>,
    ) -> anyhow::Result<()> {
        self.change_config(&|config| {
            let wallpapers = &mut config.wallpapers;
            if let Some(interval) = interval {
                wallpapers.set_slideshow_interval(choice, interval)?;
            }
            wallpapers.show = None;
            wallpapers.play = Some(choice.clone());
            Ok(())
        })?;
        self.select_initial_slide();
        Ok(())
    }

    fn select_initial_slide(&mut self) {
        if self.playing_all() {
            self.failed
                .retain(|id| matches!(id, WallpaperId::Imported(_)));
            self.refresh_all_playlist(&mut rand::rng());
        }
        self.select_first_available_slide();
    }

    fn select_first_available_slide(&mut self) {
        let fixed = self.config.wallpapers.fixed_wallpaper();
        self.current = if self.config.wallpapers.play.is_some() {
            self.slide_from(None, true).unwrap_or(WallpaperId::PLAIN)
        } else if self.available(fixed) {
            fixed
        } else {
            WallpaperId::PLAIN
        };
        self.last_switch = Instant::now();
    }

    fn refresh_all_playlist(&mut self, rng: &mut impl Rng) {
        self.all_items = preset_slideshow_styles(self.presets.as_deref()).collect();
        self.all_items.shuffle(rng);
    }

    /// Whether the All slideshow plays.
    pub fn playing_all(&self) -> bool {
        self.config.wallpapers.play == Some(PlaylistChoice::All)
    }

    /// Return the active slideshow, including the current shuffled order for All.
    pub fn playing_playlist(&self) -> Option<PlayingSlideshow<'_>> {
        let wallpapers = &self.config.wallpapers;
        let choice = wallpapers.play.as_ref()?;
        let items = match choice {
            PlaylistChoice::All => &self.all_items,
            _ => wallpapers.slideshow_items(choice)?,
        };
        let minutes = u64::from(wallpapers.slideshow_interval(choice)?.get());
        Some(PlayingSlideshow {
            items,
            slide_duration: Duration::from_secs(minutes * 60),
        })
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
        if self.playing_all() && changed {
            self.refresh_all_playlist(&mut rand::rng());
        }
        let fallback = self.current == WallpaperId::PLAIN
            && match self.playing_playlist() {
                None => self.config.wallpapers.fixed_wallpaper() != WallpaperId::PLAIN,
                Some(list) => !list.items.contains(&WallpaperId::PLAIN),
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
        style.wallpaper_path(self.presets.as_deref(), &self.config.wallpapers.images)
    }

    /// Resolve the layout and palette belonging to a wallpaper.
    pub fn wallpaper_style(&self, wallpaper: WallpaperId) -> StatusStyle {
        wallpaper.resolve_wallpaper_style(&self.config.wallpapers.images)
    }

    /// Save an import or edit and show it as a fixed wallpaper.
    pub fn apply_imported_wallpaper(&mut self, import: ImportedWallpaper) -> anyhow::Result<()> {
        let id = WallpaperId::Imported(import.id);
        let has_image = |wallpapers: &WallpapersConfig| {
            wallpapers.images.iter().any(|image| image.id == import.id)
        };
        let is_new = !has_image(&self.config.wallpapers);
        self.save_fixed_wallpaper(id, &|wallpapers| {
            if is_new {
                ensure!(
                    !has_image(wallpapers),
                    "the configuration already has an image {:?}",
                    import.id.text()
                );
                wallpapers.images.push(import.clone());
                return Ok(());
            }
            *wallpapers
                .images
                .iter_mut()
                .find(|image| image.id == import.id)
                .context("the configuration does not have this image any more")? = import.clone();
            Ok(())
        })
    }

    /// Show a saved wallpaper after its preview loaded.
    pub fn apply_saved_wallpaper(&mut self, id: WallpaperId) -> anyhow::Result<()> {
        self.save_fixed_wallpaper(id, &|_| Ok(()))
    }

    fn save_fixed_wallpaper(
        &mut self,
        id: WallpaperId,
        change: &dyn Fn(&mut WallpapersConfig) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.change_config(&|config| {
            change(&mut config.wallpapers)?;
            config.wallpapers.show_fixed_wallpaper(id);
            Ok(())
        })?;
        self.failed.remove(&id);
        self.current = id;
        Ok(())
    }

    /// True when saved playback requests art and none of it can be displayed.
    pub fn playback_art_unavailable(&self) -> bool {
        if self.current != WallpaperId::PLAIN {
            return false;
        }
        match self.playing_playlist() {
            None => self.config.wallpapers.fixed_wallpaper() != WallpaperId::PLAIN,
            Some(playlist) => {
                (self.playing_all() || !playlist.items.is_empty())
                    && self.slide_from(None, true).is_none()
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

    /// Only the current slide and its two neighbors can be part of a swipe.
    /// Short playlists can have the same neighbor on both sides.
    pub fn transition_images(&self) -> impl Iterator<Item = (WallpaperId, &Path)> + Clone {
        let current = self.playing_playlist().map(|_| self.current);
        let next = self.adjacent_slide(true).filter(|id| Some(*id) != current);
        let previous = self
            .adjacent_slide(false)
            .filter(|id| Some(*id) != current && Some(*id) != next);
        [next, previous, current]
            .into_iter()
            .flatten()
            .filter_map(|id| Some((id, self.wallpaper_path(id)?)))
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

    /// Give the current slide its full time again, such as after the display slept.
    pub fn restart_slide_timer(&mut self) {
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
    pub fn change_wallpapers(
        &mut self,
        change: &dyn Fn(&mut WallpapersConfig) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        self.change_config(&|config| change(&mut config.wallpapers))?;
        self.replace_removed_slide();
        Ok(())
    }

    fn replace_removed_slide(&mut self) {
        if self
            .playing_playlist()
            .is_some_and(|list| !list.items.contains(&self.current))
        {
            self.select_first_available_slide();
        }
    }

    /// Save one change in the file and in the settings in use. The current
    /// wallpaper and its slide timer stay as they are.
    ///
    /// Other new settings in the file are not in use before the next reload.
    pub fn change_config(
        &mut self,
        change: &dyn Fn(&mut StatusConfig) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let camera_off = self.camera_off_unsaved;
        let change = |config: &mut StatusConfig| {
            if camera_off {
                config.camera_sleep.enabled = false;
            }
            change(config)
        };
        let mut next = self.config.clone();
        change(&mut next)?;
        self.config_file.change_status_config(&change)?;
        self.config = next;
        self.camera_off_unsaved = false;
        Ok(())
    }

    /// Save a camera sleep change. Turning detection off works even if the save
    /// fails, and the next successful save writes it.
    pub fn change_camera_sleep(
        &mut self,
        change: &dyn Fn(&mut CameraSleepConfig),
    ) -> anyhow::Result<()> {
        let result = self.change_config(&|config| {
            change(&mut config.camera_sleep);
            Ok(())
        });
        if result.is_err() {
            let mut next = self.config.camera_sleep.clone();
            change(&mut next);
            if self.config.camera_sleep.enabled && !next.enabled {
                self.config.camera_sleep.enabled = false;
                self.camera_off_unsaved = true;
            }
        }
        result
    }

    /// Whether the user turned camera sleep off and the file does not say so.
    #[cfg(any(target_os = "linux", test))]
    pub fn camera_off_unsaved(&self) -> bool {
        self.camera_off_unsaved
    }

    /// Keep the camera off, although the file has it on.
    pub fn keep_camera_off(&mut self) {
        self.config.camera_sleep.enabled = false;
        self.camera_off_unsaved = true;
    }

    /// Use the settings of a reloaded file. Returns whether the wallpaper on
    /// screen or its images can be different.
    pub fn replace_config(
        &mut self,
        config: StatusConfig,
        config_file: StatusConfigFile,
        presets: Option<HashMap<StatusStyleName, PathBuf>>,
    ) -> bool {
        let old = std::mem::replace(&mut self.config, config).wallpapers;
        self.config_file = config_file;
        if self.camera_off_unsaved {
            self.keep_camera_off();
        }
        let presets_changed = self.replace_wallpaper_presets(presets);
        let new = &self.config.wallpapers;
        if *new == old {
            return presets_changed;
        }
        let selection_changed = (new.show, &new.play) != (old.show, &old.play);
        // The images can have other paths now.
        self.failed
            .retain(|id| matches!(id, WallpaperId::Preset(_)));
        if selection_changed
            || (self.config.wallpapers.play.is_none()
                && self.current != self.config.wallpapers.fixed_wallpaper())
        {
            self.select_initial_slide();
        } else {
            self.replace_removed_slide();
        }
        true
    }
}
