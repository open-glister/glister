// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Shotwell's stored edits (#29): the `transformations` text of its
//! `PhotoTable`, read as Shotwell 0.32.15 reads it and rendered with a port
//! of Shotwell's own code (LGPL-2.1-or-later, in the modules that say so).
//! The original file is never written: the edits are applied to its pixels
//! each time they are shown.
//!
//! Shotwell renders a photo (`Photo.get_pixbuf_with_options`) from its
//! stored pixels, decoded without their orientation, in this order:
//!
//! 1. red-eye reduction,
//! 2. straightening,
//! 3. cropping, all three in the stored pixels' frame
//!    ([`Edits::apply_geometry`]);
//! 4. turning the picture upright by Shotwell's orientation, rotations made
//!    in Shotwell included;
//! 5. scaling to the size wanted;
//! 6. colour adjustments, last, on the scaled pixels
//!    ([`Edits::apply_adjustments`]).
//!
//! The caller decodes, orients and scales between those two calls
//! (`glister_media`). Shotwell's other `transformations` groups are none;
//! a photo whose edits were made in an external editor is rendered by
//! Shotwell from that editor's copy, which this does not read.

mod auto;
mod color;
mod geometry;
mod keyfile;
mod parse;
mod write;

pub use color::Adjustments;
pub use geometry::{CropBox, RedEye};

/// Packed RGB8 pixels: rows of `width * 3` bytes, no padding.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The edits Shotwell stores for one photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edits {
    /// In the stored pixels' frame, applied in order.
    pub red_eyes: Vec<RedEye>,
    /// A quarter turn at most either way; positive turns clockwise.
    pub straighten_degrees: Option<f64>,
    /// In the frame of the stored pixels once straightened.
    pub crop: Option<CropBox>,
    /// Present when Shotwell stored an `adjustments` group, even one left
    /// at rest.
    pub adjustments: Option<Adjustments>,
}

/// Bumped when the rendering of the same edits changes, so that what was
/// rendered before is rendered again.
const RENDERING_VERSION: u8 = 1;

impl Adjustments {
    /// Shotwell's "Enhance" for `image`, the picture as shown before any
    /// colour adjustment: lifted shadows or expanded levels, every other
    /// slider at rest.
    pub fn auto_enhance(image: &RgbImage) -> Self {
        auto::auto_enhance(image)
    }
}

/// How many pixels of `image` have each intensity (the HSV value, the
/// largest of the three channels): the histogram the levels are set on.
pub fn intensities(image: &RgbImage) -> [u64; 256] {
    auto::intensities(image)
}

impl Edits {
    /// The edits in Shotwell's `transformations` text, and a description
    /// of each part that could not be read, which is left out: never a
    /// crash, whatever the text.
    pub fn from_shotwell(transformations: &str) -> (Self, Vec<String>) {
        parse::parse(transformations)
    }

    /// The edits as Shotwell's `transformations` text, which
    /// [`Self::from_shotwell`] reads back to the same edits: empty for
    /// none. Values must be in the ranges that reading accepts (a quarter
    /// turn at most, levels from 0 to 255, finite decimals).
    pub fn to_shotwell(&self) -> String {
        write::write(self)
    }

    /// Whether rendering through them changes nothing.
    pub fn is_empty(&self) -> bool {
        self.red_eyes.is_empty()
            && self.straighten_degrees.is_none_or(|degrees| degrees == 0.0)
            && self.crop.is_none()
            && self
                .adjustments
                .is_none_or(|adjustments| adjustments.is_identity())
    }

    /// Steps 1 to 3: red-eye, straightening, crop, on the stored pixels.
    pub fn apply_geometry(&self, mut image: RgbImage) -> RgbImage {
        for eye in &self.red_eyes {
            geometry::reduce_red_eye(&mut image, eye);
        }
        if let Some(degrees) = self.straighten_degrees.filter(|degrees| *degrees != 0.0) {
            image = geometry::straighten(&image, degrees);
        }
        match &self.crop {
            Some(crop) => geometry::crop(image, crop),
            None => image,
        }
    }

