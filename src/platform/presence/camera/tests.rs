#[cfg(target_os = "linux")]
use super::discovery::{v4l_primary_node, v4l_single_plane_capture};
use super::{
    PRESENCE_PREVIEW_WIDTH, PersonDetector, PresenceCameraChoice, PresenceCheckIntervals,
    PresenceFailure, PresenceFrameSource, PresencePreview, PresenceSignal, classify_camera_error,
    discovery::{opened_presence_camera_matches, presence_camera_choice, select_presence_camera},
    formats::{presence_camera_format_candidates, rank_presence_camera_formats},
    run_presence_loop,
};
use image::RgbImage;
use nokhwa::{
    NokhwaError,
    utils::{CameraFormat, CameraIndex, CameraInfo, FrameFormat, Resolution},
};
use std::{
    collections::VecDeque,
    sync::{atomic::AtomicBool, mpsc},
    time::Duration,
};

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

fn same_interval(interval: Duration) -> PresenceCheckIntervals {
    PresenceCheckIntervals {
        display_on: interval,
        display_off: interval,
    }
}

fn fixture_frame(bytes: &[u8]) -> RgbImage {
    image::load_from_memory(bytes).unwrap().to_rgb8()
}

#[test]
fn fixture_frames_report_presence_until_the_camera_disconnects() {
    let person = fixture_frame(include_bytes!("../fixtures/person-silhouette.jpg"));
    let empty = fixture_frame(include_bytes!("../fixtures/empty-room.jpg"));
    let mut camera = FixtureCamera(VecDeque::from([
        Ok(person.clone()),
        Ok(empty.clone()),
        Ok(person),
    ]));
    let mut detector = PersonDetector::new().unwrap();
    let preview = PresencePreview::default();
    preview.set_preview_wanted(true);
    let (_stop_sender, stop) = mpsc::channel();
    let mut signals = Vec::new();
    run_presence_loop(
        &mut camera,
        &mut |frame| detector.person_score(frame),
        &preview,
        &AtomicBool::new(false),
        &stop,
        same_interval(Duration::ZERO),
        &mut |signal| {
            signals.push(signal);
            true
        },
    );
    let people: Vec<_> = signals
        .iter()
        .filter_map(|signal| match signal {
            PresenceSignal::FrameChecked { person, score } => {
                assert_eq!(*person, *score >= 50, "score {score}");
                Some(*person)
            }
            _ => None,
        })
        .collect();
    assert_eq!(people, [true, false, true]);
    assert_eq!(
        signals.last(),
        Some(&PresenceSignal::Failed(PresenceFailure::CameraError(
            "the camera stopped sending frames".into()
        )))
    );
    // The preview keeps the newest frame at the preview width.
    let frame = preview.take_preview_frame().unwrap();
    assert_eq!(frame.width(), PRESENCE_PREVIEW_WIDTH);
    assert!(preview.take_preview_frame().is_none());
}

#[test]
fn dropped_stop_sender_ends_the_loop_after_one_frame() {
    let mut camera = FixtureCamera(VecDeque::from([
        Ok(RgbImage::new(64, 48)),
        Ok(RgbImage::new(64, 48)),
    ]));
    let mut detector = PersonDetector::new().unwrap();
    let preview = PresencePreview::default();
    let (stop_sender, stop) = mpsc::channel::<()>();
    drop(stop_sender);
    let mut signals = Vec::new();
    run_presence_loop(
        &mut camera,
        &mut |frame| detector.person_score(frame),
        &preview,
        &AtomicBool::new(false),
        &stop,
        same_interval(Duration::from_secs(60)),
        &mut |signal| {
            signals.push(signal);
            true
        },
    );
    assert_eq!(
        signals,
        [PresenceSignal::FrameChecked {
            person: false,
            score: 0
        }]
    );
    // The preview stays empty while the Advanced page is closed.
    assert!(preview.take_preview_frame().is_none());
}

