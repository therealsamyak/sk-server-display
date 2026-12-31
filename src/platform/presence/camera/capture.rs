use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use async_channel::Sender;
use image::{ImageFormat, RgbImage};
use nokhwa::{
    Buffer, Camera, NokhwaError,
    pixel_format::RgbFormat,
    utils::{CameraFormat, FrameFormat, RequestedFormat, RequestedFormatType},
};

use super::{
    CAMERA_MISSING_TEXT, CameraSignal, PresenceCameraChoice, camera_error,
    discovery::{camera_backend, camera_choice, camera_failure},
};

/// Asks for camera access on macOS. Other systems check it when the camera opens.
#[cfg(target_os = "macos")]
pub(super) fn request_camera_permission(signals: &Sender<CameraSignal>) -> Result<()> {
    // Fake cameras for desktop QA need no access.
    let fixture = cfg!(debug_assertions) && std::env::var_os(super::discovery::FIXTURE).is_some();
    if fixture || nokhwa::nokhwa_check() {
        return Ok(());
    }
    signals.send_blocking(CameraSignal::WaitingForPermission)?;
    let (granted_sender, granted) = std::sync::mpsc::channel();
    nokhwa::nokhwa_initialize(move |allowed| {
        // The worker can be gone when the user answers.
        granted_sender.send(allowed).ok();
    });
    loop {
        match granted.recv_timeout(Duration::from_millis(200)) {
            Ok(true) => return Ok(()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !signals.is_closed() => {}
            Ok(false) | Err(_) => anyhow::bail!(super::discovery::CAMERA_DENIED_TEXT),
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[expect(clippy::unnecessary_wraps, reason = "macOS can refuse")]
pub(super) fn request_camera_permission(_: &Sender<CameraSignal>) -> Result<()> {
    Ok(())
}

/// A read that ends sooner gave a queued frame, which can be as old as the last check. A
/// read of a new frame waits for the camera.
const QUEUED_FRAME_READ_TIME: Duration = Duration::from_millis(5);
/// Most reads for one check, for a camera that always answers at once.
const MAX_FRAME_READS: usize = 10;
/// Longest time to read the frames for one check.
const CAMERA_CHECK_DEADLINE: Duration = Duration::from_secs(3);

fn read_new_frame(camera: &mut Camera) -> Result<RgbImage> {
    let started = Instant::now();
    let mut reads = 0;
    loop {
        reads += 1;
        let read_started = Instant::now();
        let frame = camera.frame();
        let last = reads >= MAX_FRAME_READS || started.elapsed() >= CAMERA_CHECK_DEADLINE;
        match frame {
            // Skip a bad buffer.
            Err(NokhwaError::ReadFrameError(_)) if !last => {}
            Err(error) => {
                return Err(camera_failure(&error, "the camera stopped sending frames"));
            }
            Ok(_) if started.elapsed() > CAMERA_CHECK_DEADLINE => {
                return Err(camera_error("the camera sends frames too slowly"));
            }
            Ok(frame) if last || read_started.elapsed() >= QUEUED_FRAME_READ_TIME => {
                return decode_frame(&frame);
            }
            Ok(_) => {}
        }
    }
}

fn decode_frame(buffer: &Buffer) -> Result<RgbImage> {
    let error = |error: &dyn std::error::Error| {
        camera_error(format_args!("could not decode a camera frame: {error}"))
    };
    if buffer.source_frame_format() == FrameFormat::MJPEG {
        image::load_from_memory_with_format(buffer.buffer(), ImageFormat::Jpeg)
            .map(image::DynamicImage::into_rgb8)
            .map_err(|cause| error(&cause))
    } else {
        buffer
            .decode_image::<RgbFormat>()
            .map_err(|cause| error(&cause))
    }
}

/// Starts the camera, and gives the function that reads its next new frame.
pub(super) fn open_camera(
    choice: &PresenceCameraChoice,
) -> Result<Box<dyn FnMut() -> Result<RgbImage>>> {
    // QA replaces the image file to make a person arrive or leave.
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("STATUS_DISPLAY_CAMERA_FRAME") {
        return Ok(Box::new(move || {
            image::open(&path)
                .map(image::DynamicImage::into_rgb8)
                .map_err(camera_error)
        }));
    }
    #[cfg(debug_assertions)]
    if std::env::var_os(super::discovery::FIXTURE).is_some() {
        return Err(camera_error("fixture cameras do not open"));
    }
    // macOS lists both ends of each frame rate range but opens only the top end, so the
    // first listed format can fail. The highest rate always opens.
    let any_format =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = Camera::with_backend(choice.index.clone(), any_format, camera_backend()?)
        .map_err(|error| camera_failure(&error, "could not open the camera"))?;
    // The camera opens by index, which another camera can have taken since the list.
    if camera_choice(camera.info()).is_none_or(|opened| opened.id != choice.id) {
        return Err(anyhow!(CAMERA_MISSING_TEXT));
    }
    let opened = camera.camera_format();
    let listed = camera.compatible_camera_formats().unwrap_or_else(|error| {
        log::warn!("could not list camera formats: {error}");
        Vec::new()
    });
    log::debug!("camera formats: {listed:?}");
    for format in formats_better_than(opened, listed) {
        let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(format));
        match camera.set_camera_requset(exact) {
            Ok(_) => break,
            Err(error) => log::debug!("camera format {format} refused: {error}"),
        }
    }
    // A refused format change can apply the size and pixel format without the frame rate,
    // and leave nokhwa's cached format stale. Frames then decode with the wrong layout.
    #[cfg(target_os = "linux")]
    camera
        .refresh_camera_format()
        .map_err(|error| camera_failure(&error, "could not read the camera format"))?;
    camera
        .open_stream()
        .map_err(|error| camera_failure(&error, "could not start the camera"))?;
    let format = camera.camera_format();
    log::info!("camera sleep opened {} at {format}", choice.name);
    Ok(Box::new(move || read_new_frame(&mut camera)))
}

/// Formats to try before the open one, best first: near 640 × 480, then by decoder cost,
/// then the highest frame rate. A small format keeps copies and decoding light.
fn formats_better_than(
    opened: CameraFormat,
    mut formats: Vec<CameraFormat>,
) -> impl Iterator<Item = CameraFormat> {
    // nokhwa lists the wrong formats on macOS, so try common sizes there.
    #[cfg(target_os = "macos")]
    formats.extend(
        [(640, 480), (960, 540), (1280, 720)].map(|(width, height)| {
            let size = nokhwa::utils::Resolution::new(width, height);
            CameraFormat::new(size, opened.format(), opened.frame_rate())
        }),
    );
    formats.retain(|format| format.frame_rate() > 0);
    formats.push(opened);
    formats.sort_by_key(|format| {
        let decoder_cost = match format.format() {
            FrameFormat::MJPEG => 0,
            FrameFormat::YUYV => 1,
            FrameFormat::NV12 => 2,
            FrameFormat::RAWRGB | FrameFormat::RAWBGR => 3,
            FrameFormat::GRAY => 4,
        };
        let (width, height) = (format.width().abs_diff(640), format.height().abs_diff(480));
        let distance = u64::from(width).pow(2) + u64::from(height).pow(2);
        let rate = std::cmp::Reverse(format.frame_rate());
        (distance, decoder_cost, rate)
    });
    formats
        .into_iter()
        .take_while(move |&format| format != opened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::Resolution;

    #[test]
    fn camera_prefers_a_small_compressed_stream() {
        let format = |width, height, kind, rate| {
            CameraFormat::new(Resolution::new(width, height), kind, rate)
        };
        let best = [
            format(640, 480, FrameFormat::MJPEG, 30),
            format(640, 480, FrameFormat::MJPEG, 15),
            format(640, 480, FrameFormat::YUYV, 30),
            format(320, 240, FrameFormat::MJPEG, 30),
        ];
        let opened = format(1920, 1080, FrameFormat::MJPEG, 30);
        let farther = format(3840, 2160, FrameFormat::MJPEG, 30);
        let listed = vec![farther, best[3], opened, best[2], best[1], best[0]];
        let tried: Vec<_> = formats_better_than(opened, listed.clone())
            .filter(|format| listed.contains(format))
            .collect();
        assert!(tried.starts_with(&best));
        assert!(!tried.contains(&farther));
        assert_eq!(formats_better_than(best[0], listed).count(), 0);
    }
}
