//! Slideshow selection and timing, and the settings in use.

use std::{
    collections::HashSet,
    num::NonZeroU32,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail};
use rand::{Rng, seq::SliceRandom as _};
use serde::{Deserialize, Serialize};

use super::{
    import::WallpaperId,
    presets::PresetFiles,
    style::{StatusStyle, StatusStyleName},
};
use crate::config::{
    CameraSleepConfig, ConfigNotice, ImportedWallpaper, StatusConfig, StatusConfigFile,
    StatusPlaylist, WallpapersConfig,
};

#[cfg(test)]
mod tests;

/// All preset artwork, Favorites, or a slideshow of the user. The configuration
/// writes it as `all`, `favorites` or the slideshow name.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "String", rename_all = "lowercase")]
pub enum PlaylistChoice {
    All,
    Favorites,
    #[serde(untagged)]
    Custom(String),
}

impl From<String> for PlaylistChoice {
    fn from(text: String) -> Self {
        match text.as_str() {
            "all" => Self::All,
            "favorites" => Self::Favorites,
            _ => Self::Custom(text),
        }
    }
}

impl PlaylistChoice {
    /// Name in Settings.
    pub(super) fn slideshow_name(&self) -> &str {
        match self {
            Self::All => "All",
            Self::Favorites => "Favorites",
            Self::Custom(name) => name,
        }
    }
}

/// The play order of a slideshow and the time for each slide.
#[derive(Clone, Copy)]
pub struct Slideshow<'a> {
    pub items: &'a [WallpaperId],
    pub(super) interval_minutes: NonZeroU32,
}

impl Slideshow<'_> {
    pub fn slide_duration(self) -> Duration {
        Duration::from_secs(u64::from(self.interval_minutes.get()) * 60)
    }
}

impl WallpapersConfig {
    /// `None`: the file has no such slideshow any more. All has no saved items.
    pub(super) fn slideshow(&self, choice: &PlaylistChoice) -> Option<Slideshow<'_>> {
        let (items, interval_minutes): (&[_], _) = match choice {
            PlaylistChoice::All => (&[], self.interval_minutes),
            PlaylistChoice::Favorites => (&self.favorites, self.interval_minutes),
            PlaylistChoice::Custom(name) => {
                let list = self.slideshows.iter().find(|list| &list.name == name)?;
                (&list.items, list.interval_minutes)
            }
        };
        Some(Slideshow {
            items,
            interval_minutes,
        })
    }

    pub(super) fn slideshow_interval(&self, choice: &PlaylistChoice) -> NonZeroU32 {
        self.slideshow(choice)
            .map_or(self.interval_minutes, |list| list.interval_minutes)
    }

    /// The items and the interval, to edit them.
    pub(super) fn slideshow_mut(
        &mut self,
        choice: &PlaylistChoice,
    ) -> anyhow::Result<(&mut Vec<WallpaperId>, &mut NonZeroU32)> {
        match choice {
            PlaylistChoice::All => bail!("All has no play order"),
            PlaylistChoice::Favorites => Ok((&mut self.favorites, &mut self.interval_minutes)),
            PlaylistChoice::Custom(name) => {
                let list = self.custom_slideshow_mut(name)?;
                Ok((&mut list.items, &mut list.interval_minutes))
            }
        }
    }

    /// The file can lose a slideshow while Settings is open.
    pub(super) fn custom_slideshow_mut(
        &mut self,
        name: &str,
    ) -> anyhow::Result<&mut StatusPlaylist> {
        let mut lists = self.slideshows.iter_mut();
        lists
            .find(|list| list.name == name)
            .with_context(|| format!("the configuration has no slideshow {name:?} any more"))
    }

    /// The wallpaper to hold when no slideshow plays.
    fn fixed_wallpaper(&self) -> WallpaperId {
        self.show.unwrap_or(WallpaperId::PLAIN)
    }
}

/// The settings in use, and the slideshow selection and timing. Replacement
/// status windows share it.
pub struct StatusCarousel {
    /// The settings that the app applied. The file can have newer ones.
    pub config: StatusConfig,
    pub config_file: StatusConfigFile,
    /// Why the app cannot use the file as it is now.
    pub config_notice: Option<ConfigNotice>,
    pub presets: Option<Arc<PresetFiles>>,
    pub current: WallpaperId,
    pub last_switch: Instant,
    /// Art that the app could not decode. A slideshow skips it.
    failed: HashSet<WallpaperId>,
    /// Shuffled play order of All.
    all_items: Vec<WallpaperId>,
    /// The user turned camera sleep off, and the save failed. The camera then
    /// stays off until a save works.
    pub camera_off_unsaved: bool,
}

