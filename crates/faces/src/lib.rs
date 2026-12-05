// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! People: local face detection, embedding, matching and clustering.
//!
//! - [`FaceEngine`]: decodes a photo, detects faces with YuNet, aligns
//!   them and embeds them with SFace, on Debian's ONNX Runtime ([`runtime`]).
//! - [`people`]: pure assignment and clustering that never overwrites what
//!   the user decided.
//! - [`protocol`]: the messages of the `glister-faces-worker` process,
//!   which runs the engine at idle priority away from the window.
//!
//! Design and sources: `docs/research/faces.md`; models: `docs/models.md`.
//! Nothing here touches the database or the network.

pub mod align;
pub mod detect;
pub mod embed;
mod engine;
pub mod geometry;
pub mod people;
pub mod priority;
pub mod protocol;
pub mod quality;
pub mod runtime;
#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;
pub mod theme;

pub use embed::Embedding;
pub use engine::{DETECTION_LONG_EDGE, Face, FaceEngine, Models, detection_copy};

use glister_media::ThumbnailError;

#[derive(Debug)]
pub enum FaceError {
    /// ONNX Runtime could not be loaded or failed to run a model.
    Runtime(String),
    /// A model's outputs did not have the expected shape.
    Model(String),
    Decode(ThumbnailError),
}

impl std::fmt::Display for FaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(message) => write!(f, "ONNX Runtime: {message}"),
            Self::Model(message) => write!(f, "unexpected model output: {message}"),
            Self::Decode(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FaceError {}

impl From<ort::Error> for FaceError {
    fn from(error: ort::Error) -> Self {
        Self::Runtime(error.to_string())
    }
}

impl From<ThumbnailError> for FaceError {
    fn from(error: ThumbnailError) -> Self {
        Self::Decode(error)
    }
}
