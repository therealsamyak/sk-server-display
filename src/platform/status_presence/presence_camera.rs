//! Camera worker for presence detection.
//!
//! The worker runs on its own thread because camera APIs block. It reads one
//! frame each second, asks the person detector about it, and drops it. No
//! frame leaves this thread, and no frame is written to disk.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::Duration,
};

use image::{ImageFormat, RgbImage};
use nokhwa::{
    Buffer, Camera, NokhwaError,
    pixel_format::RgbFormat,
    utils::{CameraFormat, FrameFormat, RequestedFormat, RequestedFormatType},
};

use super::presence_detector::PersonDetector;

/// Time between camera frames that the detector reads.
pub(super) const PRESENCE_FRAME_INTERVAL: Duration = Duration::from_secs(1);
/// Camera resolution that the format choice tries to match.
const PREFERRED_CAMERA_WIDTH: u32 = 640;
const PREFERRED_CAMERA_HEIGHT: u32 = 480;

/// Message from the camera worker to the presence controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PresenceSignal {
    /// The operating system shows the camera permission prompt.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(
            dead_code,
            reason = "only macOS asks for camera access before the camera opens"
        )
    )]
    WaitingForPermission,
    /// The camera streams frames.
    CameraReady { name: String },
    /// The detector checked one frame.
    FrameChecked { person: bool },
    /// Detection stopped. The controller retries later.
    Failed(PresenceFailure),
}

/// Reason that presence detection cannot run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PresenceFailure {
    /// The user or the operating system denied camera access.
    PermissionDenied,
    /// No camera is connected.
    NoCamera,
    /// The camera could not open, or it stopped sending frames.
    CameraError(String),
    /// The person detector could not run.
    DetectorError(String),
}

impl PresenceFailure {
    /// Text for the Wallpaper settings status line.
    pub(crate) fn presence_failure_text(&self) -> String {
        match self {
            Self::PermissionDenied => CAMERA_DENIED_TEXT.into(),
            Self::NoCamera => "No camera found.".into(),
            Self::CameraError(error) => format!("Camera unavailable: {error}."),
            Self::DetectorError(error) => format!("Person detection unavailable: {error}."),
        }
    }
}

#[cfg(target_os = "macos")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access is denied. Allow it in System Settings > Privacy & Security > Camera.";
#[cfg(target_os = "windows")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access is denied. Allow desktop apps in Settings > Privacy & security > Camera.";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CAMERA_DENIED_TEXT: &str =
    "Camera access is denied. Check the permissions of the camera device.";

/// Source of camera frames for the detection loop.
pub(super) trait PresenceFrameSource {
    /// Reads the next frame as RGB pixels.
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure>;
}

/// Why the worker ends.
enum WorkerExit {
    /// The controller dropped its channels.
    Stopped,
    Failed(PresenceFailure),
}

/// Returns true after the controller drops the stop sender.
fn presence_stopped(stop: &Receiver<()>) -> bool {
    matches!(stop.try_recv(), Err(TryRecvError::Disconnected))
}

