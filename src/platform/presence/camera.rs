//! Camera worker for presence detection.
//!
//! The worker runs on its own thread because camera APIs block. It checks each
//! frame locally and drops it. The UI can receive a resized preview in memory.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

use image::{RgbImage, imageops::FilterType};
use nokhwa::NokhwaError;

mod capture;
mod discovery;
mod empty_scene;
mod formats;
#[cfg(test)]
mod tests;

use super::detector::{PERSON_SCORE_THRESHOLD, PersonDetector};
use capture::{open_presence_camera, request_camera_permission};
#[cfg(target_os = "windows")]
use discovery::init_presence_com_thread;
use discovery::select_presence_camera;
pub(crate) use discovery::{PresenceCameraChoice, list_presence_cameras};
use empty_scene::{EmptySceneGate, SceneBrightness};

/// Wait times between two camera checks.
#[derive(Clone, Copy, Debug)]
pub(super) struct PresenceCheckIntervals {
    display_on: Duration,
    /// Shorter, so the display wakes soon after a person returns.
    display_off: Duration,
}

const PRESENCE_CHECK_INTERVALS: PresenceCheckIntervals = PresenceCheckIntervals {
    display_on: Duration::from_secs(1),
    display_off: Duration::from_millis(200),
};
/// Width of the camera preview on the Advanced page, in pixels.
const PRESENCE_PREVIEW_WIDTH: u32 = 240;

/// Camera preview for the Advanced page. The worker fills it only while the
/// page is open. The frame stays in memory and is replaced by the next one.
#[derive(Debug, Default)]
pub(crate) struct PresencePreview {
    wanted: AtomicBool,
    frame: Mutex<Option<RgbImage>>,
}

impl PresencePreview {
    /// Starts or stops the camera preview.
    pub(crate) fn set_preview_wanted(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Relaxed);
        if !wanted {
            self.take_preview_frame();
        }
    }

    /// Takes the newest preview frame, if the worker stored one.
    pub(crate) fn take_preview_frame(&self) -> Option<RgbImage> {
        self.frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// Stores a small copy of the frame while the preview is open.
    fn offer_preview_frame(&self, frame: &RgbImage) {
        if !self.wanted.load(Ordering::Relaxed) || frame.width() == 0 {
            return;
        }
        let height = (u64::from(frame.height()) * u64::from(PRESENCE_PREVIEW_WIDTH)
            / u64::from(frame.width()))
        .max(1) as u32;
        let small =
            image::imageops::resize(frame, PRESENCE_PREVIEW_WIDTH, height, FilterType::Triangle);
        let mut slot = self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.wanted.load(Ordering::Relaxed) {
            *slot = Some(small);
        }
    }
}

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
    /// The worker checked one frame. `score` is the person score in percent. A
    /// frame that did not change since an empty one has the score of that one.
    FrameChecked { person: bool, score: u8 },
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
    /// The camera that the user chose is not connected.
    CameraMissing,
    /// The camera could not open, or it stopped sending frames.
    CameraError(String),
    /// The person detector could not run.
    DetectorError(String),
}

impl PresenceFailure {
    /// Text for the Advanced page of the Settings menu.
    pub(crate) fn presence_failure_text(&self) -> String {
        match self {
            Self::PermissionDenied => CAMERA_DENIED_TEXT.into(),
            Self::NoCamera => "No camera found.".into(),
            Self::CameraMissing => "The selected camera is not connected.".into(),
            Self::CameraError(error) => format!("Camera unavailable: {error}."),
            Self::DetectorError(error) => format!("Person detection unavailable: {error}."),
        }
    }
}

#[cfg(target_os = "macos")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow it in System Settings > Privacy & Security > Camera.";
#[cfg(target_os = "windows")]
const CAMERA_DENIED_TEXT: &str =
    "Camera access denied. Allow desktop apps in Settings > Privacy & security > Camera.";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CAMERA_DENIED_TEXT: &str = "Camera access denied. Check the camera device permissions.";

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

impl From<PresenceFailure> for WorkerExit {
    fn from(failure: PresenceFailure) -> Self {
        Self::Failed(failure)
    }
}

/// Returns true after the controller drops the stop sender.
fn presence_stopped(stop: &Receiver<()>) -> bool {
    matches!(stop.try_recv(), Err(TryRecvError::Disconnected))
}

