//! Wallpaper decoding: decodes an image once, at the size it is drawn.
//!
//! `img(path)` in GPUI keeps the image at its file size. A 3840 x 2160
//! wallpaper on a 1920 x 1080 display then uses four times the memory that
//! the display can show. This module crops and scales the image down before
//! GPUI uploads it to the GPU. The desktop and mobile apps share this file.

use std::{path::Path, sync::Arc};

use anyhow::{Context as _, ensure};
use gpui::{RenderImage, Size};
use image::{
    DynamicImage, Frame, GenericImageView as _, ImageDecoder as _, ImageFormat, ImageReader,
    Limits, imageops, metadata::Orientation,
};

// The proof crate and the mobile crate include this file by path, so name the
// sibling file explicitly.
#[path = "wallpaper_cover.rs"]
mod wallpaper_cover;
use wallpaper_cover::{CoverRegion, wallpaper_cover_region};

/// Largest decoded source image on desktop, before cropping and scaling.
const DESKTOP_DECODE_BYTES: u64 = 384 * 1024 * 1024;

/// Decodes a desktop wallpaper to cover `target`, in physical pixels. This
/// call blocks; run it on a background thread.
pub fn load_status_wallpaper(path: &Path, target: Size<u32>) -> anyhow::Result<Arc<RenderImage>> {
    load_wallpaper_within(path, target, DESKTOP_DECODE_BYTES)
}

/// Decodes the image, crops its centre to the aspect ratio of `target`, and
/// scales it down to `target`. `ObjectFit::Cover` shows only that region, and
/// the result is never larger than `target`, so it fits in a GPU texture.
/// `max_decode_bytes` limits both the file and the decoded source image. A progressive JPEG can briefly need about as much again for its
/// coefficients, so pick the budget with that in mind. This call blocks.
pub fn load_wallpaper_within(
    path: &Path,
    target: Size<u32>,
    max_decode_bytes: u64,
) -> anyhow::Result<Arc<RenderImage>> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("cannot access wallpaper {}", path.display()))?;
    ensure!(metadata.is_file(), "wallpaper must be a regular file");
    ensure!(
        metadata.len() <= max_decode_bytes,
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
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(max_decode_bytes);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .context("wallpaper format is not supported")?;
    ensure!(
        decoder.total_bytes() <= max_decode_bytes,
        "wallpaper exceeds the decoded size limit"
    );
    let orientation = decoder
        .orientation()
        .context("cannot read the wallpaper orientation")?;
    let image = DynamicImage::from_decoder(decoder).context("cannot decode the wallpaper")?;

    // Fit the stored image before rotating it, so the rotation copies only the small result.
    let stored_target = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => Size::new(target.height, target.width),
        _ => target,
    };
    let mut image = cover_crop(image, stored_target);
    image.apply_orientation(orientation);
    let mut pixels = image.into_rgba8();
    // GPUI images are BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

/// Crops and scales `image` as described by `wallpaper_cover_region`, reading
/// the source in place instead of copying the cropped region first.
fn cover_crop(image: DynamicImage, target: Size<u32>) -> DynamicImage {
    let source = (image.width(), image.height());
    let CoverRegion {
        x,
        y,
        crop: (crop_width, crop_height),
        size: (width, height),
    } = wallpaper_cover_region(source, (target.width, target.height));
    if (crop_width, crop_height) == source && (width, height) == source {
        return image;
    }
    match &image {
        DynamicImage::ImageRgb8(pixels) => DynamicImage::ImageRgb8(imageops::thumbnail(
            &*pixels.view(x, y, crop_width, crop_height),
            width,
            height,
        )),
        DynamicImage::ImageRgba8(pixels) => DynamicImage::ImageRgba8(imageops::thumbnail(
            &*pixels.view(x, y, crop_width, crop_height),
            width,
            height,
        )),
        other => DynamicImage::ImageRgba8(imageops::thumbnail(
            &*other.view(x, y, crop_width, crop_height),
            width,
            height,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_targets_keep_thumbnail_sums_in_range() {
        // 5000 x 5000 white pixels into 64 x 64 keeps the u32 sums in range.
        let white = image::RgbImage::from_pixel(5000, 5000, image::Rgb([255; 3]));
        let small = cover_crop(DynamicImage::ImageRgb8(white), Size::new(1, 1));
        assert_eq!((small.width(), small.height()), (64, 64));
        assert_eq!(small.to_rgb8().get_pixel(0, 0).0, [255; 3]);
    }

    // The mobile crate shares this file but has no tempfile dependency.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn decoded_wallpaper_matches_the_display_aspect() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.png");
        image::RgbImage::new(100, 1200).save(&path).unwrap();
        let image = load_wallpaper_within(&path, Size::new(64, 128), 1024 * 1024).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (64, 128));
        // 360 KB of pixels exceeds a 256 KB budget.
        assert!(load_wallpaper_within(&path, Size::new(64, 128), 256 * 1024).is_err());
    }
}
