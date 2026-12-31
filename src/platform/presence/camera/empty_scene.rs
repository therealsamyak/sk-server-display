//! Empty scene gate: skips the person detector while nothing moves in a scene
//! that had no person. The detector takes most of the time of a camera check.

use std::time::{Duration, Instant};

use image::RgbImage;

use super::PERSON_SCORE_THRESHOLD;

/// Cells of the brightness grid. A 640 × 480 frame has 20 × 20 pixels in each.
const GRID_COLUMNS: usize = 32;
const GRID_ROWS: usize = 24;
/// Reads each second pixel in both directions.
const PIXEL_STEP: usize = 2;
/// Smallest brightness change of a cell that counts, from 0 to 255. The mean of
/// a cell hides most camera noise.
const CELL_CHANGE: u8 = 6;
/// Changed cells that count as movement. One cell can be a blinking light.
const MOVED_CELLS: usize = 2;
/// Longest time without a detector run. It finds a person that the grid missed,
/// such as in a very dark room.
const EMPTY_SCENE_RECHECK: Duration = Duration::from_secs(10);
/// Highest score of a scene that counts as empty. A person near the detection
/// threshold can pass it in the next frame without moving.
const EMPTY_SCENE_SCORE: f32 = PERSON_SCORE_THRESHOLD / 2.;

/// Mean brightness of each cell of a coarse grid over a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SceneBrightness([u8; GRID_COLUMNS * GRID_ROWS]);

impl SceneBrightness {
    /// Measures a frame. A cell without pixels stays black.
    pub(super) fn measure(frame: &RgbImage) -> Self {
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        let mut cells = [(0_u32, 0_u32); GRID_COLUMNS * GRID_ROWS];
        if width > 0 {
            let rows = frame.as_raw().chunks_exact(width * 3).enumerate();
            for (y, row) in rows.step_by(PIXEL_STEP) {
                let first_cell = y * GRID_ROWS / height * GRID_COLUMNS;
                let pixels = row.as_chunks::<3>().0.iter().enumerate();
                for (x, pixel) in pixels.step_by(PIXEL_STEP) {
                    // Integer weights of the BT.601 luma, with a sum of 256.
                    let luma = 77 * u32::from(pixel[0])
                        + 150 * u32::from(pixel[1])
                        + 29 * u32::from(pixel[2]);
                    let (sum, count) = &mut cells[first_cell + x * GRID_COLUMNS / width];
                    *sum += luma >> 8;
                    *count += 1;
                }
            }
        }
        Self(cells.map(|(sum, count)| sum.checked_div(count).unwrap_or(0) as u8))
    }

    fn moved_since(&self, earlier: &Self) -> bool {
        let changed = self
            .0
            .iter()
            .zip(&earlier.0)
            .filter(|(now, before)| now.abs_diff(**before) >= CELL_CHANGE);
        changed.count() >= MOVED_CELLS
    }
}

/// The last frame that the detector found empty.
#[derive(Debug)]
struct EmptyScene {
    brightness: SceneBrightness,
    score: f32,
    checked_at: Instant,
}

/// Decides whether a frame needs the person detector.
#[derive(Debug, Default)]
pub(super) struct EmptySceneGate(Option<EmptyScene>);

impl EmptySceneGate {
    /// Score of the last detector run, if that frame was empty and still looks
    /// the same. `None` means that the detector must check this frame.
    ///
    /// The comparison is with the last checked frame and not with the previous
    /// frame, so slow movement adds up until it counts.
    pub(super) fn unchanged_empty_score(
        &self,
        brightness: &SceneBrightness,
        now: Instant,
    ) -> Option<f32> {
        let empty = self.0.as_ref()?;
        let recheck = now.saturating_duration_since(empty.checked_at) >= EMPTY_SCENE_RECHECK;
        (!recheck && !brightness.moved_since(&empty.brightness)).then_some(empty.score)
    }

