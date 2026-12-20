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
/// `max_decode_bytes` limits the decoded source image. This call blocks.
pub fn load_wallpaper_within(
    path: &Path,
    target: Size<u32>,
    max_decode_bytes: u64,
) -> anyhow::Result<Arc<RenderImage>> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("cannot access wallpaper {}", path.display()))?;
    ensure!(metadata.is_file(), "wallpaper must be a regular file");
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
    let source = Size::new(image.width(), image.height());
    let ((x, y, crop), size) = wallpaper_cover_region(source, target);
    if crop == source && size == source {
        return image;
    }
    match &image {
        DynamicImage::ImageRgb8(pixels) => DynamicImage::ImageRgb8(imageops::thumbnail(
            &*pixels.view(x, y, crop.width, crop.height),
            size.width,
            size.height,
        )),
        DynamicImage::ImageRgba8(pixels) => DynamicImage::ImageRgba8(imageops::thumbnail(
            &*pixels.view(x, y, crop.width, crop.height),
            size.width,
            size.height,
        )),
        other => DynamicImage::ImageRgba8(imageops::thumbnail(
            &*other.view(x, y, crop.width, crop.height),
            size.width,
            size.height,
        )),
    }
}

/// The centred region of `image` with the aspect ratio of `target`, as
/// `(x, y, size)`, and the size to scale it to. The scaled size is never
/// larger than `target` or the region.
fn wallpaper_cover_region(
    image: Size<u32>,
    target: Size<u32>,
) -> ((u32, u32, Size<u32>), Size<u32>) {
    let (width, height) = (
        u64::from(image.width.max(1)),
        u64::from(image.height.max(1)),
    );
    let (target_width, target_height) = (
        u64::from(target.width.max(1)),
        u64::from(target.height.max(1)),
    );
    // Compare width / height ratios without floating point.
    let crop = if width * target_height > height * target_width {
        let cropped = (height * target_width / target_height).clamp(1, width);
        Size::new(cropped as u32, height as u32)
    } else {
        let cropped = (width * target_height / target_width).clamp(1, height);
        Size::new(width as u32, cropped as u32)
    };
    let x = (width as u32 - crop.width) / 2;
    let y = (height as u32 - crop.height) / 2;
    let size = if crop.width > target.width && crop.height > target.height {
        Size::new(target.width.max(1), target.height.max(1))
    } else {
        crop
    };
    ((x, y, crop), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_crops_to_the_display_without_growing() {
        let image = Size::new(3840, 2160);
        let target = Size::new(1920, 1080);
        assert_eq!(
            wallpaper_cover_region(image, target),
            ((0, 0, image), target)
        );
        // A taller display crops the sides.
        assert_eq!(
            wallpaper_cover_region(image, Size::new(1920, 1200)),
            ((192, 0, Size::new(3456, 2160)), Size::new(1920, 1200))
        );
        // A smaller image keeps its pixels.
        assert_eq!(
            wallpaper_cover_region(image, Size::new(5120, 2880)),
            ((0, 0, image), image)
        );
    }

    #[test]
    fn extreme_aspect_ratios_never_exceed_the_display() {
        let phone = Size::new(1440, 3000);
        assert_eq!(
            wallpaper_cover_region(Size::new(1800, 12_000), phone),
            ((0, 4125, Size::new(1800, 3750)), phone)
        );
        // Without scaling, cropping alone keeps a narrow image within GPU limits.
        assert_eq!(
            wallpaper_cover_region(Size::new(1000, 12_000), phone),
            ((0, 4958, Size::new(1000, 2083)), Size::new(1000, 2083))
        );
    }

    #[test]
    fn decoded_wallpaper_matches_the_display_aspect() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.png");
        image::RgbImage::new(100, 1200).save(&path).unwrap();
        let image = load_wallpaper_within(&path, Size::new(50, 100), 1024 * 1024).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (50, 100));
        assert!(load_wallpaper_within(&path, Size::new(50, 100), 1024).is_err());
    }
}