/// Reads, checks, and drops one frame per interval until a stop or a failure.
///
/// `send` returns false when the controller no longer listens.
pub(super) fn run_presence_loop(
    source: &mut impl PresenceFrameSource,
    detector: &PersonDetector,
    stop: &Receiver<()>,
    interval: Duration,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) {
    loop {
        let checked = source.read_presence_frame().and_then(|frame| {
            detector
                .detect_person(&frame)
                .map_err(PresenceFailure::DetectorError)
        });
        let signal = match checked {
            Ok(person) => PresenceSignal::FrameChecked { person },
            Err(failure) => {
                send(PresenceSignal::Failed(failure));
                return;
            }
        };
        if !send(signal) {
            return;
        }
        match stop.recv_timeout(interval) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Opens the first camera and reports presence until the controller stops.
///
/// Drop the `stop` sender to end the worker. The worker also ends when the
/// signal receiver is dropped.
pub(super) fn run_presence_camera(
    stop: Receiver<()>,
    signals: async_channel::Sender<PresenceSignal>,
) {
    let mut send = |signal| signals.send_blocking(signal).is_ok();
    let result = request_camera_permission(&stop, &mut send).and_then(|()| {
        // Load the detector first, so a detector failure never turns on the camera.
        let detector = PersonDetector::new_person_detector()
            .map_err(|error| WorkerExit::Failed(PresenceFailure::DetectorError(error)))?;
        let (mut camera, name) = open_presence_camera().map_err(WorkerExit::Failed)?;
        if presence_stopped(&stop) || !send(PresenceSignal::CameraReady { name }) {
            return Err(WorkerExit::Stopped);
        }
        run_presence_loop(
            &mut camera,
            &detector,
            &stop,
            PRESENCE_FRAME_INTERVAL,
            &mut send,
        );
        if let Err(error) = camera.camera.stop_stream() {
            log::debug!("could not stop the presence camera: {error}");
        }
        Ok(())
    });
    if let Err(WorkerExit::Failed(failure)) = result {
        log::warn!("presence detection stopped: {failure:?}");
        send(PresenceSignal::Failed(failure));
    }
}

/// Asks for camera access on macOS. Other platforms check access when the
/// camera opens.
#[cfg(target_os = "macos")]
fn request_camera_permission(
    stop: &Receiver<()>,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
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
                return Err(WorkerExit::Failed(PresenceFailure::PermissionDenied));
            }
            Err(RecvTimeoutError::Timeout) if presence_stopped(stop) => {
                return Err(WorkerExit::Stopped);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn request_camera_permission(
    _: &Receiver<()>,
    _: &mut impl FnMut(PresenceSignal) -> bool,
) -> Result<(), WorkerExit> {
    Ok(())
}

/// An open camera stream for presence detection.
struct PresenceCamera {
    camera: Camera,
}

impl PresenceFrameSource for PresenceCamera {
    fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
        let buffer = self
            .camera
            .frame()
            .map_err(|error| classify_camera_error(&error, "the camera stopped sending frames"))?;
        decode_presence_frame(&buffer).map_err(PresenceFailure::CameraError)
    }
}

fn open_presence_camera() -> Result<(PresenceCamera, String), PresenceFailure> {
    let backend = nokhwa::native_api_backend().ok_or_else(|| {
        PresenceFailure::CameraError("this platform has no camera backend".into())
    })?;
    let cameras = nokhwa::query(backend)
        .map_err(|error| classify_camera_error(&error, "could not list cameras"))?;
    let info = cameras.first().ok_or(PresenceFailure::NoCamera)?;
    let any_format = RequestedFormat::new::<RgbFormat>(RequestedFormatType::None);
    let mut camera = Camera::with_backend(info.index().clone(), any_format, backend)
        .map_err(|error| classify_camera_error(&error, "could not open the camera"))?;
    match camera.compatible_camera_formats() {
        Ok(formats) => {
            if let Some(format) = choose_presence_camera_format(&formats) {
                let exact = RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(format));
                if let Err(error) = camera.set_camera_requset(exact) {
                    log::debug!("keeping the default camera format: {error}");
                }
            }
        }
        Err(error) => log::debug!("could not list camera formats: {error}"),
    }
    camera
        .open_stream()
        .map_err(|error| classify_camera_error(&error, "could not start the camera"))?;
    Ok((PresenceCamera { camera }, info.human_name()))
}

/// Chooses a small camera format that the decoder reads, near 640 × 480.
fn choose_presence_camera_format(formats: &[CameraFormat]) -> Option<CameraFormat> {
    let format_rank = |format: FrameFormat| match format {
        FrameFormat::MJPEG => Some(0),
        FrameFormat::YUYV => Some(1),
        FrameFormat::NV12 => Some(2),
        FrameFormat::RAWRGB | FrameFormat::RAWBGR => Some(3),
        FrameFormat::GRAY => Some(4),
    };
    formats
        .iter()
        .filter(|format| format.frame_rate() > 0)
        .filter_map(|format| {
            let rank = format_rank(format.format())?;
            let width = i64::from(format.width()) - i64::from(PREFERRED_CAMERA_WIDTH);
            let height = i64::from(format.height()) - i64::from(PREFERRED_CAMERA_HEIGHT);
            let frame_rate = i64::from(format.frame_rate()) - 15;
            Some((
                (width * width + height * height, rank, frame_rate.abs()),
                *format,
            ))
        })
        .min_by_key(|(key, _)| *key)
        .map(|(_, format)| format)
}

/// Converts one camera buffer to RGB pixels in memory.
fn decode_presence_frame(buffer: &Buffer) -> Result<RgbImage, String> {
    if buffer.source_frame_format() == FrameFormat::MJPEG {
        image::load_from_memory_with_format(buffer.buffer(), ImageFormat::Jpeg)
            .map(|image| image.to_rgb8())
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    } else {
        buffer
            .decode_image::<RgbFormat>()
            .map_err(|error| format!("could not decode a camera frame: {error}"))
    }
}

/// Separates denied camera access from other camera errors.
fn classify_camera_error(error: &NokhwaError, action: &str) -> PresenceFailure {
    let text = error.to_string();
    let lowercase = text.to_lowercase();
    let denied = [
        "permission denied",
        "access is denied",
        "access denied",
        "0x80070005",
        "not authorized",
        "notauthorized",
    ];
    if denied.iter().any(|needle| lowercase.contains(needle)) {
        PresenceFailure::PermissionDenied
    } else {
        PresenceFailure::CameraError(format!("{action}: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, sync::mpsc};

    use nokhwa::utils::Resolution;

    use super::*;

    struct FixtureCamera(VecDeque<Result<RgbImage, PresenceFailure>>);

    impl PresenceFrameSource for FixtureCamera {
        fn read_presence_frame(&mut self) -> Result<RgbImage, PresenceFailure> {
            self.0.pop_front().unwrap_or_else(|| {
                Err(PresenceFailure::CameraError(
                    "the camera stopped sending frames".into(),
                ))
            })
        }
    }

    fn fixture_frame(bytes: &[u8]) -> RgbImage {
        image::load_from_memory(bytes).unwrap().to_rgb8()
    }

    #[test]
    fn fixture_frames_report_presence_until_the_camera_disconnects() {
        let person = fixture_frame(include_bytes!("presence_fixtures/person-silhouette.jpg"));
        let empty = fixture_frame(include_bytes!("presence_fixtures/empty-room.jpg"));
        let mut camera = FixtureCamera(VecDeque::from([
            Ok(person.clone()),
            Ok(empty.clone()),
            Ok(person),
        ]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let (_stop_sender, stop) = mpsc::channel();
        let mut signals = Vec::new();
        run_presence_loop(
            &mut camera,
            &detector,
            &stop,
            Duration::ZERO,
            &mut |signal| {
                signals.push(signal);
                true
            },
        );
        assert_eq!(
            signals,
            [
                PresenceSignal::FrameChecked { person: true },
                PresenceSignal::FrameChecked { person: false },
                PresenceSignal::FrameChecked { person: true },
                PresenceSignal::Failed(PresenceFailure::CameraError(
                    "the camera stopped sending frames".into()
                )),
            ]
        );
    }

    #[test]
    fn dropped_stop_sender_ends_the_loop_after_one_frame() {
        let mut camera = FixtureCamera(VecDeque::from([
            Ok(RgbImage::new(64, 48)),
            Ok(RgbImage::new(64, 48)),
        ]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let (stop_sender, stop) = mpsc::channel::<()>();
        drop(stop_sender);
        let mut signals = Vec::new();
        run_presence_loop(
            &mut camera,
            &detector,
            &stop,
            Duration::from_secs(60),
            &mut |signal| {
                signals.push(signal);
                true
            },
        );
        assert_eq!(signals, [PresenceSignal::FrameChecked { person: false }]);
    }

    #[test]
    fn closed_controller_ends_the_loop() {
        let mut camera = FixtureCamera(VecDeque::from([Ok(RgbImage::new(64, 48))]));
        let detector = PersonDetector::new_person_detector().unwrap();
        let (_stop_sender, stop) = mpsc::channel();
        let mut sent = 0;
        run_presence_loop(&mut camera, &detector, &stop, Duration::ZERO, &mut |_| {
            sent += 1;
            false
        });
        assert_eq!(sent, 1);
    }

    #[test]
    fn camera_errors_separate_denied_access() {
        let denied = [
            NokhwaError::OpenDeviceError("0".into(), "Permission denied (os error 13)".into()),
            NokhwaError::OpenDeviceError("0".into(), "Access is denied. (0x80070005)".into()),
            NokhwaError::GeneralError("AVAuthorizationStatusNotAuthorized".into()),
        ];
        for error in &denied {
            assert_eq!(
                classify_camera_error(error, "could not open the camera"),
                PresenceFailure::PermissionDenied
            );
        }
        let busy = NokhwaError::OpenStreamError("Device or resource busy".into());
        assert_eq!(
            classify_camera_error(&busy, "could not start the camera"),
            PresenceFailure::CameraError(
                "could not start the camera: Could not open device stream: Device or resource busy"
                    .into()
            )
        );
    }

    #[test]
    fn camera_format_prefers_a_small_compressed_stream() {
        let format =
            |width, height, kind, fps| CameraFormat::new(Resolution::new(width, height), kind, fps);
        let formats = [
            format(1920, 1080, FrameFormat::MJPEG, 30),
            format(640, 480, FrameFormat::YUYV, 30),
            format(640, 480, FrameFormat::MJPEG, 30),
            format(640, 480, FrameFormat::MJPEG, 15),
            format(320, 240, FrameFormat::MJPEG, 30),
        ];
        assert_eq!(
            choose_presence_camera_format(&formats),
            Some(format(640, 480, FrameFormat::MJPEG, 15))
        );
        assert_eq!(choose_presence_camera_format(&[]), None);
    }

    #[test]
    fn failure_text_names_the_problem() {
        assert_eq!(
            PresenceFailure::NoCamera.presence_failure_text(),
            "No camera found."
        );
        assert!(
            PresenceFailure::PermissionDenied
                .presence_failure_text()
                .starts_with("Camera access is denied.")
        );
    }
}