    /// Records a detector run.
    pub(super) fn record_person_score(
        &mut self,
        brightness: SceneBrightness,
        score: f32,
        now: Instant,
    ) {
        self.0 = (score < EMPTY_SCENE_SCORE).then_some(EmptyScene {
            brightness,
            score,
            checked_at: now,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

    fn empty_room() -> RgbImage {
        image::load_from_memory(include_bytes!("../fixtures/empty-room.jpg"))
            .unwrap()
            .to_rgb8()
    }

    /// Adds camera noise of up to `level` to each color of each pixel.
    fn with_noise(mut frame: RgbImage, level: i16, seed: u64) -> RgbImage {
        let mut rng = StdRng::seed_from_u64(seed);
        for value in frame.iter_mut() {
            *value = (i16::from(*value) + rng.random_range(-level..=level)).clamp(0, 255) as u8;
        }
        frame
    }

    /// Changes the brightness of a rectangle at `(x, y)`.
    fn with_patch(mut frame: RgbImage, at: [u32; 2], size: [u32; 2], change: i16) -> RgbImage {
        for y in at[1]..at[1] + size[1] {
            for x in at[0]..at[0] + size[0] {
                for value in &mut frame.get_pixel_mut(x, y).0 {
                    *value = (i16::from(*value) + change).clamp(0, 255) as u8;
                }
            }
        }
        frame
    }

    fn gate_after(frame: &RgbImage, score: f32, now: Instant) -> EmptySceneGate {
        let mut gate = EmptySceneGate::default();
        gate.record_person_score(SceneBrightness::measure(frame), score, now);
        gate
    }

    #[test]
    fn camera_noise_in_an_empty_room_skips_the_detector() {
        let now = Instant::now();
        let gate = gate_after(&with_noise(empty_room(), 16, 0), 0.1, now);
        for seed in 1..10 {
            let frame = SceneBrightness::measure(&with_noise(empty_room(), 16, seed));
            assert_eq!(gate.unchanged_empty_score(&frame, now), Some(0.1), "{seed}");
        }
    }

    #[test]
    fn movement_and_light_changes_start_the_detector() {
        let now = Instant::now();
        let room = RgbImage::from_pixel(640, 480, image::Rgb([60, 60, 60]));
        let gate = gate_after(&room, 0.1, now);
        let starts_detector = |frame| {
            let frame = SceneBrightness::measure(&frame);
            gate.unchanged_empty_score(&frame, now).is_none()
        };
        // A distant person, and a light that turns on.
        assert!(starts_detector(with_patch(
            room.clone(),
            [330, 190],
            [30, 90],
            -20
        )));
        assert!(starts_detector(with_patch(
            room.clone(),
            [0, 0],
            [640, 480],
            8
        )));
        // A blinking light of a device.
        assert!(!starts_detector(with_patch(
            room.clone(),
            [340, 200],
            [8, 8],
            190
        )));
        assert!(!starts_detector(room.clone()));
    }

    #[test]
    fn slow_movement_adds_up() {
        let now = Instant::now();
        let room = RgbImage::from_pixel(640, 480, image::Rgb([60, 60, 60]));
        let gate = gate_after(&room, 0.1, now);
        let skipped = (1..=10).take_while(|&change| {
            let frame = with_patch(room.clone(), [0, 0], [640, 480], change);
            let frame = SceneBrightness::measure(&frame);
            gate.unchanged_empty_score(&frame, now).is_some()
        });
        assert_eq!(skipped.count(), usize::from(CELL_CHANGE) - 1);
    }

    #[test]
    fn a_static_scene_is_checked_again_after_the_recheck_time() {
        let now = Instant::now();
        let gate = gate_after(&empty_room(), 0.1, now);
        let frame = SceneBrightness::measure(&empty_room());
        let score_after = |elapsed| gate.unchanged_empty_score(&frame, now + elapsed);
        let almost = EMPTY_SCENE_RECHECK - Duration::from_millis(1);
        assert_eq!(score_after(almost), Some(0.1));
        assert_eq!(score_after(EMPTY_SCENE_RECHECK), None);
    }

    #[test]
    fn only_a_clearly_empty_scene_skips_the_detector() {
        let now = Instant::now();
        let frame = SceneBrightness::measure(&empty_room());
        assert_eq!(
            EmptySceneGate::default().unchanged_empty_score(&frame, now),
            None
        );
        for (score, skips) in [(0.0, true), (0.24, true), (0.25, false), (0.9, false)] {
            let gate = gate_after(&empty_room(), score, now);
            let skipped = gate.unchanged_empty_score(&frame, now).is_some();
            assert_eq!(skipped, skips, "{score}");
        }
    }

    #[test]
    fn small_and_empty_frames_have_a_brightness() {
        for (width, height) in [(0, 0), (1, 1), (33, 7)] {
            let frame = RgbImage::from_pixel(width, height, image::Rgb([200; 3]));
            let brightness = SceneBrightness::measure(&frame);
            assert_eq!(brightness.0[0], if width == 0 { 0 } else { 200 });
        }
    }
}
