//! Local person detector: YOLOX-Nano on the CPU through RTen.
//!
//! The model is part of the executable. Detection runs offline and keeps no
//! frame after the score is known.

use std::{fmt::Display, sync::Arc};

use anyhow::{Result, anyhow};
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

fn detector_error(reason: impl Display) -> anyhow::Error {
    anyhow!("Person detection unavailable: {reason}.")
}

pub(super) struct PersonDetector {
    model: Model,
    pool: Arc<ThreadPool>,
}

impl PersonDetector {
    pub(super) fn new() -> Result<Self> {
        let model = Model::load_static_slice(YOLOX_NANO_MODEL).map_err(detector_error)?;
        // One thread keeps detection light next to the dashboard.
        let pool = Arc::new(ThreadPool::with_num_threads(1));
        Ok(Self { model, pool })
    }

    /// Returns the highest person score in a frame, from 0 to 1.
    pub(super) fn person_score(&self, frame: &RgbImage) -> Result<f32> {
        let options = RunOptions::default().with_thread_pool(Some(self.pool.clone()));
        let output = self
            .model
            .run_one(letterbox(frame).into(), Some(options))
            .map_err(detector_error)?;
        let predictions: NdTensor<f32, 3> = output.try_into().map_err(detector_error)?;
        let [batch, _, width] = predictions.shape();
        if batch != 1 || width != PREDICTION_WIDTH {
            return Err(detector_error("the model gave an unexpected result"));
        }
        Ok(predictions
            .slice(0)
            .axis_iter(0)
            .map(|row| row[OBJECTNESS_INDEX] * row[PERSON_CLASS_INDEX])
            .fold(0.0, f32::max))
    }
}

/// Scales a frame into the model input: BGR order, 0–255 values, and a gray margin that
/// keeps the aspect ratio.
fn letterbox(frame: &RgbImage) -> NdTensor<f32, 4> {
    let mut input = NdTensor::full([1, 3, MODEL_INPUT_SIZE, MODEL_INPUT_SIZE], LETTERBOX_FILL);
    let size = MODEL_INPUT_SIZE as f32;
    let longest = frame.width().max(frame.height()).max(1);
    let [width, height] = [frame.width(), frame.height()]
        .map(|side| ((side as f32 * size / longest as f32) as u32).max(1));
    let scaled = image::imageops::resize(frame, width, height, FilterType::Triangle);
    for (x, y, pixel) in scaled.enumerate_pixels() {
        for (channel, value) in pixel.0.iter().rev().enumerate() {
            input[[0, channel, y as usize, x as usize]] = f32::from(*value);
        }
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_frame(bytes: &[u8]) -> RgbImage {
        image::load_from_memory(bytes).unwrap().to_rgb8()
    }

    #[test]
    fn detects_a_person_and_an_empty_room() {
        let detector = PersonDetector::new().unwrap();
        let person = fixture_frame(include_bytes!("fixtures/person-silhouette.jpg"));
        let empty = fixture_frame(include_bytes!("fixtures/empty-room.jpg"));
        let person_score = detector.person_score(&person).unwrap();
        let empty_score = detector.person_score(&empty).unwrap();
        assert!(person_score >= 0.8, "person score {person_score}");
        assert!(empty_score < 0.2, "empty room score {empty_score}");
    }

    #[test]
    fn letterbox_keeps_the_aspect_ratio_in_bgr_order() {
        let input = letterbox(&RgbImage::from_pixel(640, 480, image::Rgb([10, 20, 30])));
        let pixel = |y, x| [0, 1, 2].map(|channel| input[[0, channel, y, x]]);
        assert_eq!(pixel(311, 415), [30., 20., 10.]);
        assert_eq!(pixel(312, 0), [LETTERBOX_FILL; 3]);
    }
}
