use std::collections::HashSet;

use image::{ImageFormat, RgbImage};
use nokhwa::{
    Buffer,
    pixel_format::RgbFormat,
    utils::{CameraFormat, FrameFormat},
};

/// Camera resolution that the format choice tries to match.
const PREFERRED_CAMERA_WIDTH: u32 = 640;
const PREFERRED_CAMERA_HEIGHT: u32 = 480;

/// Common camera sizes to try on macOS, where nokhwa lists formats wrongly.
#[cfg(target_os = "macos")]
const MACOS_PRESENCE_CAMERA_SIZES: [(u32, u32); 3] = [(640, 480), (960, 540), (1280, 720)];

/// Formats to try, best first: near 640 × 480, then by decoder cost.
///
/// The open format is a candidate too. A small format keeps camera copies
/// and decoding light. On macOS, nokhwa lists the wrong formats, so the list
/// also has common sizes at the open format's type and frame rate.
pub(super) fn presence_camera_format_candidates(
    mut formats: Vec<CameraFormat>,
    opened: CameraFormat,
) -> Vec<CameraFormat> {
    formats.push(opened);
    #[cfg(target_os = "macos")]
    formats.extend(MACOS_PRESENCE_CAMERA_SIZES.map(|(width, height)| {
        CameraFormat::new(
            nokhwa::utils::Resolution::new(width, height),
            opened.format(),
            opened.frame_rate(),
        )
    }));
    rank_presence_camera_formats(&mut formats);
    let mut seen = HashSet::new();
    formats.retain(|&format| seen.insert(format));
    formats
}

/// Sorts formats that the decoder reads by closeness to 640 × 480.
///
/// Each format comes first at its highest frame rate. macOS lists both ends
/// of a frame rate range, and only the top end opens.
pub(super) fn rank_presence_camera_formats(formats: &mut Vec<CameraFormat>) {
    let format_rank = |format: FrameFormat| match format {
        FrameFormat::MJPEG => 0,
        FrameFormat::YUYV => 1,
        FrameFormat::NV12 => 2,
        FrameFormat::RAWRGB | FrameFormat::RAWBGR => 3,
        FrameFormat::GRAY => 4,
    };
    formats.retain(|format| format.frame_rate() > 0);
    formats.sort_by_key(|format| {
        let width = i64::from(format.width()) - i64::from(PREFERRED_CAMERA_WIDTH);
        let height = i64::from(format.height()) - i64::from(PREFERRED_CAMERA_HEIGHT);
        (
            width * width + height * height,
            format_rank(format.format()),
            std::cmp::Reverse(format.frame_rate()),
        )
    });
}

/// Converts one camera buffer to RGB pixels in memory.
pub(super) fn decode_presence_frame(buffer: &Buffer) -> Result<RgbImage, String> {
    if buffer.source_frame_format() == FrameFormat::MJPEG {
        image::load_from_memory_with_format(buffer.buffer(), ImageFormat::Jpeg)
            .map(|image| image.into_rgb8())
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    } else {
        buffer
            .decode_image::<RgbFormat>()
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    }
}