/// Reads, checks, and drops one frame per interval until a stop or a failure.
///
/// The detector does not run while the scene stays as empty as it was at its
/// last run. Any movement starts it in the same check.
///
/// While `display_off` is set, checks run more often. A person must then also be
/// in a second frame, so the extra checks do not cause more false wakes.
/// `person_score` gives the highest person score of a frame, from 0 to 1.
/// `send` returns false when the controller no longer listens.
pub(super) fn run_presence_loop(
    source: &mut impl PresenceFrameSource,
    person_score: &mut impl FnMut(&RgbImage) -> Result<f32, String>,
    preview: &PresencePreview,
    display_off: &AtomicBool,
    stop: &Receiver<()>,
    intervals: PresenceCheckIntervals,
    send: &mut impl FnMut(PresenceSignal) -> bool,
) {
    let mut empty_scene = EmptySceneGate::default();
    let mut check_frame = || {
        let frame = source.read_presence_frame()?;
        preview.offer_preview_frame(&frame);
        let brightness = SceneBrightness::measure(&frame);
        let now = Instant::now();
        if let Some(score) = empty_scene.unchanged_empty_score(&brightness, now) {
            return Ok(score);
        }
        let score = person_score(&frame).map_err(PresenceFailure::DetectorError)?;
        empty_scene.record_person_score(brightness, score, now);
        Ok(score)
    };
    loop {
        let checked = check_frame().and_then(|score| {
            if score >= PERSON_SCORE_THRESHOLD
                && display_off.load(Ordering::Relaxed)
                && !presence_stopped(stop)
            {
                // A score this high always leads to another detector run.
                return Ok(score.min(check_frame()?));
            }
            Ok(score)
        });
        let signal = match checked {
            Ok(score) => PresenceSignal::FrameChecked {
                person: score >= PERSON_SCORE_THRESHOLD,
                score: (score.clamp(0.0, 1.0) * 100.0).round() as u8,
            },
            Err(failure) => {
                log::warn!("camera sleep stopped: {failure:?}");
                send(PresenceSignal::Failed(failure));
                return;
            }
        };
        if !send(signal) {
            return;
        }
        let interval = if display_off.load(Ordering::Relaxed) {
            intervals.display_off
        } else {
            intervals.display_on
        };
        match stop.recv_timeout(interval) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Opens the saved camera, or the first camera, and reports presence until
/// the controller stops.
///
/// Drop the `stop` sender to end the worker. The worker also ends when the
/// signal receiver is dropped.
pub(super) fn run_presence_camera(
    stop: Receiver<()>,
    signals: async_channel::Sender<PresenceSignal>,
    camera: Option<String>,
    preview: &PresencePreview,
    display_off: &AtomicBool,
) {
    #[cfg(target_os = "windows")]
    init_presence_com_thread();
    let mut send = |signal| signals.send_blocking(signal).is_ok();
    let result = request_camera_permission(&stop, &mut send).and_then(|()| {
        // Load the detector first, so a detector failure never turns on the camera.
        let mut detector = PersonDetector::new().map_err(PresenceFailure::DetectorError)?;
        let mut person_score = |frame: &RgbImage| detector.person_score(frame);
        // Detection can stop while the model loads. Do not open the camera then.
        if presence_stopped(&stop) {
            return Err(WorkerExit::Stopped);
        }
        let choice = select_presence_camera(list_presence_cameras()?, camera.as_deref())?;
        // Detection can also stop while the camera list loads.
        if presence_stopped(&stop) {
            return Err(WorkerExit::Stopped);
        }
        #[cfg(debug_assertions)]
        if let Some(path) = std::env::var_os("STATUS_DISPLAY_CAMERA_FRAME") {
            if send(PresenceSignal::CameraReady { name: choice.name }) {
                run_presence_loop(
                    &mut capture::FixtureFrame(path.into()),
                    &mut person_score,
                    preview,
                    display_off,
                    &stop,
                    PRESENCE_CHECK_INTERVALS,
                    &mut send,
                );
            }
            return Ok(());
        }
        let (mut camera, name) = open_presence_camera(choice, &stop)?;
        if presence_stopped(&stop) || !send(PresenceSignal::CameraReady { name }) {
            return Err(WorkerExit::Stopped);
        }
        run_presence_loop(
            &mut camera,
            &mut person_score,
            preview,
            display_off,
            &stop,
            PRESENCE_CHECK_INTERVALS,
            &mut send,
        );
        Ok(())
    });
    if let Err(WorkerExit::Failed(failure)) = result {
        log::warn!("presence detection stopped: {failure:?}");
        send(PresenceSignal::Failed(failure));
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
