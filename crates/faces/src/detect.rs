// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! YuNet face detection (OpenCV Zoo, `face_detection_yunet_2026may`).
//!
//! The network is anchor-free: each of its three feature maps (strides 8,
//! 16 and 32) predicts, for every grid cell, a class and an objectness
//! score, a box as an offset from the cell plus a log-scale size, and five
//! landmarks as offsets from the cell. The grid cells are the model's
//! priors. Decoding and non-maximum suppression follow OpenCV's
//! `FaceDetectorYN` (`modules/objdetect/src/face_detect.cpp`) so results
//! match the published model.

use std::path::Path;

use glister_media::Thumbnail;
use ort::session::Session;
use ort::value::TensorRef;

use crate::FaceError;
use crate::geometry::{Point, Rect};

/// Faces scoring below this are discarded (the study's "store ≥ 0.6").
pub const SCORE_THRESHOLD: f32 = 0.6;
/// Overlapping boxes above this IoU keep only the best one (OpenCV's value).
const NMS_IOU: f32 = 0.3;
const STRIDES: [usize; 3] = [8, 16, 32];
/// The input is padded to a multiple of the largest stride.
const DIVISOR: usize = 32;

/// One face, in the pixels of the image given to [`Detector::detect`].
#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    pub bounds: Rect,
    /// Right eye, left eye, nose tip, right and left mouth corners. "Right"
    /// is the subject's right, i.e. the left side of the picture.
    pub landmarks: [Point; 5],
    pub score: f32,
}

pub struct Detector {
    session: Session,
    /// Reused planar input buffer.
    input: Vec<f32>,
}

impl Detector {
    pub fn new(model: &Path, threads: usize) -> Result<Self, FaceError> {
        Ok(Self {
            session: crate::runtime::session(model, threads)?,
            input: Vec::new(),
        })
    }

    /// Detects faces in an RGB image. Cost grows with the pixel count:
    /// callers downscale to [`crate::DETECTION_LONG_EDGE`] first.
    pub fn detect(&mut self, image: &Thumbnail) -> Result<Vec<Detection>, FaceError> {
        let (width, height) = (image.width as usize, image.height as usize);
        let pad_width = width.div_ceil(DIVISOR) * DIVISOR;
        let pad_height = height.div_ceil(DIVISOR) * DIVISOR;
        let plane = pad_width * pad_height;

        // Planar BGR, 0..255, zero padding at the right and bottom: what
        // OpenCV's `blobFromImage` feeds the network from a BGR `Mat`.
        self.input.clear();
        self.input.resize(3 * plane, 0.0);
        for (y, row) in image.pixels.chunks_exact(width * 3).enumerate() {
            for (x, rgb) in row.chunks_exact(3).enumerate() {
                let at = y * pad_width + x;
                self.input[at] = f32::from(rgb[2]);
                self.input[plane + at] = f32::from(rgb[1]);
                self.input[2 * plane + at] = f32::from(rgb[0]);
            }
        }

        let input = TensorRef::from_array_view(([1, 3, pad_height, pad_width], &self.input[..]))?;
        let outputs = self.session.run(ort::inputs![input])?;
        let mut candidates = Vec::new();
        for stride in STRIDES {
            let tensor =
                |name: &str| outputs[format!("{name}_{stride}")].try_extract_tensor::<f32>();
            let level = Level {
                stride,
                columns: pad_width / stride,
                rows: pad_height / stride,
                class: tensor("cls")?.1,
                object: tensor("obj")?.1,
                bounds: tensor("bbox")?.1,
                landmarks: tensor("kps")?.1,
            };
            level.decode(&mut candidates)?;
        }
        Ok(non_maximum_suppression(candidates, NMS_IOU))
    }
}

/// Raw outputs of one feature map.
struct Level<'a> {
    stride: usize,
    columns: usize,
    rows: usize,
    class: &'a [f32],
    object: &'a [f32],
    bounds: &'a [f32],
    landmarks: &'a [f32],
}

