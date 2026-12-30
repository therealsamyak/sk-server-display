//! Slideshow selection for the status display.

use std::{collections::HashMap, num::NonZeroU32, path::PathBuf, time::Duration};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use crate::config::{StatusPlaylist, WallpapersConfig, default_interval_minutes};

use super::{
    import::WallpaperId,
    style::{ALL_STATUS_STYLES, StatusStyleName},
};

mod carousel;

pub use carousel::StatusCarousel;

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

/// The slides of the slideshow on screen and the time for each one.
#[derive(Clone, Copy)]
pub struct PlayingSlideshow<'a> {
    pub items: &'a [WallpaperId],
    pub slide_duration: Duration,
}

impl PlayingSlideshow<'_> {
    /// Select the next or previous available slide, with wraparound.
    fn adjacent_playlist_slide(
        &self,
        current: Option<WallpaperId>,
        forward: bool,
        available: impl Fn(WallpaperId) -> bool,
    ) -> Option<WallpaperId> {
        let index = current.and_then(|current| self.items.iter().position(|&id| id == current));
        super::slide_order::adjacent_slide(self.items.len(), index, forward, |i| {
            available(self.items[i])
        })
        .map(|i| self.items[i])
    }
}

/// All preset artwork, Favorites, or a slideshow of the user. The configuration
/// writes it as `all`, `favorites` or the slideshow name.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "String", into = "String")]
pub enum PlaylistChoice {
    All,
    Favorites,
    Custom(String),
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

impl From<String> for PlaylistChoice {
    fn from(text: String) -> Self {
        match text.as_str() {
            "all" => Self::All,
            "favorites" => Self::Favorites,
            _ => Self::Custom(text),
        }
    }
}

impl From<PlaylistChoice> for String {
    fn from(choice: PlaylistChoice) -> Self {
        match choice {
            PlaylistChoice::All => "all".into(),
            PlaylistChoice::Favorites => "favorites".into(),
            PlaylistChoice::Custom(name) => name,
        }
    }
}

impl StatusPlaylist {
    /// Create an empty slideshow with the default interval.
    pub(super) fn empty_playlist(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            items: Vec::new(),
            interval_minutes: default_interval_minutes(),
        }
    }
}

impl WallpapersConfig {
    /// The wallpaper to hold when no slideshow plays.
    pub fn fixed_wallpaper(&self) -> WallpaperId {
        self.show.unwrap_or(WallpaperId::PLAIN)
    }

    /// Hold one wallpaper. The solid background needs no setting.
    pub(super) fn show_fixed_wallpaper(&mut self, id: WallpaperId) {
        self.play = None;
        self.show = (id != WallpaperId::PLAIN).then_some(id);
    }

    /// The play order that the user can edit. All has none.
    pub(super) fn slideshow_items(&self, choice: &PlaylistChoice) -> Option<&[WallpaperId]> {
        match choice {
            PlaylistChoice::All => None,
            PlaylistChoice::Favorites => Some(&self.favorites),
            PlaylistChoice::Custom(_) => Some(&self.custom_slideshow(choice)?.items),
        }
    }

    pub(super) fn slideshow_items_mut(
        &mut self,
        choice: &PlaylistChoice,
    ) -> anyhow::Result<&mut Vec<WallpaperId>> {
        match choice {
            PlaylistChoice::All => anyhow::bail!("All has no play order"),
            PlaylistChoice::Favorites => Ok(&mut self.favorites),
            PlaylistChoice::Custom(name) => Ok(&mut self.custom_slideshow_mut(name)?.items),
        }
    }

    pub(super) fn slideshow_interval(&self, choice: &PlaylistChoice) -> Option<NonZeroU32> {
        match choice {
            PlaylistChoice::All | PlaylistChoice::Favorites => Some(self.interval_minutes),
            PlaylistChoice::Custom(_) => Some(self.custom_slideshow(choice)?.interval_minutes),
        }
    }

    pub(super) fn set_slideshow_interval(
        &mut self,
        choice: &PlaylistChoice,
        minutes: NonZeroU32,
    ) -> anyhow::Result<()> {
        match choice {
            PlaylistChoice::All | PlaylistChoice::Favorites => self.interval_minutes = minutes,
            PlaylistChoice::Custom(name) => {
                self.custom_slideshow_mut(name)?.interval_minutes = minutes;
            }
        }
        Ok(())
    }

    fn custom_slideshow(&self, choice: &PlaylistChoice) -> Option<&StatusPlaylist> {
        let PlaylistChoice::Custom(name) = choice else {
            return None;
        };
        self.slideshows.iter().find(|list| &list.name == name)
    }

    /// The file can lose a slideshow while Settings is open.
    pub(super) fn custom_slideshow_mut(
        &mut self,
        name: &str,
    ) -> anyhow::Result<&mut StatusPlaylist> {
        self.slideshows
            .iter_mut()
            .find(|list| list.name == name)
            .with_context(|| format!("the configuration has no slideshow {name:?} any more"))
    }
}
