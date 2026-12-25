mod slide_order;
mod status_import;
mod status_picker;
mod status_playlist;
mod status_style;
mod status_wallpaper;
mod wallpaper_decode;

use std::{path::Path, sync::Arc};

use gpui::{RenderImage, Size};

pub(crate) use status_import::{ImportedWallpaper, WallpaperId};
pub(crate) use status_picker::{StatusPicker, StatusPickerEvent};
pub(crate) use status_playlist::{
    PlaylistChoice, StatusCarousel, StatusPlayback, StatusPlaybackMode,
};
pub(crate) use status_style::{
    PLAIN_STATUS_STYLE, PanelGroup, StatusStyle, StyleAnchor, StyleArea, StyleArrangement,
    StylePalette,
};
pub(crate) use status_wallpaper::{find_style_wallpapers, read_style_wallpapers};
pub(crate) use wallpaper_decode::wallpaper_decode_target;

/// Largest decoded source image on desktop, before cropping and scaling.
const DESKTOP_DECODE_BYTES: u64 = 384 * 1024 * 1024;

/// Decodes a desktop wallpaper to cover `target`, in physical pixels. Run this
/// blocking call on a background thread.
pub(crate) fn load_status_wallpaper(
    path: &Path,
    target: Size<u32>,
) -> anyhow::Result<Arc<RenderImage>> {
    wallpaper_decode::load_wallpaper_within(path, target, DESKTOP_DECODE_BYTES)
}
