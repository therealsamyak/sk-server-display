//! Camera worker: checks one frame after the other for a person, and drops it.
//!
//! It runs on its own thread, because camera calls block. It ends when the receiver of
//! its signals is dropped.

use std::{
    fmt::Display,
    sync::{
        Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use async_channel::Sender;
use futures_lite::future::{block_on, race};
use gpui::BackgroundExecutor;
use image::{RgbImage, imageops};

mod capture;
mod discovery;
mod empty_scene;

use super::detector::{PERSON_SCORE_THRESHOLD, PersonDetector};
use capture::{open_camera, request_camera_permission};
pub(crate) use discovery::{PresenceCameraChoice, list_presence_cameras};
use empty_scene::EmptySceneGate;

const CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// Shorter, so the display wakes soon after a person returns.
const DISPLAY_OFF_CHECK_INTERVAL: Duration = Duration::from_millis(200);
const CAMERA_MISSING_TEXT: &str = "The selected camera is not connected.";
const PREVIEW_WIDTH: u32 = 240;
/// Longest wait for the previous worker, longer than one camera check can block.
const PREVIOUS_WORKER_DEADLINE: Duration = Duration::from_secs(8);

/// What the presence controller wants from the running worker.
#[derive(Debug, Default)]
pub(super) struct CameraRequests {
    /// The display is off, so check more often.
    pub(super) display_off: AtomicBool,
    /// The Advanced page is open and shows the frames.
    pub(super) preview: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PresenceCheck {
    pub(super) person: bool,
    pub(super) score_percent: u8,
}

impl PresenceCheck {
    fn from_score(score: f32) -> Self {
        Self {
            person: score >= PERSON_SCORE_THRESHOLD,
            score_percent: (score.clamp(0.0, 1.0) * 100.0).round() as u8,
        }
    }
}

pub(super) enum CameraSignal {
    #[cfg_attr(
        not(target_os = "macos"),
        expect(dead_code, reason = "only macOS asks before the camera opens")
    )]
    WaitingForPermission,
    Opened,
    Frame {
        check: PresenceCheck,
        preview: Option<RgbImage>,
    },
    /// The last signal, with the text for the user.
    Failed(String),
}

pub(super) fn camera_error(reason: impl Display) -> anyhow::Error {
    anyhow!("Camera unavailable: {reason}.")
}

/// Watches the saved camera, or the first camera, until the receiver is dropped.
pub(super) fn run_presence_camera(
    camera: Option<&str>,
    requests: &CameraRequests,
    signals: &Sender<CameraSignal>,
    executor: &BackgroundExecutor,
) {
    if let Err(error) = watch_camera(camera, requests, signals, executor) {
        let text = error.to_string();
        if signals.send_blocking(CameraSignal::Failed(text)).is_ok() {
            log::warn!("camera sleep stopped: {error:#}");
        }
    }
}

fn watch_camera(
    camera: Option<&str>,
    requests: &CameraRequests,
    signals: &Sender<CameraSignal>,
    executor: &BackgroundExecutor,
) -> Result<()> {
    // A camera read can block in the system. Two workers never hold the camera.
    static CAMERA_IN_USE: Mutex<()> = Mutex::new(());
    let started = Instant::now();
    let _camera_in_use = loop {
        match CAMERA_IN_USE.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::Poisoned(error)) => break error.into_inner(),
            Err(TryLockError::WouldBlock) if started.elapsed() < PREVIOUS_WORKER_DEADLINE => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(camera_error("the camera is not responding"));
            }
        }
    };
    request_camera_permission(signals)?;
    // Load the detector first, so a failure here never turns on the camera.
    let detector = PersonDetector::new()?;
    let choice = select_camera(list_presence_cameras()?, camera)?;
    if signals.is_closed() {
        return Ok(());
    }
    let mut read_frame = open_camera(&choice)?;
    let mut empty_scene = EmptySceneGate::default();
    let mut display_off = false;
    signals.send_blocking(CameraSignal::Opened)?;
    while !signals.is_closed() {
        let (frame, score) = check_next_frame(
            &mut read_frame,
            &mut |frame| detector.person_score(frame),
            &mut empty_scene,
            display_off,
        )?;
        signals.send_blocking(CameraSignal::Frame {
            check: PresenceCheck::from_score(score),
            preview: (requests.preview.load(Ordering::Relaxed)).then(|| small_copy(&frame)),
        })?;
        display_off = requests.display_off.load(Ordering::Relaxed);
        let pause = executor.timer(if display_off {
            DISPLAY_OFF_CHECK_INTERVAL
        } else {
            CHECK_INTERVAL
        });
        // The camera closes at once when the session ends.
        block_on(race(signals.closed(), pause));
    }
    Ok(())
}