    /// The size [`Self::apply_geometry`] gives stored pixels `width` ×
    /// `height` large.
    pub fn geometry_size(&self, width: u32, height: u32) -> (u32, u32) {
        let (width, height) = match self.straighten_degrees {
            Some(degrees) => geometry::straightened_size(width, height, degrees),
            None => (width, height),
        };
        self.crop
            .and_then(|crop| crop.region(width, height))
            .map_or((width, height), |(_, _, width, height)| (width, height))
    }

    /// Where the point (`x`, `y`) of stored pixels `width` × `height` large
    /// lies in the picture [`Self::apply_geometry`] makes of them, in
    /// coordinates whose unit is a pixel's side (the picture's corners are
    /// at 0 and its size). Red-eye moves nothing.
    pub fn point_to_geometry(&self, width: u32, height: u32, point: (f64, f64)) -> (f64, f64) {
        let degrees = self.straighten_degrees.unwrap_or(0.0);
        let (x, y) = geometry::straightened_point(width, height, degrees, point);
        let (left, top) = self.crop_offset(width, height);
        (x - left, y - top)
    }

    /// [`Self::point_to_geometry`], backwards: the point of the stored
    /// pixels.
    pub fn point_from_geometry(&self, width: u32, height: u32, (x, y): (f64, f64)) -> (f64, f64) {
        let degrees = self.straighten_degrees.unwrap_or(0.0);
        let (left, top) = self.crop_offset(width, height);
        geometry::unstraightened_point(width, height, degrees, (x + left, y + top))
    }

    /// Where the crop starts in the straightened stored pixels.
    fn crop_offset(&self, width: u32, height: u32) -> (f64, f64) {
        let (width, height) = match self.straighten_degrees {
            Some(degrees) => geometry::straightened_size(width, height, degrees),
            None => (width, height),
        };
        self.crop
            .and_then(|crop| crop.region(width, height))
            .map_or((0.0, 0.0), |(left, top, _, _)| {
                (f64::from(left), f64::from(top))
            })
    }

    /// Step 6: the colour adjustments, on the upright, scaled picture.
    pub fn apply_adjustments(&self, image: &mut RgbImage) {
        if let Some(adjustments) = &self.adjustments {
            color::Transformer::new(adjustments).transform(image);
        }
    }

    /// A digest of what the edits render, stable across runs: equal edits
    /// give equal digests, and a rendered copy made with another digest is
    /// out of date.
    pub fn fingerprint(&self) -> u64 {
        let mut bytes = vec![RENDERING_VERSION];
        for eye in &self.red_eyes {
            bytes.push(b'r');
            for value in [eye.center_x, eye.center_y, eye.radius] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        if let Some(degrees) = self.straighten_degrees {
            bytes.push(b's');
            bytes.extend_from_slice(&degrees.to_bits().to_le_bytes());
        }
        if let Some(crop) = self.crop {
            bytes.push(b'c');
            for value in [crop.left, crop.top, crop.right, crop.bottom] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        if let Some(a) = self.adjustments {
            bytes.push(b'a');
            for value in [a.black_point, a.white_point] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            for value in [
                a.shadows,
                a.highlights,
                a.temperature,
                a.tint,
                a.saturation,
                a.exposure,
                a.contrast,
            ] {
                bytes.extend_from_slice(&value.to_bits().to_le_bytes());
            }
        }
        fnv1a64(&bytes)
    }
}

/// FNV-1a, 64 bits: stable forever, unlike the standard library's hasher.
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Runs `job` over bands of whole rows of `pixels` (rows of `row_bytes`)
/// on as many threads as Shotwell's `PixelTransformer` uses: one per
/// processor but one, at least one. `job` gets each band's first row.
pub(crate) fn for_each_band(
    pixels: &mut [u8],
    row_bytes: usize,
    job: impl Fn(usize, &mut [u8]) + Sync,
) {
    if row_bytes == 0 {
        return;
    }
    let rows = pixels.len() / row_bytes;
    let threads = std::thread::available_parallelism()
        .map_or(1, |threads| threads.get().saturating_sub(1))
        .clamp(1, rows.max(1));
    let band_rows = rows.div_ceil(threads).max(1);
    if threads == 1 {
        job(0, pixels);
        return;
    }
    std::thread::scope(|scope| {
        for (index, band) in pixels.chunks_mut(band_rows * row_bytes).enumerate() {
            let job = &job;
            scope.spawn(move || job(index * band_rows, band));
        }
    });
}

#[cfg(test)]
mod tests;
