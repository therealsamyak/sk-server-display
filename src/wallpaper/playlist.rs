//! Saved slideshow settings and selection for the status display.

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    path::PathBuf,
    time::Duration,
};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::platform::PresenceSettings;

use super::{
    import::{ImportedWallpaper, WallpaperId},
    style::{ALL_STATUS_STYLES, StatusStyleName},
};

mod carousel;
mod persistence;

pub use carousel::StatusCarousel;

/// The default one-hour slideshow interval.
pub(super) const DEFAULT_SLIDESHOW_INTERVAL: NonZeroU32 = NonZeroU32::MIN.saturating_add(59);

/// The built-in slideshow that rotates all preset artwork.
pub(super) const ALL_SLIDESHOW_NAME: &str = "All";

/// Fixed name of the Favorites list, also in the saved state file.
const FAVORITES_NAME: &str = "Favorites";

/// List the artwork IDs in the current preset gallery in gallery order.
pub(super) fn preset_slideshow_styles(
    presets: Option<&HashMap<StatusStyleName, PathBuf>>,
) -> impl Iterator<Item = WallpaperId> + Clone {
    ALL_STATUS_STYLES
        .into_iter()
        .filter(move |style| {
            *style != StatusStyleName::Plain
                && presets.is_some_and(|paths| paths.contains_key(style))
        })
        .map(WallpaperId::Preset)
}

/// One ordered set of wallpapers and its time per slide.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StatusPlaylist {
    pub name: String,
    pub styles: Vec<WallpaperId>,
    pub interval_minutes: NonZeroU32,
}

impl StatusPlaylist {
    /// Create an empty slideshow with the default interval.
    pub(super) fn empty_playlist(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            styles: Vec::new(),
            interval_minutes: DEFAULT_SLIDESHOW_INTERVAL,
        }
    }

    /// Time to show each available wallpaper.
    pub fn slide_duration(&self) -> Duration {
        Duration::from_secs(u64::from(self.interval_minutes.get()) * 60)
    }

    /// Select the next or previous available slide, with wraparound.
    fn adjacent_playlist_slide(
        &self,
        current: Option<WallpaperId>,
        forward: bool,
        available: impl Fn(WallpaperId) -> bool,
    ) -> Option<WallpaperId> {
        let index =
            current.and_then(|current| self.styles.iter().position(|&style| style == current));
        super::slide_order::adjacent_slide(self.styles.len(), index, forward, |i| {
            available(self.styles[i])
        })
        .map(|i| self.styles[i])
    }
}

/// Favorites and the user-created slideshows.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct PlaylistSettings {
    pub favorites: StatusPlaylist,
    pub slideshows: Vec<StatusPlaylist>,
}

impl Default for PlaylistSettings {
    fn default() -> Self {
        Self {
            favorites: StatusPlaylist::empty_playlist(FAVORITES_NAME),
            slideshows: Vec::new(),
        }
    }
}

impl PlaylistSettings {
    /// Find the saved slideshow named by this selection.
    pub fn selected_playlist(&self, choice: &PlaylistChoice) -> Option<&StatusPlaylist> {
        match choice {
            PlaylistChoice::All => None,
            PlaylistChoice::Favorites => Some(&self.favorites),
            PlaylistChoice::Custom(name) => self.slideshows.iter().find(|list| &list.name == name),
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        let mut names = HashSet::new();
        ensure!(
            self.favorites.name == FAVORITES_NAME,
            "invalid Favorites name"
        );
        for list in std::iter::once(&self.favorites).chain(&self.slideshows) {
            ensure!(
                !list.name.trim().is_empty() && names.insert(list.name.to_lowercase()),
                "slideshow names must be unique and nonempty"
            );
            let styles: HashSet<_> = list.styles.iter().collect();
            ensure!(
                styles.len() == list.styles.len(),
                "a slideshow contains duplicate styles"
            );
        }
        Ok(())
    }
}

/// All preset artwork, Favorites, or a custom slideshow in the user's collection.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PlaylistChoice {
    All,
    Favorites,
    Custom(String),
}

/// Persistent mode: hold one wallpaper or advance an ordered slideshow.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "mode", content = "selection", rename_all = "kebab-case")]
pub enum StatusPlaybackMode {
    Fixed(WallpaperId),
    Slideshow(PlaylistChoice),
}

/// Settings saved beside the hand-written server configuration.
///
/// Absent keys use the default, so older and hand-written files load.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct StatusPlayback {
    /// The user's Stay awake choice, even if the system refuses the request.
    pub keep_awake: bool,
    /// Hide the Dock icon on macOS or the taskbar button on Windows.
    pub hide_app_icon: bool,
    /// Offer release candidates in the update check.
    pub release_candidates: bool,
    pub usage_range: crate::metrics::agent_usage::UsageRange,
    pub settings: PlaylistSettings,
    pub imports: Vec<ImportedWallpaper>,
    pub playback: StatusPlaybackMode,
    /// Camera sleep from the Settings menu.
    pub presence: PresenceSettings,
}

impl Default for StatusPlayback {
    fn default() -> Self {
        Self {
            keep_awake: false,
            hide_app_icon: false,
            release_candidates: false,
            usage_range: Default::default(),
            settings: PlaylistSettings::default(),
            playback: StatusPlaybackMode::Fixed(WallpaperId::PLAIN),
            imports: Vec::new(),
            presence: PresenceSettings::default(),
        }
    }
}

impl StatusPlayback {
    /// Return the current saved playlist when the display plays Favorites or a custom list.
    pub fn playing_saved_playlist(&self) -> Option<&StatusPlaylist> {
        match &self.playback {
            StatusPlaybackMode::Fixed(_) => None,
            StatusPlaybackMode::Slideshow(choice) => self.settings.selected_playlist(choice),
        }
    }
}

#[cfg(test)]
fn temporary_playlist_state() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().expect("temp directory");
    let path = directory.path().join("state.toml");
    (directory, path)
}
