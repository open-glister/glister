// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Glister's photo edits (#115): what a photo's edits are ([`Edits`]),
//! the text the library and the sidecar keep them as, and their
//! rendering on 8-bit sRGB pixels.
//!
//! The geometry is made first, on the stored pixels: the red-eye fixes,
//! the straightening (a rotation about the centre, onto the canvas that
//! holds the whole turned picture), then the crop, a box of that canvas.
//! The colours come last ([`Edits::apply_adjustments`]), so that they are
//! made on the picture once scaled: see the `colour` module.
//!
//! Everything here is pure: no file, no decoding, no dependency.

mod colour;
mod framing;
mod geometry;
mod text;
mod threads;

#[cfg(test)]
mod tests;

pub use colour::{Adjustments, intensities};
pub use framing::{Framing, auto_framing};
pub use geometry::{CropBox, MAX_STRAIGHTEN, RedEye};

/// Packed 8-bit sRGB pixels, three bytes each, row after row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A photo's edits. [`Edits::default`] changes nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edits {
    /// The red-eye fixes, in the stored pixels.
    pub red_eyes: Vec<RedEye>,
    /// The straightening: degrees clockwise, at most [`MAX_STRAIGHTEN`]
    /// either way.
    pub straighten_degrees: Option<f64>,
    /// The crop, in the pixels of the straightened canvas.
    pub crop: Option<CropBox>,
    /// The colour adjustments.
    pub adjustments: Option<Adjustments>,
}

/// Changes when the rendering does: the pictures cached under a
/// [`Edits::fingerprint`] are then made again.
const RENDERING_VERSION: u8 = 2;

impl Edits {
    /// The edits `text` holds ([`Edits::to_text`]). Text of another form
    /// holds none, and a value that does not read is left out.
    pub fn from_text(text: &str) -> Self {
        text::parse(text)
    }

    /// The edits as text; empty when they change nothing.
    pub fn to_text(&self) -> String {
        text::write(&self.clone().normalised())
    }

    /// The same edits with every value in its range, and without those
    /// that change nothing.
    #[must_use]
    pub fn normalised(mut self) -> Self {
        self.red_eyes.retain(|eye| eye.radius >= 1);
        self.straighten_degrees = self.straightening();
        // A box that holds no pixel of any canvas is no crop.
        self.crop = self
            .crop
            .filter(|crop| crop.right >= crop.left.max(0) && crop.bottom >= crop.top.max(0));
        self.adjustments = self
            .adjustments
            .map(Adjustments::normalised)
            .filter(|adjustments| !adjustments.is_identity());
        self
    }

    /// The same edits for the picture resampled from `from` to `to`
    /// stored pixels (width, height), to the nearest pixel.
    #[must_use]
    pub fn resampled(mut self, from: (u32, u32), to: (u32, u32)) -> Self {
        let scale_of = |value: f64, from: u32, to: u32| {
            (value * f64::from(to) / f64::from(from.max(1))).round()
        };
        let scale = |value: i32, from: u32, to: u32| scale_of(f64::from(value), from, to) as i32;
        for eye in &mut self.red_eyes {
            eye.center_x = scale(eye.center_x, from.0, to.0);
            eye.center_y = scale(eye.center_y, from.1, to.1);
            eye.radius = scale(eye.radius, from.0, to.0).max(1);
        }
        if let Some(crop) = &mut self.crop {
            // Its last column and row are in it: the edge after them is
            // what scales.
            crop.left = scale(crop.left, from.0, to.0);
            crop.top = scale(crop.top, from.1, to.1);
            crop.right = (scale_of(f64::from(crop.right) + 1.0, from.0, to.0) - 1.0) as i32;
            crop.bottom = (scale_of(f64::from(crop.bottom) + 1.0, from.1, to.1) - 1.0) as i32;
        }
        self
    }

