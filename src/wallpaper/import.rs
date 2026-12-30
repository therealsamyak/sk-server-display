//! Local wallpaper identity and editable display settings.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Deserializer, Serialize};

use super::style::{
    NO_AREA, PLAIN_STATUS_STYLE, PanelGroup, StatusStyle, StatusStyleName, StyleAnchor, StyleArea,
    StyleArrangement, StyleTone, status_style_by_name,
};
use crate::config::{ImportedWallpaper, is_reserved_image_id};

/// ID of an image in `[[wallpapers.images]]`, such as `lake`.
///
/// It copies like a preset name. Each distinct ID stays in memory until the
/// app quits, and there are few of them.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq, Hash)]
pub struct ImageId(&'static str);

impl ImageId {
    pub fn new(text: &str) -> Self {
        static IDS: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
        let mut ids = IDS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(id) = ids.get(text) {
            return Self(id);
        }
        let id: &'static str = Box::leak(text.into());
        ids.insert(id);
        Self(id)
    }

    /// A free ID made from the name of an image, such as `night-lake`.
    pub(crate) fn from_image_name(name: &str, images: &[ImportedWallpaper]) -> Self {
        let words: Vec<_> = name
            .split(|letter: char| !letter.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        let base: String = words.join("-").chars().take(40).collect();
        let base = match base.trim_end_matches('-') {
            "" => "image",
            base => base,
        };
        let taken =
            |id: &str| is_reserved_image_id(id) || images.iter().any(|image| image.id.0 == id);
        let mut id = base.to_owned();
        let mut number = 2;
        while taken(&id) {
            id = format!("{base}-{number}");
            number += 1;
        }
        Self::new(&id)
    }

    pub fn text(self) -> &'static str {
        self.0
    }
}

impl<'de> Deserialize<'de> for ImageId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(|text| Self::new(&text))
    }
}

/// A wallpaper selection: a preset ID, or the ID of one of the user's images.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(from = "String", into = "String")]
pub enum WallpaperId {
    Preset(StatusStyleName),
    Imported(ImageId),
}

impl From<String> for WallpaperId {
    fn from(text: String) -> Self {
        Self::from_text(&text)
    }
}

impl From<WallpaperId> for String {
    fn from(id: WallpaperId) -> Self {
        id.wallpaper_key().into()
    }
}

impl WallpaperId {
    /// A text that is not a preset ID names an image, which may not exist.
    pub fn from_text(text: &str) -> Self {
        StatusStyleName::status_style_from_text(text)
            .map_or_else(|| Self::Imported(ImageId::new(text)), Self::Preset)
    }

    /// Select the neutral background with no image.
    pub const PLAIN: Self = Self::Preset(StatusStyleName::Plain);

    /// Find the import with this wallpaper's stable ID.
    pub(super) fn find_imported_wallpaper(
        self,
        imports: &[ImportedWallpaper],
    ) -> Option<&ImportedWallpaper> {
        match self {
            Self::Preset(_) => None,
            Self::Imported(id) => imports.iter().find(|entry| entry.id == id),
        }
    }

    /// Resolve this wallpaper's saved image path.
    pub(super) fn wallpaper_path<'a>(
        self,
        presets: Option<&'a HashMap<StatusStyleName, PathBuf>>,
        imports: &'a [ImportedWallpaper],
    ) -> Option<&'a Path> {
        match self {
            Self::Preset(preset) => presets?.get(&preset).map(PathBuf::as_path),
            Self::Imported(_) => self
                .find_imported_wallpaper(imports)
                .map(|entry| entry.path.as_path()),
        }
    }

    /// Resolve this wallpaper's layout and palette, using the neutral style for a missing import.
    pub(crate) fn resolve_wallpaper_style(self, imports: &[ImportedWallpaper]) -> StatusStyle {
        match self {
            Self::Preset(preset) => *status_style_by_name(preset),
            Self::Imported(_) => self
                .find_imported_wallpaper(imports)
                .map_or(PLAIN_STATUS_STYLE, ImportedWallpaper::wallpaper_style),
        }
    }

    /// The ID as the configuration writes it. Also the element ID of its card.
    pub fn wallpaper_key(self) -> &'static str {
        match self {
            Self::Preset(preset) => preset.style_name_text(),
            Self::Imported(id) => id.text(),
        }
    }

    /// The name to show: the name of an image, or the preset's title.
    pub(crate) fn wallpaper_title(self, imports: &[ImportedWallpaper]) -> String {
        if self == Self::PLAIN {
            return "Solid background".into();
        }
        if let Some(import) = self.find_imported_wallpaper(imports) {
            return import.wallpaper_name().to_owned();
        }
        self.wallpaper_key()
            .split('-')
            .map(|word| {
                let mut letters = word.chars();
                let mut title = String::with_capacity(word.len());
                if let Some(first) = letters.next() {
                    title.extend(first.to_uppercase());
                }
                title.push_str(letters.as_str());
                title
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl ImportedWallpaper {
    /// Name in Settings: the user's name for it, or the ID.
    pub fn wallpaper_name(&self) -> &str {
        self.name.as_deref().unwrap_or(self.id.text())
    }

    /// Derive the complete display style for this image.
    pub fn wallpaper_style(&self) -> StatusStyle {
        let mut style = PLAIN_STATUS_STYLE;
        let (scrim, panel) = match self.appearance {
            PanelAppearance::Glass => (0.32, 0.78),
            PanelAppearance::Opaque => (0.48, 1.0),
        };
        style.palette.scrim = StyleTone(0, scrim);
        style.palette.panel.1 = panel;
        style.arrangement = self.placement.wallpaper_arrangement();
        style
    }
}

/// Panel and clock placement relative to the image.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PanelPlacement {
    #[default]
    Bottom,
    Left,
    Right,
    Split,
}

impl PanelPlacement {
    fn wallpaper_arrangement(self) -> StyleArrangement {
        const SIDE: StyleArea = StyleArea {
            width: 0.56,
            clock: Some(StyleAnchor::Top),
            groups: &[PanelGroup::Hosts, PanelGroup::Others],
            panels: StyleAnchor::Bottom,
        };
        match self {
            Self::Bottom => StyleArrangement::Band,
            Self::Left => StyleArrangement::Sides {
                left: SIDE,
                right: NO_AREA,
            },
            Self::Right => StyleArrangement::Sides {
                left: StyleArea {
                    width: 0.30,
                    clock: Some(StyleAnchor::Top),
                    ..NO_AREA
                },
                right: StyleArea {
                    clock: None,
                    ..SIDE
                },
            },
            Self::Split => StyleArrangement::Sides {
                left: StyleArea {
                    width: 0.28,
                    groups: &[PanelGroup::Hosts],
                    ..SIDE
                },
                right: StyleArea {
                    width: 0.30,
                    clock: None,
                    groups: &[PanelGroup::Others],
                    ..SIDE
                },
            },
        }
    }
}

/// Contrast and opacity of the wallpaper scrim and metric panels.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PanelAppearance {
    #[default]
    Glass,
    Opaque,
}
