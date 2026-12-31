//! Status wallpaper: finds the style wallpaper files in the wallpaper folder.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::wallpaper::style::StatusStyleName;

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
    let mut wallpapers = HashMap::new();
    let mut duplicates = HashSet::new();
    for (style, path, _) in style_wallpaper_files(folder)? {
        if duplicates.contains(&style) {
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

/// Every image in `folder` that is named after a status style, in no fixed order.
pub(crate) fn style_wallpaper_files(
    folder: &Path,
) -> std::io::Result<Vec<(StatusStyleName, PathBuf, std::fs::Metadata)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let extension = path.extension().and_then(|extension| extension.to_str());
        if !extension.is_some_and(|ext| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        }) {
            continue;
        }
        let Some(style) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(StatusStyleName::status_style_from_text)
        else {
            continue;
        };
        if style != StatusStyleName::Plain
            && let Ok(metadata) = path.metadata()
            && metadata.is_file()
        {
            files.push((style, path, metadata));
        }
    }
    Ok(files)
}
