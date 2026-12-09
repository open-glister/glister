// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! One photo in, its faces out: decode, detect, align, embed, measure.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use fast_image_resize as resize;

use glister_media::Thumbnail;
use serde::{Deserialize, Serialize};

use crate::FaceError;
use crate::align::{ALIGNED_SIZE, TEMPLATE, align};
use crate::detect::Detector;
use crate::embed::{Embedder, Embedding};
use crate::geometry::{Point, Rect};
use crate::quality::Quality;

/// Detection runs on a copy whose long edge is at most this. YuNet's cost
/// grows with the pixel count and jumps above about 1.5 MP (design study,
/// §3.1); faces are then aligned from the full-resolution decode.
pub const DETECTION_LONG_EDGE: u32 = 1024;

/// Model files and their identities. A face model is the detector and
/// embedder pair: embeddings and thresholds belong to it.
pub struct Models {
    pub detector: PathBuf,
    pub embedder: PathBuf,
}

impl Models {
    pub const DETECTOR_FILE: &str = "face_detection_yunet_2026may.onnx";
    pub const EMBEDDER_FILE: &str = "face_recognition_sface_2021dec_f16.onnx";
    pub const DETECTOR_ID: &str = "yunet-2026may";
    pub const EMBEDDER_ID: &str = "sface-2021dec-f16";

    /// The pinned model files in `directory`.
    pub fn in_directory(directory: &Path) -> Models {
        Models {
            detector: directory.join(Self::DETECTOR_FILE),
            embedder: directory.join(Self::EMBEDDER_FILE),
        }
    }
}

/// A detected face. Box and landmarks are fractions (0..1) of the picture
/// as displayed, i.e. after its EXIF orientation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub bounds: Rect,
    pub landmarks: [Point; 5],
    pub score: f32,
    pub quality: Quality,
    pub embedding: Embedding,
}

impl Face {
    pub fn is_clusterable(&self) -> bool {
        self.quality.is_clusterable(self.score)
    }
}

/// Owns one session per model. Sessions are not shared between threads:
/// run one engine per worker thread.
pub struct FaceEngine {
    pub detector: Detector,
    pub embedder: Embedder,
}

impl FaceEngine {
    /// Loads both models, each running on at most `threads` threads.
    pub fn new(models: &Models, threads: usize) -> Result<Self, FaceError> {
        Ok(Self {
            detector: Detector::new(&models.detector, threads)?,
            embedder: Embedder::new(&models.embedder, threads)?,
        })
    }

    /// Decodes the photo at `path` (sandboxed, oriented) and analyses it.
    pub fn analyze_file(&mut self, path: &Path) -> Result<Vec<Face>, FaceError> {
        let image = glister_media::decode_photo(path, &gio::Cancellable::new())?;
        self.analyze(&image)
    }

    /// Analyses a decoded, oriented, full-resolution image.
    pub fn analyze(&mut self, image: &Thumbnail) -> Result<Vec<Face>, FaceError> {
        let small = detection_copy(image);
        let scale_x = image.width as f32 / small.width as f32;
        let scale_y = image.height as f32 / small.height as f32;
        let mut faces = Vec::new();
        for detection in self.detector.detect(&small)? {
            let bounds = detection.bounds.scaled(scale_x, scale_y);
            let landmarks = detection.landmarks.map(|p| p.scaled(scale_x, scale_y));
            faces.push(self.describe(image, bounds, &landmarks, detection.score)?);
        }
        Ok(faces)
    }

    /// Decodes the photo at `path` and embeds the face inside `bounds`.
    pub fn embed_box_in_file(&mut self, path: &Path, bounds: Rect) -> Result<Face, FaceError> {
        let image = glister_media::decode_photo(path, &gio::Cancellable::new())?;
        self.embed_box(&image, bounds)
    }

