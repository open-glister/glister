// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! SFace embeddings (OpenCV Zoo, `face_recognition_sface_2021dec`, its
//! weights stored as 16-bit floats and computed in fp32: `docs/models.md`).

use std::path::Path;

use ort::session::Session;
use ort::value::TensorRef;
use serde::{Deserialize, Serialize};

use crate::FaceError;
use crate::align::{ALIGNED_SIZE, AlignedFace};

/// A unit-length face descriptor. Two descriptors are comparable only when
/// the same model produced them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Embedding(Vec<f32>);

impl Embedding {
    /// Scales `vector` to unit length; `None` for a zero or non-finite one.
    pub fn normalized(mut vector: Vec<f32>) -> Option<Embedding> {
        let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        if !norm.is_finite() || norm <= f32::EPSILON {
            return None;
        }
        for value in &mut vector {
            *value /= norm;
        }
        Some(Embedding(vector))
    }

    /// An embedding read back from storage, as [`Embedding::as_slice`]
    /// gave it: already unit length, and kept bit for bit (normalising it
    /// again could change its last bits).
    pub fn from_stored(vector: Vec<f32>) -> Embedding {
        Embedding(vector)
    }

    /// Cosine similarity, in −1..1.
    pub fn similarity(&self, other: &Embedding) -> f32 {
        // Eight independent sums let the compiler use SIMD lanes; a single
        // running sum fixes the order of float additions and cannot. This
        // is the hot loop of clustering (n² / 2 pairs).
        let (a, b) = (self.0.chunks_exact(8), other.0.chunks_exact(8));
        let tail: f32 = a
            .remainder()
            .iter()
            .zip(b.remainder())
            .map(|(x, y)| x * y)
            .sum();
        let mut lanes = [0.0_f32; 8];
        for (x, y) in a.zip(b) {
            for lane in 0..8 {
                lanes[lane] += x[lane] * y[lane];
            }
        }
        lanes.iter().sum::<f32>() + tail
    }

    pub fn as_slice(&self) -> &[f32] {
        &self.0
    }
}

pub struct Embedder {
    session: Session,
    /// Reused planar input buffer.
    input: Vec<f32>,
}

impl Embedder {
    pub fn new(model: &Path, threads: usize) -> Result<Self, FaceError> {
        Ok(Self {
            session: crate::runtime::session(model, threads)?,
            input: Vec::new(),
        })
    }

    pub fn embed(&mut self, face: &AlignedFace) -> Result<Embedding, FaceError> {
        // Planar RGB, 0..255: OpenCV swaps its BGR crop to RGB for SFace.
        let plane = ALIGNED_SIZE * ALIGNED_SIZE;
        self.input.clear();
        self.input.resize(3 * plane, 0.0);
        for (at, rgb) in face.pixels.chunks_exact(3).enumerate() {
            for (channel, &value) in rgb.iter().enumerate() {
                self.input[channel * plane + at] = f32::from(value);
            }
        }
        let input =
            TensorRef::from_array_view(([1, 3, ALIGNED_SIZE, ALIGNED_SIZE], &self.input[..]))?;
        let outputs = self.session.run(ort::inputs![input])?;
        let (_, vector) = outputs[0].try_extract_tensor::<f32>()?;
        Embedding::normalized(vector.to_vec())
            .ok_or_else(|| FaceError::Model("SFace returned a zero or invalid vector".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::Embedding;

    #[test]
    fn normalizes_and_compares() {
        let a = Embedding::normalized(vec![3.0, 4.0]).expect("non-zero");
        assert_eq!(a.as_slice(), &[0.6, 0.8]);
        assert!((a.similarity(&a) - 1.0).abs() < 1e-6);
        let b = Embedding::normalized(vec![-4.0, 3.0]).expect("non-zero");
        assert!(a.similarity(&b).abs() < 1e-6);
        assert_eq!(Embedding::normalized(vec![0.0, 0.0]), None);
        assert_eq!(Embedding::normalized(vec![f32::NAN, 1.0]), None);
    }
}
