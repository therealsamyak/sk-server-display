use std::sync::Arc;

use gpui::{Context, RenderImage};
use image::{Frame, RgbImage};

use super::StatusPresence;

/// Converts a preview frame to a GPUI image. GPUI images are BGRA.
fn presence_preview_render_image(mut frame: RgbImage) -> Arc<RenderImage> {
    // Mirror the frame, as camera previews usually do.
    image::imageops::flip_horizontal_in_place(&mut frame);
    let mut pixels = image::DynamicImage::ImageRgb8(frame).into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

impl StatusPresence {
    /// The newest camera frame for the Advanced page, while the page is open.
    pub(crate) fn presence_preview_image(&self) -> Option<Arc<RenderImage>> {
        self.preview_image.clone()
    }

    /// Starts the camera preview while the Advanced page is open, and stops it after.
    pub(crate) fn set_presence_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        self.preview.set_preview_wanted(open);
        if !open {
            self.clear_presence_preview(cx);
        }
        self.preview_open = open;
        self.sync_presence_session(cx);
    }

    pub(super) fn clear_presence_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.preview_image.take() {
            cx.drop_image(image, None);
        }
    }

    /// Shows the newest preview frame and releases the one it replaces.
    pub(super) fn show_presence_preview(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.preview.take_preview_frame() else {
            return;
        };
        self.clear_presence_preview(cx);
        self.preview_image = Some(presence_preview_render_image(frame));
    }
}

#[cfg(test)]
mod tests {
    use super::{RgbImage, presence_preview_render_image};

    #[test]
    fn camera_preview_is_mirrored_bgra() {
        let mut frame = RgbImage::new(2, 1);
        frame.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        frame.put_pixel(1, 0, image::Rgb([0, 0, 255]));
        let image = presence_preview_render_image(frame);
        let bytes = image.as_bytes(0).unwrap();
        // Blue moves to the left. BGRA puts blue first.
        assert_eq!(&bytes[..4], &[255, 0, 0, 255]);
        assert_eq!(&bytes[4..8], &[0, 0, 255, 255]);
    }
}
