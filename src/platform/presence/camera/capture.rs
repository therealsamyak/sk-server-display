#[cfg(target_os = "macos")]
use std::sync::mpsc::RecvTimeoutError;
use std::{sync::mpsc::Receiver, time::Duration};

use image::RgbImage;
use nokhwa::{
    Camera,
    pixel_format::RgbFormat,
    utils::{RequestedFormat, RequestedFormatType},
};

use super::{
    PresenceCameraChoice, PresenceFailure, PresenceFrameSource, PresenceSignal, WorkerExit,
    classify_camera_error,
    discovery::{opened_presence_camera_matches, presence_camera_backend},
    formats::{decode_presence_frame, presence_camera_format_candidates},
    presence_stopped,
};

/// Asks for camera access on macOS. Other platforms check access when the
/// camera opens.
#[cfg(target_os = "macos")]
pub(super) fn request_camera_permission(
    stop: &Receiver<()>,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
    // Fake cameras for desktop QA need no access.
    #[cfg(debug_assertions)]
    if std::env::var_os("STATUS_DISPLAY_CAMERA_FIXTURE").is_some() {
        return Ok(());
    }
    if nokhwa::nokhwa_check() {
        return Ok(());
    }
    if !send(PresenceSignal::WaitingForPermission) {
        return Err(WorkerExit::Stopped);
    }
    let (granted_sender, granted) = std::sync::mpsc::channel();
    nokhwa::nokhwa_initialize(move |allowed| {
        if granted_sender.send(allowed).is_err() {
            log::debug!("camera permission answer arrived after presence detection stopped");
        }
    });
    loop {
        match granted.recv_timeout(Duration::from_millis(200)) {
            Ok(true) => return Ok(()),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => {
                return Err(PresenceFailure::PermissionDenied.into());
            }
            Err(RecvTimeoutError::Timeout) if presence_stopped(stop) => {
                return Err(WorkerExit::Stopped);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn request_camera_permission(
    _: &Receiver<()>,
    _: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
    Ok(())
}

/// Queued frames to skip before each check, so the detector sees a new frame.
///
/// Linux V4L2 streams queue four buffers. At one check each second, the oldest
/// queued frame is seconds old. On macOS, nokhwa returns the oldest queued
/// frame and drops the rest, so one skipped read is enough. Windows skips
/// queued frames by read time, see [`QUEUED_FRAME_READ_TIME`].
#[cfg(target_os = "linux")]
const STALE_CAMERA_FRAMES: usize = 4;
#[cfg(target_os = "macos")]
const STALE_CAMERA_FRAMES: usize = 1;

/// A Windows read that ends sooner returned a queued frame. The source reader
/// queues the last few frames, which are up to a third of a second old. A read
/// of a new frame waits for the camera.
#[cfg(target_os = "windows")]
const QUEUED_FRAME_READ_TIME: Duration = Duration::from_millis(5);
/// Most queued frames to skip, for a camera that always answers at once.
#[cfg(target_os = "windows")]
const MAX_QUEUED_FRAMES: usize = 10;

/// Longest time to read the frames for one check.
///
/// With the two-second Linux frame timeout, one check blocks for at most about
/// five seconds, so a worker always stops within the controller's stop grace.
const CAMERA_CHECK_DEADLINE: Duration = Duration::from_secs(3);

impl PresenceFrameSource for Camera {
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
        let started = std::time::Instant::now();
        let mut capture = || {
            let mut result = self.frame();
            // Skip one bad buffer, including during the stale-frame flush.
            // A stalled driver must still respect the overall check deadline.
            if matches!(result, Err(nokhwa::NokhwaError::ReadFrameError(_)))
                && started.elapsed() < CAMERA_CHECK_DEADLINE
            {
                result = self.frame();
            }
            let frame = result.map_err(|error| {
                classify_camera_error(&error, "the camera stopped sending frames")
            })?;
            if started.elapsed() > CAMERA_CHECK_DEADLINE {
                return Err(PresenceFailure::CameraError(
                    "the camera sends frames too slowly".into(),
                ));
            }
            Ok(frame)
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        for _ in 0..STALE_CAMERA_FRAMES {
            capture()?;
        }
        #[cfg(target_os = "windows")]
        for _ in 0..MAX_QUEUED_FRAMES {
            let read_started = std::time::Instant::now();
            let frame = capture()?;
            if read_started.elapsed() >= QUEUED_FRAME_READ_TIME {
                return decode_presence_frame(&frame).map_err(PresenceFailure::CameraError);
            }
        }
        decode_presence_frame(&capture()?).map_err(PresenceFailure::CameraError)
    }
}

/// Image file that stands in for a camera in debug builds. QA replaces the
/// file to make a person arrive or leave.
#[cfg(debug_assertions)]
pub(super) struct FixtureFrame(pub(super) std::path::PathBuf);

#[cfg(debug_assertions)]
impl PresenceFrameSource for FixtureFrame {
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
        image::open(&self.0)
            .map(|image| image.into_rgb8())
            .map_err(|error| PresenceFailure::CameraError(error.to_string()))
    }
}

/// Opens the chosen camera. Stops before the stream starts when detection stopped.
pub(super) fn open_presence_camera(
    choice: PresenceCameraChoice,
    stop: &Receiver<()>,
) -> Result<(Camera, String), WorkerExit> {
    let backend = presence_camera_backend()?;
    #[cfg(debug_assertions)]
    if choice.id.starts_with("fixture-camera-") {
        return Err(PresenceFailure::CameraError("fixture cameras do not open".into()).into());
    }
    // macOS lists both ends of each frame rate range but opens only the top
    // end, so the first listed format can fail. The highest rate always opens.
    let any_format =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = Camera::with_backend(choice.index.clone(), any_format, backend)
        .map_err(|error| classify_camera_error(&error, "could not open the camera"))?;
    // The camera opens by index, which another camera may have taken since
    // discovery. Recheck the camera's ID and name before streaming.
    if !opened_presence_camera_matches(camera.info(), &choice) {
        return Err(PresenceFailure::CameraMissing.into());
    }
    let opened = camera.camera_format();
    let listed = camera.compatible_camera_formats().unwrap_or_else(|error| {
        log::warn!("could not list camera formats: {error}");
        Vec::new()
    });
    log::debug!("camera formats: {listed:?}");
    // Try formats near 640 × 480 first. Stop at the open format: later
    // candidates are farther from that size.
    for format in presence_camera_format_candidates(listed, opened) {
        if format == opened {
            break;
        }
        let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(format));
        match camera.set_camera_requset(exact) {
            Ok(_) => break,
            Err(error) => log::debug!("camera format {format} refused: {error}"),
        }
    }
    if presence_stopped(stop) {
        return Err(WorkerExit::Stopped);
    }
    // A refused format change on Linux can apply the size and pixel format
    // without the frame rate, and leave nokhwa's cached format stale. Read the
    // format that the camera uses, so frames decode with the right layout.
    #[cfg(target_os = "linux")]
    camera
        .refresh_camera_format()
        .map_err(|error| classify_camera_error(&error, "could not read the camera format"))?;
    camera
        .open_stream()
        .map_err(|error| classify_camera_error(&error, "could not start the camera"))?;
    log::info!(
        "camera sleep opened {} at {}",
        choice.name,
        camera.camera_format()
    );
    Ok((camera, choice.name))
}
