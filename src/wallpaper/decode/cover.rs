//! Cover-crop arithmetic for wallpapers, without image or GPUI types, so the
//! Kani proofs in `proofs/` can check it for every image and target size.

/// Largest source side accepted by the decoder.
pub const MAX_SOURCE_SIDE: u32 = 16_384;

/// Smallest target side. With the source side limit, each output pixel
/// then averages at most 65,536 source pixels, which keeps the sums in
/// `imageops::thumbnail` within `u32`.
pub const MIN_TARGET_SIDE: u32 = 64;

/// The part of an image that a cover-fitted wallpaper shows, and its drawn size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverRegion {
    pub x: u32,
    pub y: u32,
    /// Width and height of the centred crop.
    pub crop: (u32, u32),
    /// Width and height to scale the crop to.
    pub size: (u32, u32),
}

/// The centred region of an image to cover `target`, and the size to scale
/// it to. Sizes are `(width, height)`. Each requested target side is raised
/// to at least `MIN_TARGET_SIDE`. The scaled size never exceeds the adjusted
/// target or the crop.
pub fn wallpaper_cover_region(image: (u32, u32), target: (u32, u32)) -> CoverRegion {
    let (width, height) = (u64::from(image.0.max(1)), u64::from(image.1.max(1)));
    let target = (target.0.max(MIN_TARGET_SIDE), target.1.max(MIN_TARGET_SIDE));
    let (target_width, target_height) = (u64::from(target.0), u64::from(target.1));
    // Compare width / height ratios without floating point.
    let crop = if width * target_height > height * target_width {
        let cropped = (height * target_width / target_height).clamp(1, width);
        (cropped as u32, height as u32)
    } else {
        let cropped = (width * target_height / target_width).clamp(1, height);
        (width as u32, cropped as u32)
    };
    CoverRegion {
        x: (width as u32 - crop.0) / 2,
        y: (height as u32 - crop.1) / 2,
        crop,
        // Bound each axis on its own, so rounding in the crop cannot exceed the target.
        size: (crop.0.min(target.0), crop.1.min(target.1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(x: u32, y: u32, crop: (u32, u32), size: (u32, u32)) -> CoverRegion {
        CoverRegion { x, y, crop, size }
    }

    #[test]
    fn wallpaper_crops_to_the_display_without_growing() {
        let image = (3840, 2160);
        assert_eq!(
            wallpaper_cover_region(image, (1920, 1080)),
            region(0, 0, image, (1920, 1080))
        );
        // A taller display crops the sides.
        assert_eq!(
            wallpaper_cover_region(image, (1920, 1200)),
            region(192, 0, (3456, 2160), (1920, 1200))
        );
        // A smaller image keeps its pixels.
        assert_eq!(
            wallpaper_cover_region(image, (5120, 2880)),
            region(0, 0, image, image)
        );
    }

    #[test]
    fn extreme_aspect_ratios_never_exceed_the_display() {
        let portrait = (1440, 3000);
        assert_eq!(
            wallpaper_cover_region((1800, 12_000), portrait),
            region(0, 4125, (1800, 3750), portrait)
        );
        // Without scaling, cropping alone keeps a narrow image within GPU limits.
        assert_eq!(
            wallpaper_cover_region((1000, 12_000), portrait),
            region(0, 4958, (1000, 2083), (1000, 2083))
        );
    }

    #[test]
    fn rounding_and_tiny_targets_stay_within_bounds() {
        // The crop rounds to 1080 x 2401; the scaled size must still fit.
        assert_eq!(
            wallpaper_cover_region((2000, 2401), (1080, 2400)).size,
            (1080, 2400)
        );
        let cover = wallpaper_cover_region((900, 16_000), (1, 8192));
        assert!(cover.size.0 <= 64 && cover.size.1 <= 8192, "{cover:?}");
    }
}
