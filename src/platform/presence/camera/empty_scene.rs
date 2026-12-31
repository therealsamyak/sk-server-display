//! Skips the person detector, which takes most of the time of a camera check, while
//! nothing moves in a scene that had no person.

use std::time::{Duration, Instant};

use anyhow::Result;
use image::{GrayImage, RgbImage, imageops};

use super::PERSON_SCORE_THRESHOLD;

/// Size of the brightness grid. The mean of a cell hides most camera noise.
const GRID: (u32, u32) = (32, 24);
/// Smallest brightness change of a cell that counts, from 0 to 255.
const CELL_CHANGE: u8 = 6;
/// Changed cells that count as movement. One cell can be a blinking light.
const MOVED_CELLS: usize = 2;
/// Longest time without a detector run. It finds a person that the grid missed, such as
/// in a very dark room.
const EMPTY_SCENE_RECHECK: Duration = Duration::from_secs(10);
/// Highest score of an empty scene. A person near the detection threshold can pass it in
/// the next frame without moving.
const EMPTY_SCENE_SCORE: f32 = PERSON_SCORE_THRESHOLD / 2.;

struct EmptyScene {
    brightness: GrayImage,
    score: f32,
    checked_at: Instant,
}

/// The last frame that the detector checked, if it was empty.
#[derive(Default)]
pub(super) struct EmptySceneGate(Option<EmptyScene>);

impl EmptySceneGate {
    /// Runs `detect`, or gives its last score if the scene is still empty. It compares with
    /// the last checked frame, so slow movement adds up until it counts.
    pub(super) fn person_score(
        &mut self,
        frame: &RgbImage,
        now: Instant,
        detect: impl FnOnce(&RgbImage) -> Result<f32>,
    ) -> Result<f32> {
        let brightness = imageops::grayscale(&imageops::thumbnail(frame, GRID.0, GRID.1));
        if let Some(empty) = &self.0
            && now.duration_since(empty.checked_at) < EMPTY_SCENE_RECHECK
            && !moved(&empty.brightness, &brightness)
        {
            return Ok(empty.score);
        }
        let score = detect(frame)?;
        self.0 = (score < EMPTY_SCENE_SCORE).then_some(EmptyScene {
            brightness,
            score,
            checked_at: now,
        });
        Ok(score)
    }
}

fn moved(before: &GrayImage, now: &GrayImage) -> bool {
    let cells = before.iter().zip(now.iter());
    let changed = cells.filter(|(before, now)| before.abs_diff(**now) >= CELL_CHANGE);
    changed.count() >= MOVED_CELLS
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

    fn add(value: &mut u8, change: i16) {
        *value = (i16::from(*value) + change).clamp(0, 255) as u8;
    }

    /// Changes the brightness of a rectangle at `(x, y)`.
    fn with_patch(room: &RgbImage, at: [u32; 2], size: [u32; 2], change: i16) -> RgbImage {
        let mut frame = room.clone();
        for (x, y, pixel) in frame.enumerate_pixels_mut() {
            if x.wrapping_sub(at[0]) < size[0] && y.wrapping_sub(at[1]) < size[1] {
                pixel.0.iter_mut().for_each(|value| add(value, change));
            }
        }
        frame
    }

    /// Whether the detector runs for `next`, some time after `first` had this score.
    fn detector_runs(first: &RgbImage, score: f32, next: &RgbImage, after: Duration) -> bool {
        let mut gate = EmptySceneGate::default();
        let now = Instant::now();
        gate.person_score(first, now, |_| Ok(score)).unwrap();
        let mut runs = false;
        gate.person_score(next, now + after, |_| {
            runs = true;
            Ok(score)
        })
        .unwrap();
        runs
    }

    #[test]
    fn only_movement_and_light_changes_start_the_detector() {
        let room = RgbImage::from_pixel(640, 480, image::Rgb([60, 60, 60]));
        for (name, frame, expected) in [
            ("nothing", room.clone(), false),
            ("person", with_patch(&room, [330, 190], [30, 90], -20), true),
            ("room light", with_patch(&room, [0, 0], [640, 480], 8), true),
            (
                "small change",
                with_patch(&room, [0, 0], [640, 480], 5),
                false,
            ),
            (
                "device light",
                with_patch(&room, [340, 200], [8, 8], 190),
                false,
            ),
        ] {
            let runs = detector_runs(&room, 0.1, &frame, Duration::ZERO);
            assert_eq!(runs, expected, "{name}");
        }
    }

    #[test]
    fn camera_noise_in_an_empty_room_skips_the_detector() {
        let room = image::load_from_memory(include_bytes!("../fixtures/empty-room.jpg"))
            .unwrap()
            .to_rgb8();
        let noisy = |seed| {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut frame = room.clone();
            for value in frame.iter_mut() {
                add(value, rng.random_range(-16..=16));
            }
            frame
        };
        for seed in 1..10 {
            assert!(!detector_runs(&noisy(0), 0.1, &noisy(seed), Duration::ZERO));
        }
    }

    #[test]
    fn only_a_recent_and_clearly_empty_scene_skips_the_detector() {
        let room = RgbImage::new(64, 48);
        let almost = EMPTY_SCENE_RECHECK - Duration::from_millis(1);
        for (score, after, runs) in [
            (0.24, almost, false),
            (0.24, EMPTY_SCENE_RECHECK, true),
            (0.25, Duration::ZERO, true),
            (0.9, Duration::ZERO, true),
        ] {
            assert_eq!(detector_runs(&room, score, &room, after), runs, "{score}");
        }
    }
}
