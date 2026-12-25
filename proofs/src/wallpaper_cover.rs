//! Wallpaper cover crop: the region stays inside the image, never grows past
//! the target after clamping each side to `MIN_TARGET_SIDE`, and keeps the
//! thumbnail sums within `u32` for decodable images.

#[path = "../../src/wallpaper/wallpaper_cover.rs"]
mod cover;

#[cfg(kani)]
mod proofs {
    use super::cover::{CoverRegion, MAX_SOURCE_SIDE, MIN_TARGET_SIDE, wallpaper_cover_region};

    fn check_region(image: (u32, u32), target: (u32, u32)) -> CoverRegion {
        let cover = wallpaper_cover_region(image, target);
        let (width, height) = (image.0.max(1), image.1.max(1));
        let (crop_width, crop_height) = cover.crop;
        let (size_width, size_height) = cover.size;
        // The crop is a non-empty region inside the image.
        assert!(crop_width >= 1 && crop_height >= 1);
        assert!(u64::from(cover.x) + u64::from(crop_width) <= u64::from(width));
        assert!(u64::from(cover.y) + u64::from(crop_height) <= u64::from(height));
        // The crop keeps one full side of the image.
        assert!(crop_width == width || crop_height == height);
        // The scaled size never grows the crop or exceeds the target.
        assert!(size_width >= 1 && size_width <= crop_width);
        assert!(size_height >= 1 && size_height <= crop_height);
        assert!(size_width <= target.0.max(MIN_TARGET_SIDE));
        assert!(size_height <= target.1.max(MIN_TARGET_SIDE));
        cover
    }

    /// Any image and target size, including zero and `u32::MAX`.
    #[kani::proof]
    fn cover_region_is_inside_the_image_for_any_size() {
        check_region(kani::any(), kani::any());
    }

    /// For a decodable image, each output pixel averages at most 256 x 256
    /// source pixels, so `imageops::thumbnail` cannot overflow its `u32` sums.
    #[kani::proof]
    fn cover_region_keeps_thumbnail_sums_in_range() {
        let image: (u32, u32) = kani::any();
        kani::assume(image.0 <= MAX_SOURCE_SIDE && image.1 <= MAX_SOURCE_SIDE);
        let cover = check_region(image, kani::any());
        assert!(cover.crop.0 <= cover.size.0 * 256);
        assert!(cover.crop.1 <= cover.size.1 * 256);
    }
}