impl StatusCarousel {
    /// Open the saved slideshow at its first available wallpaper.
    pub fn new(
        config: StatusConfig,
        config_file: StatusConfigFile,
        presets: Option<PresetFiles>,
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
        carousel.start_wallpapers();
        carousel
    }

    /// Show the first wallpaper of the settings, and try failed art again.
    fn start_wallpapers(&mut self) {
        self.failed.clear();
        self.shuffle_all(&mut rand::rng());
        self.select_first_slide();
    }

    fn shuffle_all(&mut self, rng: &mut impl Rng) {
        let presets = self.presets.as_deref();
        self.all_items = StatusStyleName::artworks()
            .filter(|style| presets.is_some_and(|files| files.contains_key(style)))
            .map(WallpaperId::Preset)
            .collect();
        self.all_items.shuffle(rng);
    }

    fn select_first_slide(&mut self) {
        let fixed = [self.config.wallpapers.fixed_wallpaper()];
        let slides = self
            .playing_playlist()
            .map_or(&fixed[..], |list| list.items);
        let first = slides.iter().copied().find(|&id| self.available(id));
        self.current = first.unwrap_or(WallpaperId::PLAIN);
        self.last_switch = Instant::now();
    }

    /// Keep the current wallpaper only if the settings still have it.
    fn replace_removed_slide(&mut self) {
        let wanted = match self.playing_playlist() {
            Some(list) => list.items.contains(&self.current),
            None => self.current == self.config.wallpapers.fixed_wallpaper(),
        };
        if !wanted || !self.available(self.current) {
            self.select_first_slide();
        }
    }

