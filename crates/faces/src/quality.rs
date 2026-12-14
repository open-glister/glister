// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! How much a face can be trusted for automatic decisions.
//!
//! Every detected face is kept, can be named by hand and assigned
//! automatically, but only *clusterable* faces serve as a person's
//! exemplars or form unnamed groups. The thresholds were calibrated
//! (#51) on the aggregate statistics of a family library's corrections:
//! below a detector score of 0.80 the share of non-faces among reviewed
//! detections rises from 2 % to 11 % and more; turned faces down to a
//! frontality of 0.25 are as reliable as frontal ones, but full profiles
//! as exemplars let more strangers through. Size and sharpness had too
//! few faces below their cut to move them.

use serde::{Deserialize, Serialize};

use crate::align::{ALIGNED_SIZE, AlignedFace, TEMPLATE};
use crate::geometry::{Point, Rect};

/// Minimum detector score of a clusterable face.
pub const MIN_SCORE: f32 = 0.80;
/// Minimum short side of a clusterable face's box, in source pixels.
pub const MIN_SIZE: f32 = 48.0;
/// Minimum [`Quality::frontality`] of a clusterable face: the nose may sit
/// at most 75 % of the way from the eyes' midpoint to one eye.
pub const MIN_FRONTALITY: f32 = 0.25;
/// Minimum [`Quality::sharpness`] of a clusterable face.
pub const MIN_SHARPNESS: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quality {
    /// Short side of the box, in pixels of the full-resolution decode.
    pub size: f32,
    /// Variance of the Laplacian over the aligned crop's centre, in grey
    /// levels squared: low for blurred or upscaled faces.
    pub sharpness: f32,
    /// 1 for a frontal face, falling to 0 as the head turns until the nose
    /// lines up with an eye (yaw proxy from the landmarks).
    pub frontality: f32,
}

impl Quality {
    /// Measures a face from its box and landmarks (full-resolution pixels)
    /// and its aligned crop.
    pub fn measure(bounds: &Rect, landmarks: &[Point; 5], face: &AlignedFace) -> Quality {
        Quality {
            size: bounds.width.min(bounds.height),
            sharpness: sharpness(&face.pixels),
            frontality: frontality(landmarks, face),
        }
    }

    pub fn is_clusterable(&self, score: f32) -> bool {
        score >= MIN_SCORE
            && self.size >= MIN_SIZE
            && self.frontality >= MIN_FRONTALITY
            && self.sharpness >= MIN_SHARPNESS
    }
}

/// Nose offset from the eyes' midpoint, measured in the crop where the
/// eyes are level, relative to half the distance between the eyes.
fn frontality(landmarks: &[Point; 5], face: &AlignedFace) -> f32 {
    let [right_eye, left_eye, nose, _, _] = landmarks.map(|p| face.transform.apply(p));
    let half_eyes = (left_eye.x - right_eye.x).abs() / 2.0;
    if half_eyes <= f32::EPSILON {
        return 0.0;
    }
    let offset = (nose.x - (left_eye.x + right_eye.x) / 2.0).abs();
    (1.0 - offset / half_eyes).clamp(0.0, 1.0)
}

/// Variance of the 4-neighbour Laplacian of the grey crop, over the
/// square spanned by the template's eyes and mouth (the face itself, not
/// the background or black borders).
fn sharpness(pixels: &[u8]) -> f32 {
    let grey: Vec<f32> = pixels
        .chunks_exact(3)
        .map(|rgb| {
            0.299 * f32::from(rgb[0]) + 0.587 * f32::from(rgb[1]) + 0.114 * f32::from(rgb[2])
        })
        .collect();
    let first = TEMPLATE[0].x.floor() as usize;
    let last = TEMPLATE[1].x.ceil() as usize;
    let top = TEMPLATE[0].y.floor() as usize;
    let bottom = TEMPLATE[3].y.ceil() as usize;
    let at = |x: usize, y: usize| grey[y * ALIGNED_SIZE + x];
    let mut values = Vec::with_capacity((last - first) * (bottom - top));
    for y in top..bottom {
        for x in first..last {
            values.push(at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1) - 4.0 * at(x, y));
        }
    }
    let mean = values.iter().sum::<f32>() / values.len() as f32;
    values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32
}

#[cfg(test)]
mod tests {
    use super::{Quality, frontality, sharpness};
    use crate::align::{ALIGNED_SIZE, AlignedFace, Similarity, TEMPLATE};
    use crate::geometry::Point;

    fn crop(pixels: Vec<u8>) -> AlignedFace {
        AlignedFace {
            pixels,
            transform: Similarity::estimate(&TEMPLATE, &TEMPLATE),
        }
    }

    #[test]
    fn flat_crops_are_not_sharp_and_checkerboards_are() {
        let flat = vec![128; ALIGNED_SIZE * ALIGNED_SIZE * 3];
        assert_eq!(sharpness(&flat), 0.0);
        let checker: Vec<u8> = (0..ALIGNED_SIZE * ALIGNED_SIZE)
            .flat_map(|i| {
                let on = (i % ALIGNED_SIZE + i / ALIGNED_SIZE).is_multiple_of(2);
                [if on { 255 } else { 0 }; 3]
            })
            .collect();
        assert!(sharpness(&checker) > 1000.0);
    }

    #[test]
    fn frontal_template_versus_turned_head() {
        let face = crop(vec![0; ALIGNED_SIZE * ALIGNED_SIZE * 3]);
        assert!(frontality(&TEMPLATE, &face) > 0.95);
        let mut turned = TEMPLATE;
        // Nose moved onto the left eye's column: a profile.
        turned[2] = Point {
            x: TEMPLATE[1].x,
            y: TEMPLATE[2].y,
        };
        assert_eq!(frontality(&turned, &face), 0.0);
    }

    #[test]
    fn clusterable_needs_every_measure() {
        let good = Quality {
            size: 100.0,
            sharpness: 100.0,
            frontality: 0.9,
        };
        assert!(good.is_clusterable(0.9));
        assert!(good.is_clusterable(0.8));
        assert!(!good.is_clusterable(0.75));
        assert!(!Quality { size: 30.0, ..good }.is_clusterable(0.9));
        assert!(
            !Quality {
                frontality: 0.1,
                ..good
            }
            .is_clusterable(0.9)
        );
    }
}
