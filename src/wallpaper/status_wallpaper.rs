//! Status wallpaper: finds the style wallpaper files in the wallpaper folder.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::wallpaper::status_style::StatusStyleName;

/// Lists the style wallpapers in `folder`: files named after a status style,
/// such as `cyrene-bow.png`. Other files stay unused. A missing folder gives
/// no wallpapers.
pub fn find_style_wallpapers(folder: &Path) -> HashMap<StatusStyleName, PathBuf> {
    read_style_wallpapers(folder).unwrap_or_else(|error| {
        log::warn!("cannot read wallpaper folder {}: {error}", folder.display());
        HashMap::new()
    })
}

pub(crate) fn read_style_wallpapers(
    folder: &Path,
) -> std::io::Result<HashMap<StatusStyleName, PathBuf>> {
    let entries = std::fs::read_dir(folder)?;
    let mut wallpapers = HashMap::new();
    let mut duplicates = HashSet::new();
    for entry in entries {
        let path = entry?.path();
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(extension.as_deref(), Some("png" | "jpg" | "jpeg")) {
            continue;
        }
        let Some(style) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(StatusStyleName::status_style_from_text)
        else {
            continue;
        };
        if style == StatusStyleName::Plain || duplicates.contains(&style) {
            continue;
        }
        if wallpapers.insert(style, path).is_some() {
            wallpapers.remove(&style);
            duplicates.insert(style);
            log::warn!("multiple wallpaper files for {}", style.style_name_text());
        }
    }
    Ok(wallpapers)
}