    /// Embeds the face inside `bounds`, fractions of the displayed picture:
    /// a box the user drew, or a face the user vouched for that a rescan
    /// missed. The detector runs again on the box widened by half its size
    /// on each side, and the detection lying mostly inside the box supplies
    /// the landmarks and score. If there is none, the alignment template is
    /// stretched over the box instead, and the score is 0: the face is
    /// embedded but never drives automatic decisions. The returned box is
    /// `bounds`.
    pub fn embed_box(&mut self, image: &Thumbnail, bounds: Rect) -> Result<Face, FaceError> {
        let (width, height) = (image.width as f32, image.height as f32);
        let target = bounds.scaled(width, height);
        let left = (target.x - target.width / 2.0).clamp(0.0, width - 1.0) as u32;
        let top = (target.y - target.height / 2.0).clamp(0.0, height - 1.0) as u32;
        let right = (target.x + target.width * 1.5).clamp(left as f32 + 1.0, width) as u32;
        let bottom = (target.y + target.height * 1.5).clamp(top as f32 + 1.0, height) as u32;
        let crop = crop(image, left, top, right - left, bottom - top);
        let small = detection_copy(&crop);
        let scale_x = crop.width as f32 / small.width as f32;
        let scale_y = crop.height as f32 / small.height as f32;
        let to_image = |p: Point| Point {
            x: p.x * scale_x + left as f32,
            y: p.y * scale_y + top as f32,
        };
        let found = self
            .detector
            .detect(&small)?
            .into_iter()
            .map(|detection| {
                let corner = to_image(Point {
                    x: detection.bounds.x,
                    y: detection.bounds.y,
                });
                let rect = Rect {
                    x: corner.x,
                    y: corner.y,
                    width: detection.bounds.width * scale_x,
                    height: detection.bounds.height * scale_y,
                };
                (rect, detection.landmarks.map(to_image), detection.score)
            })
            .filter(|(rect, _, _)| rect.overlap_of_smaller(&target) >= 0.5)
            .max_by(|a, b| a.0.iou(&target).total_cmp(&b.0.iou(&target)));
        let (landmarks, score) = match found {
            Some((_, landmarks, score)) => (landmarks, score),
            None => {
                let side = ALIGNED_SIZE as f32;
                let stretched = TEMPLATE.map(|p| Point {
                    x: target.x + p.x / side * target.width,
                    y: target.y + p.y / side * target.height,
                });
                (stretched, 0.0)
            }
        };
        let mut face = self.describe(image, target, &landmarks, score)?;
        face.bounds = bounds;
        Ok(face)
    }

    /// Aligns, measures and embeds one face given in image pixels.
    fn describe(
        &mut self,
        image: &Thumbnail,
        bounds: Rect,
        landmarks: &[Point; 5],
        score: f32,
    ) -> Result<Face, FaceError> {
        let (fraction_x, fraction_y) = (1.0 / image.width as f32, 1.0 / image.height as f32);
        let aligned = align(image, landmarks);
        Ok(Face {
            bounds: clamp_unit(bounds.scaled(fraction_x, fraction_y)),
            landmarks: landmarks.map(|p| p.scaled(fraction_x, fraction_y)),
            score,
            quality: Quality::measure(&bounds, landmarks, &aligned),
            embedding: self.embedder.embed(&aligned)?,
        })
    }
}

/// A copy of a region of `image`, in pixels.
fn crop(image: &Thumbnail, left: u32, top: u32, width: u32, height: u32) -> Thumbnail {
    let stride = image.width as usize * 3;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for row in top..top + height {
        let start = row as usize * stride + left as usize * 3;
        pixels.extend_from_slice(&image.pixels[start..start + width as usize * 3]);
    }
    Thumbnail {
        width,
        height,
        pixels,
    }
}

/// The image itself when small enough, else a copy downscaled with a box
/// filter: each pixel averages the source pixels it covers. That is
/// anti-aliased, and several times cheaper than the thumbnails' Lanczos
/// filter, whose sharpness the detector does not need.
pub fn detection_copy(image: &Thumbnail) -> Cow<'_, Thumbnail> {
    let long_edge = image.width.max(image.height);
    if long_edge <= DETECTION_LONG_EDGE {
        return Cow::Borrowed(image);
    }
    let scale = f64::from(DETECTION_LONG_EDGE) / f64::from(long_edge);
    let side = |value: u32| ((f64::from(value) * scale).round() as u32).max(1);
    let (width, height) = (side(image.width), side(image.height));
    let source = resize::images::ImageRef::new(
        image.width,
        image.height,
        &image.pixels,
        resize::PixelType::U8x3,
    )
    .expect("pixel buffer matches its dimensions");
    let mut target = resize::images::Image::new(width, height, resize::PixelType::U8x3);
    resize::Resizer::new()
        .resize(
            &source,
            &mut target,
            &resize::ResizeOptions::new()
                .resize_alg(resize::ResizeAlg::Convolution(resize::FilterType::Box)),
        )
        .expect("same pixel type on both sides");
    Cow::Owned(Thumbnail {
        width,
        height,
        pixels: target.into_vec(),
    })
}

/// Faces at the picture's edge extend past it; stored boxes stay inside.
fn clamp_unit(rect: Rect) -> Rect {
    let x = rect.x.clamp(0.0, 1.0);
    let y = rect.y.clamp(0.0, 1.0);
    Rect {
        x,
        y,
        width: ((rect.x + rect.width).clamp(0.0, 1.0) - x).max(0.0),
        height: ((rect.y + rect.height).clamp(0.0, 1.0) - y).max(0.0),
    }
}