impl Level<'_> {
    fn decode(&self, faces: &mut Vec<Detection>) -> Result<(), FaceError> {
        let cells = self.columns * self.rows;
        if self.class.len() < cells
            || self.object.len() < cells
            || self.bounds.len() < cells * 4
            || self.landmarks.len() < cells * 10
        {
            return Err(FaceError::Model(format!(
                "YuNet output for stride {} is smaller than its {cells} cells",
                self.stride
            )));
        }
        let stride = self.stride as f32;
        for cell in 0..cells {
            let class = self.class[cell].clamp(0.0, 1.0);
            let object = self.object[cell].clamp(0.0, 1.0);
            let score = (class * object).sqrt();
            if score < SCORE_THRESHOLD {
                continue;
            }
            let column = (cell % self.columns) as f32;
            let row = (cell / self.columns) as f32;
            let offsets = &self.bounds[cell * 4..cell * 4 + 4];
            let center_x = (column + offsets[0]) * stride;
            let center_y = (row + offsets[1]) * stride;
            let width = offsets[2].exp() * stride;
            let height = offsets[3].exp() * stride;
            let points = &self.landmarks[cell * 10..cell * 10 + 10];
            let landmarks = std::array::from_fn(|n| Point {
                x: (points[2 * n] + column) * stride,
                y: (points[2 * n + 1] + row) * stride,
            });
            faces.push(Detection {
                bounds: Rect {
                    x: center_x - width / 2.0,
                    y: center_y - height / 2.0,
                    width,
                    height,
                },
                landmarks,
                score,
            });
        }
        Ok(())
    }
}

/// Greedy NMS: keeps the best-scoring box, drops every box overlapping it
/// by more than `iou`, and repeats.
fn non_maximum_suppression(mut candidates: Vec<Detection>, iou: f32) -> Vec<Detection> {
    candidates.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for candidate in candidates {
        if kept
            .iter()
            .all(|face| face.bounds.iou(&candidate.bounds) <= iou)
        {
            kept.push(candidate);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::{Detection, Level, non_maximum_suppression};
    use crate::geometry::{Point, Rect};

    fn detection(x: f32, score: f32) -> Detection {
        Detection {
            bounds: Rect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            landmarks: [Point { x: 0.0, y: 0.0 }; 5],
            score,
        }
    }

    #[test]
    fn nms_keeps_the_best_of_overlapping_boxes_and_separate_ones() {
        let kept = non_maximum_suppression(
            vec![
                detection(0.0, 0.7),
                detection(1.0, 0.9),
                detection(50.0, 0.65),
            ],
            0.3,
        );
        let scores: Vec<f32> = kept.iter().map(|face| face.score).collect();
        assert_eq!(scores, vec![0.9, 0.65]);
    }

    #[test]
    fn decodes_cells_like_opencv() {
        // A 2×1 grid at stride 8; only the second cell scores.
        let level = Level {
            stride: 8,
            columns: 2,
            rows: 1,
            class: &[0.1, 0.81],
            object: &[0.1, 1.5],
            bounds: &[0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 1.0_f32.ln(), 2.0_f32.ln()],
            landmarks: &[0.0; 20],
        };
        let mut faces = Vec::new();
        level.decode(&mut faces).expect("outputs are large enough");
        assert_eq!(faces.len(), 1);
        let face = &faces[0];
        // Objectness clamps to 1: sqrt(0.81 × 1).
        assert!((face.score - 0.9).abs() < 1e-6);
        // Centre (1 + 0.5) × 8 = 12, 4; size 8 × 16.
        assert_eq!(
            face.bounds,
            Rect {
                x: 8.0,
                y: -4.0,
                width: 8.0,
                height: 16.0
            }
        );
        assert_eq!(face.landmarks[0], Point { x: 8.0, y: 0.0 });
    }

    #[test]
    fn short_outputs_are_an_error_not_a_panic() {
        let level = Level {
            stride: 8,
            columns: 2,
            rows: 2,
            class: &[0.0; 4],
            object: &[0.0; 4],
            bounds: &[0.0; 4],
            landmarks: &[0.0; 40],
        };
        assert!(level.decode(&mut Vec::new()).is_err());
    }
}