    /// The active slideshow, with the current shuffled order for All.
    pub fn playing_playlist(&self) -> Option<Slideshow<'_>> {
        let choice = self.config.wallpapers.play.as_ref()?;
        let mut list = self.config.wallpapers.slideshow(choice)?;
        if *choice == PlaylistChoice::All {
            list.items = &self.all_items;
        }
        Some(list)
    }

    fn available(&self, id: WallpaperId) -> bool {
        id == WallpaperId::PLAIN || self.wallpaper_path(id).is_some()
    }

    /// The path of a wallpaper, unless its art failed to decode.
    pub fn wallpaper_path(&self, id: WallpaperId) -> Option<&Path> {
        let path = self.wallpaper_preview_path(id)?;
        (!self.failed.contains(&id)).then_some(path)
    }

    /// The saved path for a wallpaper the user chose to preview. This also
    /// retries art that failed earlier, because the file may be back.
    pub fn wallpaper_preview_path(&self, id: WallpaperId) -> Option<&Path> {
        id.wallpaper_path(self.presets.as_deref(), &self.config.wallpapers.images)
    }

    /// Resolve the layout and palette belonging to a wallpaper.
    pub fn wallpaper_style(&self, id: WallpaperId) -> StatusStyle {
        id.resolve_wallpaper_style(&self.config.wallpapers.images)
    }

    /// True when the settings ask for art and none of it can be displayed.
    pub fn playback_art_unavailable(&self) -> bool {
        let wallpapers = &self.config.wallpapers;
        self.current == WallpaperId::PLAIN
            && match self.playing_playlist() {
                None => wallpapers.fixed_wallpaper() != WallpaperId::PLAIN,
                Some(list) if list.items.is_empty() => wallpapers.play == Some(PlaylistChoice::All),
                Some(list) => !list.items.contains(&WallpaperId::PLAIN),
            }
    }

    /// The next or previous available slide, with wraparound.
    pub fn adjacent_slide(&self, forward: bool) -> Option<WallpaperId> {
        let items = self.playing_playlist()?.items;
        let current = items.iter().position(|&id| id == self.current)?;
        let others = items[current + 1..].iter().chain(&items[..current]);
        let mut order: Vec<_> = others.copied().collect();
        if !forward {
            order.reverse();
        }
        // A slideshow with no other available slide stays at this one.
        order.push(self.current);
        order.into_iter().find(|&id| self.available(id))
    }

    /// Only the current slide and its two neighbors can be part of a swipe.
    /// The next one comes first. Short slideshows repeat a neighbor.
    pub fn transition_images(&self) -> impl Iterator<Item = (WallpaperId, &Path)> + Clone {
        let current = self.playing_playlist().map(|_| self.current);
        let slides = [
            self.adjacent_slide(true),
            self.adjacent_slide(false),
            current,
        ];
        let mut images: Vec<(WallpaperId, &Path)> = Vec::new();
        for id in slides.into_iter().flatten() {
            if let Some(path) = self.wallpaper_path(id)
                && images.iter().all(|(seen, _)| *seen != id)
            {
                images.push((id, path));
            }
        }
        images.into_iter()
    }

    /// Show the next or previous slideshow wallpaper and restart its slide timer.
    pub fn step_slideshow(&mut self, forward: bool) {
        if let Some(step) = self.adjacent_slide(forward) {
            self.current = step;
        }
        self.last_switch = Instant::now();
    }

    /// Exclude bad art from later rotation. If it is showing, move to the next
    /// usable slide, or to the solid background.
    pub fn skip_failed_wallpaper(&mut self, id: WallpaperId) {
        self.failed.insert(id);
        if id == self.current {
            self.current = self.adjacent_slide(true).unwrap_or(WallpaperId::PLAIN);
            self.last_switch = Instant::now();
        }
    }

    /// Save the selected slideshow and its interval, and start it.
    pub fn play_status_playlist(
        &mut self,
        choice: &PlaylistChoice,
        interval: Option<NonZeroU32>,
    ) -> anyhow::Result<()> {
        self.change_config(&|config| {
            if let Some(interval) = interval {
                *config.wallpapers.slideshow_mut(choice)?.1 = interval;
            }
            config.wallpapers.show = None;
            config.wallpapers.play = Some(choice.clone());
            Ok(())
        })?;
        self.start_wallpapers();
        Ok(())
    }

    /// Save a wallpaper that loaded in the preview, and hold it. A `draft` is the
    /// new or edited image with this ID.
    pub fn show_wallpaper(
        &mut self,
        id: WallpaperId,
        draft: Option<&ImportedWallpaper>,
    ) -> anyhow::Result<()> {
        let is_new = id
            .find_imported_wallpaper(&self.config.wallpapers.images)
            .is_none();
        self.change_config(&|config| {
            let wallpapers = &mut config.wallpapers;
            if let Some(draft) = draft {
                let mut images = wallpapers.images.iter_mut();
                match images.find(|image| image.id == draft.id) {
                    Some(image) if is_new => {
                        bail!(
                            "the configuration already has an image {:?}",
                            image.id.text()
                        )
                    }
                    Some(image) => *image = draft.clone(),
                    None => wallpapers.images.push(draft.clone()),
                }
            }
            wallpapers.play = None;
            // The solid background needs no key.
            wallpapers.show = (id != WallpaperId::PLAIN).then_some(id);
            Ok(())
        })?;
        self.failed.remove(&id);
        self.current = id;
        Ok(())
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
            config.camera_sleep.enabled &= !camera_off;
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
        let mut next = self.config.camera_sleep.clone();
        change(&mut next);
        let result = self.change_config(&|config| {
            change(&mut config.camera_sleep);
            Ok(())
        });
        if result.is_err() && self.config.camera_sleep.enabled && !next.enabled {
            self.keep_camera_off();
        }
        result
    }

    /// Keep the camera off, although the file has it on.
    pub fn keep_camera_off(&mut self) {
        self.config.camera_sleep.enabled = false;
        self.camera_off_unsaved = true;
    }

    /// Use new images of the presets folder. Returns the same as `replace_config`.
    pub fn replace_wallpaper_presets(&mut self, presets: Option<PresetFiles>) -> bool {
        self.replace_config(self.config.clone(), self.config_file.clone(), presets)
    }

    /// Use the settings of a reloaded file, and try failed art again. Returns
    /// whether the wallpaper on screen or its images can be different.
    pub fn replace_config(
        &mut self,
        config: StatusConfig,
        config_file: StatusConfigFile,
        presets: Option<PresetFiles>,
    ) -> bool {
        let old = std::mem::replace(&mut self.config, config).wallpapers;
        self.config_file = config_file;
        if self.camera_off_unsaved {
            self.keep_camera_off();
        }
        let presets_changed = self.presets.as_deref() != presets.as_ref();
        let new = &self.config.wallpapers;
        if !presets_changed && self.failed.is_empty() && *new == old {
            return false;
        }
        let selection_changed = (new.show, &new.play) != (old.show, &old.play);
        self.failed.clear();
        if presets_changed {
            self.presets = presets.map(Arc::new);
            self.shuffle_all(&mut rand::rng());
        }
        if selection_changed {
            self.start_wallpapers();
        } else {
            self.replace_removed_slide();
        }
        true
    }
}