#[test]
fn a_dark_display_needs_a_person_in_two_frames() {
    let person = fixture_frame(include_bytes!("../fixtures/person-silhouette.jpg"));
    let empty = fixture_frame(include_bytes!("../fixtures/empty-room.jpg"));
    let mut detector = PersonDetector::new().unwrap();
    for (display_off, expected) in [
        (true, vec![false, true]),
        (false, vec![true, false, true, true]),
    ] {
        let mut camera = FixtureCamera(VecDeque::from(
            [&person, &empty, &person, &person].map(|frame| Ok(frame.clone())),
        ));
        let (_stop_sender, stop) = mpsc::channel();
        let mut people = Vec::new();
        run_presence_loop(
            &mut camera,
            &mut |frame| detector.person_score(frame),
            &PresencePreview::default(),
            &AtomicBool::new(display_off),
            &stop,
            same_interval(Duration::ZERO),
            &mut |signal| {
                if let PresenceSignal::FrameChecked { person, .. } = signal {
                    people.push(person);
                }
                true
            },
        );
        assert_eq!(people, expected, "display off: {display_off}");
    }
}

/// Runs the loop over `frames` with a detector that sees a person in each frame
/// brighter than 100. Returns the results and the number of detector runs.
fn check_flat_frames(frames: &[u8], display_off: bool) -> (Vec<bool>, usize) {
    let mut camera = FixtureCamera(
        frames
            .iter()
            .map(|&level| Ok(RgbImage::from_pixel(64, 48, image::Rgb([level; 3]))))
            .collect(),
    );
    let (_stop_sender, stop) = mpsc::channel();
    let (mut people, mut detector_runs) = (Vec::new(), 0);
    run_presence_loop(
        &mut camera,
        &mut |frame| {
            detector_runs += 1;
            Ok(if frame.get_pixel(0, 0)[0] > 100 {
                0.9
            } else {
                0.1
            })
        },
        &PresencePreview::default(),
        &AtomicBool::new(display_off),
        &stop,
        same_interval(Duration::ZERO),
        &mut |signal| {
            if let PresenceSignal::FrameChecked { person, .. } = signal {
                people.push(person);
            }
            true
        },
    );
    (people, detector_runs)
}

#[test]
fn a_static_empty_scene_reports_each_frame_with_one_detector_run() {
    for display_off in [true, false] {
        let (people, detector_runs) = check_flat_frames(&[20; 50], display_off);
        assert_eq!(people, [false; 50], "display off: {display_off}");
        assert_eq!(detector_runs, 1, "display off: {display_off}");
    }
}

#[test]
fn a_person_in_a_static_scene_is_found_in_the_first_changed_frame() {
    // The dark display uses the second person frame to confirm the first.
    let (people, detector_runs) = check_flat_frames(&[20, 20, 20, 200, 200], true);
    assert_eq!(people, [false, false, false, true]);
    assert_eq!(detector_runs, 3);
    let (people, _) = check_flat_frames(&[20, 20, 20, 200, 200], false);
    assert_eq!(people, [false, false, false, true, true]);
    // One bright frame does not wake a dark display.
    let (people, _) = check_flat_frames(&[20, 20, 200, 20, 20], true);
    assert_eq!(people, [false; 4]);
}

#[test]
fn a_visible_person_is_checked_in_each_frame() {
    let (people, detector_runs) = check_flat_frames(&[200; 10], false);
    assert_eq!(people, [true; 10]);
    assert_eq!(detector_runs, 10);
}

