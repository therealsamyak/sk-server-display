//! Convert decoded images to the BGRA bytes that GPUI uploads.

use std::sync::Arc;

use gpui::RenderImage;
use image::{DynamicImage, Frame, RgbImage, RgbaImage};

pub(crate) fn from_image(image: DynamicImage) -> Arc<RenderImage> {
    match image {
        DynamicImage::ImageRgb8(rgb) => from_rgb(&rgb, false),
        other => {
            let mut pixels = other.into_rgba8();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            from_bgra(pixels)
        }
    }
}

/// Add alpha, swap red and blue, and optionally mirror a camera preview
/// without allocating or modifying an intermediate frame.
pub(crate) fn from_rgb(rgb: &RgbImage, mirror: bool) -> Arc<RenderImage> {
    let mut bytes = Vec::with_capacity(rgb.len() / 3 * 4);
    let mut push = |&[r, g, b]: &[u8; 3]| bytes.extend_from_slice(&[b, g, r, 255]);
    let pixels = rgb.as_chunks::<3>().0;
    if mirror && rgb.width() > 0 {
        for row in pixels.chunks_exact(rgb.width() as usize) {
            row.iter().rev().for_each(&mut push);
        }
    } else {
        pixels.iter().for_each(push);
    }
    let pixels = RgbaImage::from_raw(rgb.width(), rgb.height(), bytes)
        .expect("one BGRA pixel for each RGB pixel");
    from_bgra(pixels)
}

fn from_bgra(pixels: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_alpha_and_swaps_color_channels() {
        let rgba = RgbaImage::from_pixel(1, 1, image::Rgba([5, 10, 25, 80]));
        let image = from_image(rgba.into());
        assert_eq!(image.as_bytes(0).unwrap(), &[25, 10, 5, 80]);
    }

    #[test]
    fn mirrors_each_camera_row_independently() {
        let frame = RgbImage::from_raw(2, 2, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]).unwrap();
        let image = from_rgb(&frame, true);
        assert_eq!(
            image.as_bytes(0).unwrap(),
            &[6, 5, 4, 255, 3, 2, 1, 255, 12, 11, 10, 255, 9, 8, 7, 255]
        );
    }
}
