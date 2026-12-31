//! Wallpaper decoding: decodes an image once, at the size it is drawn.
//!
//! `img(path)` in GPUI keeps the image at its file size. A 3840 x 2160
//! wallpaper on a 1920 x 1080 display then uses four times the memory that
//! the display can show. This module crops and scales the image down before
//! GPUI uploads it to the GPU.

use std::{path::Path, sync::Arc};

use anyhow::{Context as _, ensure};
use gpui::{Pixels, RenderImage, Size};
use image::{
    DynamicImage, GenericImageView as _, ImageDecoder as _, ImageFormat, ImageReader, Limits,
    imageops,
};

mod cover;
use cover::{MAX_SOURCE_SIDE, wallpaper_cover_region};

/// Limit for the file and for the decoded source image. A progressive JPEG can
/// briefly need about as much again for its coefficients.
const MAX_DECODE_BYTES: u64 = 384 * 1024 * 1024;

/// Physical pixel dimensions, rounding each logical dimension up after scaling.
pub(crate) fn wallpaper_decode_target(logical_size: Size<Pixels>, scale: f32) -> Size<u32> {
    logical_size.map(|side| (f32::from(side) * scale).ceil() as u32)
}

/// Decodes the image and keeps only the region that `ObjectFit::Cover` shows at
/// the `target` size. This call blocks.
pub(crate) fn load_status_wallpaper(
    path: &Path,
    target: Size<u32>,
) -> anyhow::Result<Arc<RenderImage>> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("cannot access wallpaper {}", path.display()))?;
    ensure!(metadata.is_file(), "wallpaper must be a regular file");
    ensure!(
        metadata.len() <= MAX_DECODE_BYTES,
        "wallpaper file exceeds the size limit"
    );
    let mut reader = ImageReader::open(path)
        .with_context(|| format!("cannot open wallpaper {}", path.display()))?
        .with_guessed_format()
        .context("cannot read the wallpaper format")?;
    ensure!(
        matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)),
        "wallpaper must be PNG or JPEG"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .context("wallpaper format is not supported")?;
    ensure!(
        decoder.total_bytes() <= MAX_DECODE_BYTES,
        "wallpaper exceeds the decoded size limit"
    );
    let orientation = decoder
        .orientation()
        .context("cannot read the wallpaper orientation")?;
    let image = DynamicImage::from_decoder(decoder).context("cannot decode the wallpaper")?;

    // Fit the stored image before rotating it, so the rotation copies only the small result.
    // EXIF numbers the orientations that swap the sides from 5 to 8.
    let stored_target = if orientation.to_exif() >= 5 {
        Size::new(target.height, target.width)
    } else {
        target
    };
    let mut image = cover_crop(&image, stored_target);
    image.apply_orientation(orientation);
    Ok(crate::render_image::from_image(image))
}

/// Crops and scales `image` in one step, without a copy of the cropped region.
fn cover_crop(image: &DynamicImage, target: Size<u32>) -> DynamicImage {
    let region = wallpaper_cover_region(image.dimensions(), (target.width, target.height));
    let crop = image.view(region.x, region.y, region.crop.0, region.crop.1);
    imageops::thumbnail(&*crop, region.size.0, region.size.1).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_targets_keep_thumbnail_sums_in_range() {
        // 5000 x 5000 white pixels into 64 x 64 keeps the u32 sums in range.
        let white = image::RgbImage::from_pixel(5000, 5000, image::Rgb([255; 3]));
        let small = cover_crop(&DynamicImage::ImageRgb8(white), Size::new(1, 1));
        assert_eq!(small.dimensions(), (64, 64));
        assert_eq!(small.to_rgb8().get_pixel(0, 0).0, [255; 3]);
    }

    #[test]
    fn decoded_wallpaper_matches_the_display_aspect() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.png");
        image::RgbImage::new(100, 1200).save(&path).unwrap();
        let image = load_status_wallpaper(&path, Size::new(64, 128)).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (64, 128));
    }
}