#[test]
fn closed_controller_ends_the_loop() {
    let mut camera = FixtureCamera(VecDeque::from([Ok(RgbImage::new(64, 48))]));
    let mut detector = PersonDetector::new().unwrap();
    let (_stop_sender, stop) = mpsc::channel();
    let mut sent = 0;
    let preview = PresencePreview::default();
    run_presence_loop(
        &mut camera,
        &mut |frame| detector.person_score(frame),
        &preview,
        &AtomicBool::new(false),
        &stop,
        same_interval(Duration::ZERO),
        &mut |_| {
            sent += 1;
            false
        },
    );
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
    // macOS lists 15 and 30 for a 15–30 range. Only 30 opens.
    let mut ranked = formats.to_vec();
    rank_presence_camera_formats(&mut ranked);
    assert_eq!(
        ranked.first(),
        Some(&format(640, 480, FrameFormat::MJPEG, 30))
    );
    assert_eq!(
        ranked.last(),
        Some(&format(1920, 1080, FrameFormat::MJPEG, 30))
    );
    // An unlisted open format becomes a candidate, after the smaller formats.
    let opened = format(1920, 1080, FrameFormat::MJPEG, 30);
    let candidates = presence_camera_format_candidates(vec![formats[2]], opened);
    let position = |wanted| candidates.iter().position(|&format| format == wanted);
    assert!(position(formats[2]).unwrap() < position(opened).unwrap());
    // Equal ranks can separate the two copies of a format. Each stays once.
    let (tall, wide) = (
        format(640, 500, FrameFormat::MJPEG, 30),
        format(660, 480, FrameFormat::MJPEG, 30),
    );
    let candidates = presence_camera_format_candidates(vec![tall, wide, tall], opened);
    for listed in [tall, wide, opened] {
        let count = candidates
            .iter()
            .filter(|&&format| format == listed)
            .count();
        assert_eq!(count, 1, "{listed}");
    }
}

#[test]
fn opened_camera_must_be_the_chosen_camera() {
    // Linux has no video node with this number, so no real device is read.
    let index = CameraIndex::Index(1000);
    let chosen = CameraInfo::new("Camera", "test", "camera-a", index);
    let choice = presence_camera_choice(&chosen).unwrap();
    assert!(opened_presence_camera_matches(&chosen, &choice));
    // Another ID at the same index and name. The Linux ID comes from the
    // device path, not from `misc`, so change the recorded ID there.
    #[cfg(target_os = "linux")]
    assert!(!opened_presence_camera_matches(
        &chosen,
        &PresenceCameraChoice {
            id: "another-camera".into(),
            ..choice.clone()
        }
    ));
    #[cfg(not(target_os = "linux"))]
    assert!(!opened_presence_camera_matches(
        &CameraInfo::new("Camera", "test", "camera-b", chosen.index().clone()),
        &choice
    ));
    // Another name with the same index and ID.
    assert!(!opened_presence_camera_matches(
        &chosen,
        &PresenceCameraChoice {
            name: "Other camera".into(),
            ..choice.clone()
        }
    ));
}

fn camera_choice(id: &str) -> PresenceCameraChoice {
    PresenceCameraChoice {
        id: id.into(),
        name: format!("Camera {id}"),
        index: CameraIndex::Index(0),
    }
}

#[test]
fn camera_selection_uses_the_saved_camera_or_the_first_camera() {
    let cameras = || vec![camera_choice("front"), camera_choice("usb")];
    for (saved, expected) in [
        (None, Ok(camera_choice("front"))),
        (Some("usb"), Ok(camera_choice("usb"))),
        // A disconnected camera never falls back to another camera.
        (Some("gone"), Err(PresenceFailure::CameraMissing)),
    ] {
        assert_eq!(select_presence_camera(cameras(), saved), expected);
    }
    for saved in [Some("usb"), None] {
        assert_eq!(
            select_presence_camera(Vec::new(), saved),
            Err(PresenceFailure::NoCamera)
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_lists_only_single_plane_capture_nodes() {
    use v4l::capability::Flags;

    assert!(v4l_single_plane_capture(Flags::VIDEO_CAPTURE));
    assert!(v4l_single_plane_capture(
        Flags::VIDEO_CAPTURE | Flags::VIDEO_CAPTURE_MPLANE
    ));
    assert!(!v4l_single_plane_capture(Flags::VIDEO_CAPTURE_MPLANE));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_lists_only_the_first_node_of_each_device() {
    assert!(v4l_primary_node(Some("0\n")));
    assert!(v4l_primary_node(None));
    assert!(!v4l_primary_node(Some("1\n")));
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
            .starts_with("Camera access denied.")
    );
}
