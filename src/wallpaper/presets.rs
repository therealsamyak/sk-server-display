//! Finds the preset wallpaper files in the folder of the user.

use std::{
    collections::HashMap,
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

use super::style::StatusStyleName;

/// The image of each preset. A preset with several files has none.
pub type PresetFiles = HashMap<StatusStyleName, PathBuf>;

/// Like [`read_style_wallpapers`]. A folder that the app cannot read gives no wallpapers.
pub fn find_style_wallpapers(folder: &Path) -> PresetFiles {
    read_style_wallpapers(folder).unwrap_or_else(|error| {
        log::warn!("cannot read wallpaper folder {}: {error}", folder.display());
        HashMap::new()
    })
}

pub(crate) fn read_style_wallpapers(folder: &Path) -> io::Result<PresetFiles> {
    let mut files: HashMap<_, Vec<_>> = HashMap::new();
    for (style, path, _) in style_wallpaper_files(folder)? {
        files.entry(style).or_default().push(path);
    }
    files.retain(|style, paths| {
        if paths.len() > 1 {
            log::warn!("multiple wallpaper files for {}", style.style_name_text());
        }
        paths.len() == 1
    });
    let single = files.into_iter();
    Ok(single
        .filter_map(|(style, mut paths)| Some((style, paths.pop()?)))
        .collect())
}

/// Every image in `folder` that is named after a preset, such as `cyrene-bow.png`,
/// in no fixed order.
pub(crate) fn style_wallpaper_files(
    folder: &Path,
) -> io::Result<Vec<(StatusStyleName, PathBuf, Metadata)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if let Some(style) = preset_of_file(&path)
            && let Ok(metadata) = path.metadata()
            && metadata.is_file()
        {
            files.push((style, path, metadata));
        }
    }
    Ok(files)
}

fn preset_of_file(path: &Path) -> Option<StatusStyleName> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let style = StatusStyleName::status_style_from_text(path.file_stem()?.to_str()?)?;
    let is_image = matches!(extension.as_str(), "png" | "jpg" | "jpeg");
    (is_image && style != StatusStyleName::PLAIN).then_some(style)
}