/// Reads a frame and gives its highest person score, from 0 to 1. While the display is
/// off, a person must also be in a second frame, so more checks cause no false wakes.
fn check_next_frame(
    read_frame: &mut impl FnMut() -> Result<RgbImage>,
    person_score: &mut impl FnMut(&RgbImage) -> Result<f32>,
    empty_scene: &mut EmptySceneGate,
    display_off: bool,
) -> Result<(RgbImage, f32)> {
    let mut check = || {
        let frame = read_frame()?;
        let score = empty_scene.person_score(&frame, Instant::now(), &mut *person_score)?;
        anyhow::Ok((frame, score))
    };
    let (frame, score) = check()?;
    if display_off && score >= PERSON_SCORE_THRESHOLD {
        let (frame, second_score) = check()?;
        return Ok((frame, score.min(second_score)));
    }
    Ok((frame, score))
}

fn small_copy(frame: &RgbImage) -> RgbImage {
    let height = frame.height() * PREVIEW_WIDTH / frame.width().max(1);
    imageops::thumbnail(frame, PREVIEW_WIDTH, height.max(1))
}

/// A disconnected camera never falls back to another camera.
fn select_camera(
    cameras: Vec<PresenceCameraChoice>,
    saved: Option<&str>,
) -> Result<PresenceCameraChoice> {
    if cameras.is_empty() {
        return Err(anyhow!("No camera found."));
    }
    cameras
        .into_iter()
        .find(|camera| saved.is_none_or(|saved| camera.id == saved))
        .ok_or_else(|| anyhow!(CAMERA_MISSING_TEXT))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks gray frames of these levels until they end, with a detector that sees a
    /// person above 100. Returns the results and the number of detector runs.
    fn check_gray_frames(levels: &[u8], display_off: bool) -> (Vec<bool>, usize) {
        let mut frames = levels
            .iter()
            .map(|&level| RgbImage::from_pixel(64, 48, image::Rgb([level; 3])));
        let mut read = || frames.next().ok_or_else(|| camera_error("no frame"));
        let mut detector_runs = 0;
        let mut detect = |frame: &RgbImage| {
            detector_runs += 1;
            Ok(if frame.get_pixel(0, 0)[0] > 100 {
                0.9
            } else {
                0.1
            })
        };
        let mut gate = EmptySceneGate::default();
        let mut people = Vec::new();
        while let Ok((_, score)) = check_next_frame(&mut read, &mut detect, &mut gate, display_off)
        {
            people.push(PresenceCheck::from_score(score).person);
        }
        (people, detector_runs)
    }

    #[test]
    fn each_frame_reports_presence_with_few_detector_runs() {
        let (empty, person) = (20, 200);
        for (name, levels, display_off, people, detector_runs) in [
            ("static", vec![empty; 3], false, vec![false; 3], 1),
            ("static, dark", vec![empty; 3], true, vec![false; 3], 1),
            ("person", vec![person; 3], false, vec![true; 3], 3),
            (
                "arrival",
                vec![empty, empty, person, person],
                false,
                vec![false, false, true, true],
                3,
            ),
            // A dark display needs a person in two frames.
            (
                "arrival, dark",
                vec![empty, empty, person, person],
                true,
                vec![false, false, true],
                3,
            ),
            (
                "one bright frame, dark",
                vec![empty, person, empty],
                true,
                vec![false, false],
                3,
            ),
        ] {
            let checked = check_gray_frames(&levels, display_off);
            assert_eq!(checked, (people, detector_runs), "{name}");
        }
    }

    #[test]
    fn camera_selection_uses_the_saved_camera_or_the_first_camera() {
        let camera = |id: &str| PresenceCameraChoice {
            id: id.into(),
            name: format!("Camera {id}"),
            index: nokhwa::utils::CameraIndex::Index(0),
        };
        let select = |saved| select_camera(vec![camera("front"), camera("usb")], saved);
        assert_eq!(select(None).unwrap().id, "front");
        assert_eq!(select(Some("usb")).unwrap().id, "usb");
        let missing = select(Some("gone")).unwrap_err().to_string();
        assert_eq!(missing, "The selected camera is not connected.");
        let none = select_camera(Vec::new(), Some("usb")).unwrap_err();
        assert_eq!(none.to_string(), "No camera found.");
    }
}