    /// The same edits for the picture's `size` stored pixels (width,
    /// height) stored turned: mirrored horizontally if `mirrored`, then
    /// turned `quarter_turns` quarter turns clockwise.
    #[must_use]
    pub fn turned(mut self, mirrored: bool, quarter_turns: u8, size: (u32, u32)) -> Self {
        // One pixel of a `width`-wide picture, mirrored then turned a
        // quarter clockwise, with that picture's size after each.
        let mirror = |x: i32, width: u32| width as i32 - 1 - x;
        let quarter = |(x, y): (i32, i32), (width, height): (u32, u32)| {
            ((height as i32 - 1 - y, x), (height, width))
        };
        let canvas = self.canvas(size.0, size.1);
        for eye in &mut self.red_eyes {
            let mut at = (eye.center_x, eye.center_y);
            if mirrored {
                at.0 = mirror(at.0, size.0);
            }
            let mut size = size;
            for _ in 0..quarter_turns % 4 {
                (at, size) = quarter(at, size);
            }
            (eye.center_x, eye.center_y) = at;
        }
        if let Some(crop) = &mut self.crop {
            // Its two corners turn as pixels of the canvas do.
            let (mut first, mut last) = ((crop.left, crop.top), (crop.right, crop.bottom));
            if mirrored {
                (first.0, last.0) = (mirror(first.0, canvas.0), mirror(last.0, canvas.0));
            }
            let mut size = canvas;
            for _ in 0..quarter_turns % 4 {
                (first, _) = quarter(first, size);
                (last, size) = quarter(last, size);
            }
            *crop = CropBox::new(
                first.0.min(last.0),
                first.1.min(last.1),
                first.0.max(last.0),
                first.1.max(last.1),
            );
        }
        if mirrored {
            // Clockwise in a mirror is the other way.
            self.straighten_degrees = self.straighten_degrees.map(|degrees| -degrees);
        }
        self
    }

    /// Whether the edits change nothing.
    pub fn is_empty(&self) -> bool {
        self.red_eyes.is_empty()
            && self.straightening().is_none()
            && self.crop.is_none()
            && self.adjustments.is_none_or(|it| it.is_identity())
    }

    /// The angle the photo is turned by, in its range; `None` for none.
    fn straightening(&self) -> Option<f64> {
        self.straighten_degrees
            .filter(|degrees| degrees.is_finite() && *degrees != 0.0)
            .map(|degrees| degrees.clamp(-MAX_STRAIGHTEN, MAX_STRAIGHTEN))
    }

    /// The canvas the straightening makes of `width` × `height` stored
    /// pixels: theirs when not straightened.
    fn canvas(&self, width: u32, height: u32) -> (u32, u32) {
        match self.straightening() {
            Some(degrees) => geometry::canvas(width, height, degrees),
            None => (width, height),
        }
    }

    /// The part of the canvas kept: `(left, top, width, height)`.
    fn kept(&self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let canvas = self.canvas(width, height);
        self.crop
            .and_then(|crop| crop.region(canvas.0, canvas.1))
            .unwrap_or((0, 0, canvas.0, canvas.1))
    }

    /// `image`, stored pixels, with the red-eye fixes, the straightening
    /// and the crop.
    pub fn apply_geometry(&self, mut image: RgbImage) -> RgbImage {
        for eye in &self.red_eyes {
            geometry::fix_red_eye(&mut image, eye);
        }
        let kept = self.kept(image.width, image.height);
        match self.straightening() {
            Some(degrees) => geometry::straighten(&image, degrees, kept),
            None if kept == (0, 0, image.width, image.height) => image,
            None => geometry::crop(&image, kept),
        }
    }

    /// The size of `width` × `height` stored pixels once straightened and
    /// cropped.
    pub fn geometry_size(&self, width: u32, height: u32) -> (u32, u32) {
        let (_, _, width, height) = self.kept(width, height);
        (width, height)
    }

    /// Where the straightening and the crop show `point` of `width` ×
    /// `height` stored pixels, in coordinates whose unit is a pixel's
    /// side.
    pub fn point_to_geometry(&self, width: u32, height: u32, point: (f64, f64)) -> (f64, f64) {
        let (x, y) = match self.straightening() {
            Some(degrees) => geometry::to_canvas(width, height, degrees, point),
            None => point,
        };
        let (left, top, _, _) = self.kept(width, height);
        (x - f64::from(left), y - f64::from(top))
    }

    /// [`Edits::point_to_geometry`], backwards.
    pub fn point_from_geometry(&self, width: u32, height: u32, (x, y): (f64, f64)) -> (f64, f64) {
        let (left, top, _, _) = self.kept(width, height);
        let point = (x + f64::from(left), y + f64::from(top));
        match self.straightening() {
            Some(degrees) => geometry::from_canvas(width, height, degrees, point),
            None => point,
        }
    }

    /// Adjusts the colours of `image`, the picture once its geometry is
    /// made and it is scaled.
    pub fn apply_adjustments(&self, image: &mut RgbImage) {
        if let Some(adjustments) = self.adjustments.map(Adjustments::normalised)
            && !adjustments.is_identity()
        {
            colour::apply(&adjustments, image);
        }
    }

    /// Identifies what is rendered, from one run to the next: FNV-1a of
    /// the rendering's version and the edits' text.
    pub fn fingerprint(&self) -> u64 {
        let text = self.to_text();
        std::iter::once(RENDERING_VERSION)
            .chain(text.bytes())
            .fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }
}
