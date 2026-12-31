//! Local person detector: YOLOX-Nano on the CPU through RTen.
//!
//! The model is part of the executable. Detection runs offline and keeps no
//! frame after the score is known.

use std::sync::Arc;

use image::{RgbImage, imageops::FilterType};
use rten::{Model, RunOptions, ThreadPool};
use rten_tensor::{NdTensor, prelude::*};

/// YOLOX-Nano trained on COCO. See `assets/models/README.md`.
const YOLOX_NANO_MODEL: &[u8] = include_bytes!("../../../assets/models/yolox-nano.onnx");
/// Square input size of the model, in pixels.
const MODEL_INPUT_SIZE: usize = 416;
/// YOLOX fills the letterbox margin with this gray value.
const LETTERBOX_FILL: f32 = 114.0;
/// Each prediction has a box, an objectness score, and 80 COCO class scores.
const PREDICTION_WIDTH: usize = 85;
const OBJECTNESS_INDEX: usize = 4;
/// COCO class 0 is "person".
const PERSON_CLASS_INDEX: usize = 5;
/// Lowest objectness times person score that counts as a person.
pub(super) const PERSON_SCORE_THRESHOLD: f32 = 0.5;

/// Person detector for camera frames.
pub(super) struct PersonDetector {
    model: Model,
    pool: Arc<ThreadPool>,
    input: LetterboxInput,
}

impl PersonDetector {
    /// Loads the bundled person detection model.
    pub(super) fn new() -> Result<Self, String> {
        let model = Model::load_static_slice(YOLOX_NANO_MODEL)
            .map_err(|error| format!("could not load the person detector: {error}"))?;
        // One thread keeps detection light next to the dashboard.
        let pool = Arc::new(ThreadPool::with_num_threads(1));
        Ok(Self {
            model,
            pool,
            input: LetterboxInput::new(),
        })
    }

    /// Returns the highest person score in a frame, from 0 to 1.
    pub(super) fn person_score(&mut self, frame: &RgbImage) -> Result<f32, String> {
        let input = self.input.letterbox_frame(frame);
        let options = RunOptions::default().with_thread_pool(Some(self.pool.clone()));
        let output = self
            .model
            .run_one(input.view().into(), Some(options))
            .map_err(|error| format!("person detection failed: {error}"))?;
        let predictions: NdTensor<f32, 3> = output
            .try_into()
            .map_err(|error| format!("unexpected person detector output: {error:?}"))?;
        let [batch, _, width] = predictions.shape();
        if batch != 1 || width != PREDICTION_WIDTH {
            return Err(format!(
                "unexpected person detector output shape {:?}",
                predictions.shape()
            ));
        }
        Ok(predictions
            .slice(0)
            .axis_iter(0)
            .map(|row| row[OBJECTNESS_INDEX] * row[PERSON_CLASS_INDEX])
            .fold(0.0, f32::max))
    }
}

/// Model input of about 2 MB. Each check writes it again, so the worker does not
/// allocate it for each frame.
struct LetterboxInput {
    tensor: NdTensor<f32, 4>,
    /// Size of the scaled frame in the tensor. The rest is the gray margin.
    filled: (u32, u32),
}

impl LetterboxInput {
    fn new() -> Self {
        Self {
            tensor: NdTensor::full([1, 3, MODEL_INPUT_SIZE, MODEL_INPUT_SIZE], LETTERBOX_FILL),
            filled: (0, 0),
        }
    }

    /// Scales a frame into the model input: BGR order, 0–255 values, and a gray
    /// margin that keeps the aspect ratio.
    fn letterbox_frame(&mut self, frame: &RgbImage) -> &NdTensor<f32, 4> {
        let (width, height) = frame.dimensions();
        let filled = if width == 0 || height == 0 {
            (0, 0)
        } else {
            let size = MODEL_INPUT_SIZE as f32;
            let scale = (size / width as f32).min(size / height as f32);
            [width, height]
                .map(|side| ((side as f32 * scale) as u32).clamp(1, MODEL_INPUT_SIZE as u32))
                .into()
        };
        if self.filled != filled {
            // The margin of this frame can hold pixels of an earlier frame.
            self.tensor.fill(LETTERBOX_FILL);
            self.filled = filled;
        }
        if filled == (0, 0) {
            return &self.tensor;
        }
        let scaled = image::imageops::resize(frame, filled.0, filled.1, FilterType::Triangle);
        for (x, y, pixel) in scaled.enumerate_pixels() {
            let (x, y) = (x as usize, y as usize);
            self.tensor[[0, 0, y, x]] = f32::from(pixel[2]);
            self.tensor[[0, 1, y, x]] = f32::from(pixel[1]);
            self.tensor[[0, 2, y, x]] = f32::from(pixel[0]);
        }
        &self.tensor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_frame(bytes: &[u8]) -> RgbImage {
        image::load_from_memory(bytes).unwrap().to_rgb8()
    }

    #[test]
    fn detects_a_person_and_an_empty_room() {
        let mut detector = PersonDetector::new().unwrap();
        let person = fixture_frame(include_bytes!("fixtures/person-silhouette.jpg"));
        let empty = fixture_frame(include_bytes!("fixtures/empty-room.jpg"));
        let person_score = detector.person_score(&person).unwrap();
        let empty_score = detector.person_score(&empty).unwrap();
        assert!(person_score >= 0.8, "person score {person_score}");
        assert!(empty_score < 0.2, "empty room score {empty_score}");
    }

    #[test]
    fn blank_frames_have_no_person() {
        let mut detector = PersonDetector::new().unwrap();
        for frame in [RgbImage::new(640, 480), RgbImage::new(1, 1)] {
            assert!(detector.person_score(&frame).unwrap() < PERSON_SCORE_THRESHOLD);
        }
    }

    #[test]
    fn reused_input_keeps_no_pixels_of_earlier_frames() {
        let gray = |width, height, level| {
            RgbImage::from_pixel(width, height, image::Rgb([level, level + 1, level + 2]))
        };
        let mut reused = LetterboxInput::new();
        for frame in [
            gray(640, 480, 10),
            gray(640, 480, 20),
            gray(480, 640, 30),
            gray(1, 1, 40),
            RgbImage::new(0, 0),
            gray(640, 480, 50),
        ] {
            let expected = LetterboxInput::new().letterbox_frame(&frame).to_vec();
            assert!(
                reused.letterbox_frame(&frame).to_vec() == expected,
                "{:?}",
                frame.dimensions()
            );
        }
    }
}
