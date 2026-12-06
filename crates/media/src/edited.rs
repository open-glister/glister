// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Photos shown with the edits Shotwell stores for them (#29): red-eye,
//! straightening, crop and colour adjustments, rendered by
//! `glister_shotwell_edits` (a port of Shotwell's own code) each time the
//! photo is decoded. The original is never written.
//!
//! A photo rotated in Glister is shown the same way, in the orientation
//! the library holds for it, with or without edits from Shotwell
//! ([`Edited::turned`]).
//!
//! The steps follow Shotwell's `Photo.get_pixbuf_with_options`: the stored
//! pixels, decoded at full size without their orientation; the red-eye,
//! straightening and crop; the orientation Shotwell shows the photo in;
//! the scaling; the colour adjustments, last. Shotwell scales bilinearly,
//! this with Lanczos 3, as every other picture here. The scaling is done
//! before the orientation, which only moves whole pixels and so gives the
//! same picture, to turn a thumbnail rather than the full-size picture.
//!
//! Photos with edits are decoded in glycin's sandbox, never through the
//! in-process JPEG fast path, which cannot apply them. A photo only
//! turned keeps the fast path for its resampled copies: its pixels are
//! the file's, shown in another orientation.
//!
//! Faces stay where they were found: in the photo as its file shows it,
//! upright by the file's own orientation (`decode_photo`, which the face
//! scanner and the face crops decode). [`FaceFrames`] moves a box between
//! that frame and the edited picture, both ways.

use std::path::Path;

use gio::prelude::CancellableExt;
use glister_shotwell_edits::{Edits, RgbImage};

use crate::jpeg;
use crate::metadata::{ImageFormat, Orientation, read_photo_metadata};
use crate::thumbnail::{self, Fit, Picture, PictureFormat, Thumbnail, ThumbnailError};

/// A photo's Shotwell edits, if any, with the orientation the library
/// shows it in.
#[derive(Clone, Debug, PartialEq)]
pub struct Edited {
    edits: Edits,
    orientation: Orientation,
}

impl Edited {
    /// The edits in Shotwell's `transformations` text, for a photo Shotwell
    /// shows in `orientation` (its `orientation` column, which holds the
    /// rotations made in Shotwell). `None` when they change nothing. Parts
    /// that cannot be read are left out here without a word: the Shotwell
    /// import reports them.
    pub fn from_shotwell(transformations: &str, orientation: Orientation) -> Option<Self> {
        let (edits, _problems) = Edits::from_shotwell(transformations);
        (!edits.is_empty()).then_some(Self { edits, orientation })
    }

    /// A photo without edits, shown in `orientation` whatever its file
    /// says: one rotated in Glister.
    pub fn turned(orientation: Orientation) -> Self {
        Self {
            edits: Edits::default(),
            orientation,
        }
    }

    /// The same edits, shown in `orientation`. `None` for a photo
    /// without edits that is no longer `turned` (its rotation was
    /// undone): it is shown as its file says, as any other.
    pub fn shown_in(&self, orientation: Orientation, turned: bool) -> Option<Self> {
        (turned || !self.edits.is_empty()).then(|| Self {
            edits: self.edits.clone(),
            orientation,
        })
    }

    /// The orientation the photo is shown in.
    pub fn orientation(&self) -> Orientation {
        self.orientation
    }

    /// The edits rendered.
    pub fn edits(&self) -> &Edits {
        &self.edits
    }

    /// The displayed size of a photo whose stored pixels are `width` ×
    /// `height`: once edited and oriented.
    pub fn displayed_size(&self, width: u32, height: u32) -> (u32, u32) {
        let (width, height) = self.edits.geometry_size(width, height);
        if self.orientation.swaps_dimensions() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// The frames of the photo at `path`: its stored size and its file's
    /// orientation, read from the file. `None` when they cannot be read,
    /// or for formats whose stored size the reader does not give (HEIF,
    /// AVIF, JPEG XL give the displayed one).
    pub fn face_frames(&self, path: &Path) -> Option<FaceFrames> {
        let metadata = read_photo_metadata(path).ok()?;
        if matches!(
            metadata.format,
            ImageFormat::Heif | ImageFormat::Avif | ImageFormat::Jxl
        ) {
            return None;
        }
        Some(self.face_frames_of(metadata.width, metadata.height, metadata.orientation))
    }

    /// The frames of a photo whose stored pixels are `width` × `height`
    /// and whose file says `file_orientation`.
    pub fn face_frames_of(
        &self,
        width: u32,
        height: u32,
        file_orientation: Orientation,
    ) -> FaceFrames {
        FaceFrames {
            edited: self.clone(),
            width: width.max(1),
            height: height.max(1),
            file_orientation,
        }
    }

    /// Identifies what is rendered: another digest means another picture.
    pub fn digest(&self) -> u64 {
        self.edits.fingerprint().rotate_left(8) ^ u64::from(self.orientation.exif_value())
    }

    /// The photo at `path`, edited, at full size, for display.
    pub fn decode_picture(
        &self,
        path: &Path,
        cancellable: &gio::Cancellable,
    ) -> Result<Picture, ThumbnailError> {
        let image = self.render(path, cancellable, None)?;
        Ok(Picture {
            width: image.width,
            height: image.height,
            stride: image.width * 3,
            format: PictureFormat::Rgb8,
            bytes: gio::glib::Bytes::from_owned(image.pixels),
        })
    }

    /// [`crate::export::decode_copy`] of the photo at `path`, edited.
    pub fn decode_copy(
        &self,
        path: &Path,
        cancellable: &gio::Cancellable,
        long_edge: Option<u32>,
    ) -> Result<Thumbnail, ThumbnailError> {
        self.render(path, cancellable, long_edge.map(Fit::LongEdge))
    }

    /// The photo at `path`, edited, resampled as `fit` says when given.
    pub(crate) fn render(
        &self,
        path: &Path,
        cancellable: &gio::Cancellable,
        fit: Option<Fit>,
    ) -> Result<Thumbnail, ThumbnailError> {
        if cancellable.is_cancelled() {
            return Err(ThumbnailError::Cancelled);
        }
        // Only turned: the file's pixels, which the fast path decodes.
        if self.edits.is_empty()
            && let Some(fit) = fit
            && let Some(bytes) = thumbnail::read_if_jpeg(path)?
            && let Some(image) = jpeg::decode_shown(&bytes, fit, Some(self.orientation))
        {
            return Ok(image);
        }
        let stored = thumbnail::decode_stored(path, cancellable)?;
        let edited = self.edits.apply_geometry(RgbImage {
            width: stored.width,
            height: stored.height,
            pixels: stored.pixels,
        });
        if cancellable.is_cancelled() {
            return Err(ThumbnailError::Cancelled);
        }
        let image = Thumbnail {
            width: edited.width,
            height: edited.height,
            pixels: edited.pixels,
        };
        let mut image = rgb(shown(image, self.orientation, fit));
        self.edits.apply_adjustments(&mut image);
        Ok(Thumbnail {
            width: image.width,
            height: image.height,
            pixels: image.pixels,
        })
    }
}

/// A photo open in the editor: its stored pixels, decoded once, from
/// which each change is rendered again, at the size of the screen, while
/// the change is being made.
pub struct EditingPhoto {
    stored: Thumbnail,
    orientation: Orientation,
}

impl EditingPhoto {
    /// The photo at `path`, to be shown in `orientation`.
    pub fn open(
        path: &Path,
        orientation: Orientation,
        cancellable: &gio::Cancellable,
    ) -> Result<Self, ThumbnailError> {
        Ok(Self {
            stored: thumbnail::decode_stored(path, cancellable)?,
            orientation,
        })
    }

    /// The photo without any edit, in its orientation, its long edge at
    /// most `long_edge`.
    pub fn original(&self, long_edge: u32) -> Thumbnail {
        let fit = Fit::LongEdge(long_edge);
        let (width, height) =
            fitted_size(self.stored.width, self.stored.height, self.orientation, fit);
        let image = if (width, height) == (self.stored.width, self.stored.height) {
            self.stored.clone()
        } else {
            thumbnail::downscale(&self.stored, width, height)
        };
        jpeg::orient(image, self.orientation)
    }

    /// The size of the photo's stored pixels.
    pub fn stored_size(&self) -> (u32, u32) {
        (self.stored.width, self.stored.height)
    }

    /// The orientation the photo is shown in.
    pub fn orientation(&self) -> Orientation {
        self.orientation
    }

    /// The stored pixels with the red-eye of `edits` made, scaled so that
    /// the photo shown is at most `long_edge` long, not turned: what
    /// [`Self::straightened`] turns, as the angle is set.
    pub fn scaled(&self, edits: &Edits, long_edge: u32) -> RgbImage {
        let red_eyes = Edits {
            red_eyes: edits.red_eyes.clone(),
            ..Edits::default()
        };
        let (width, height) = fitted_size(
            self.stored.width,
            self.stored.height,
            self.orientation,
            Fit::LongEdge(long_edge),
        );
        let image = if red_eyes.is_empty() {
            thumbnail::downscale(&self.stored, width, height)
        } else {
            let image = red_eyes.apply_geometry(rgb(self.stored.clone()));
            thumbnail::downscale(
                &Thumbnail {
                    width: image.width,
                    height: image.height,
                    pixels: image.pixels,
                },
                width,
                height,
            )
        };
        rgb(image)
    }

    /// `scaled` ([`Self::scaled`]) straightened by `degrees`, uncropped,
    /// and turned as the photo is shown.
    pub fn straightened(&self, scaled: &RgbImage, degrees: f64) -> RgbImage {
        let straightened = Edits {
            straighten_degrees: Some(degrees),
            ..Edits::default()
        }
        .apply_geometry(scaled.clone());
        let image = Thumbnail {
            width: straightened.width,
            height: straightened.height,
            pixels: straightened.pixels,
        };
        rgb(jpeg::orient(image, self.orientation))
    }

    /// The photo with the red-eye, straightening and crop of `edits`, in
    /// its orientation, its long edge at most `long_edge`: the picture the
    /// colour adjustments are then made on ([`Edits::apply_adjustments`]).
    pub fn geometry(&self, edits: &Edits, long_edge: u32) -> RgbImage {
        let edited = edits.apply_geometry(RgbImage {
            width: self.stored.width,
            height: self.stored.height,
            pixels: self.stored.pixels.clone(),
        });
        let image = Thumbnail {
            width: edited.width,
            height: edited.height,
            pixels: edited.pixels,
        };
        rgb(shown(
            image,
            self.orientation,
            Some(Fit::LongEdge(long_edge)),
        ))
    }
}

/// The size `width` × `height` stored pixels are scaled to so that, once
/// shown in `orientation`, they fit as `fit` says.
fn fitted_size(width: u32, height: u32, orientation: Orientation, fit: Fit) -> (u32, u32) {
    if orientation.swaps_dimensions() {
        let (width, height) = fit.size(height, width);
        (height, width)
    } else {
        fit.size(width, height)
    }
}

/// `image`, stored pixels, scaled as `fit` says when given, then shown in
/// `orientation`: scaled first, to turn the smaller picture.
fn shown(image: Thumbnail, orientation: Orientation, fit: Option<Fit>) -> Thumbnail {
    let image = match fit {
        Some(fit) => {
            let (width, height) = fitted_size(image.width, image.height, orientation, fit);
            if (width, height) == (image.width, image.height) {
                image
            } else {
                thumbnail::downscale(&image, width, height)
            }
        }
        None => image,
    };
    jpeg::orient(image, orientation)
}

fn rgb(image: Thumbnail) -> RgbImage {
    RgbImage {
        width: image.width,
        height: image.height,
        pixels: image.pixels,
    }
}

/// A box as fractions of a picture's width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fractions {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Moves boxes between the photo as its file shows it (where faces are
/// found and stored) and the photo as Shotwell's edits show it.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceFrames {
    edited: Edited,
    /// The stored pixels' size.
    width: u32,
    height: u32,
    file_orientation: Orientation,
}

impl FaceFrames {
    /// `face`, found in the photo as its file shows it, in the edited
    /// picture: the box around its corners once moved, kept inside the
    /// picture. `None` when the crop leaves it out.
    pub fn to_edited(&self, face: Fractions) -> Option<Fractions> {
        let (width, height) = (self.width, self.height);
        let file = upright_size(self.file_orientation, width, height);
        let (crop_width, crop_height) = self.edited.edits.geometry_size(width, height);
        let edited = self.edited.displayed_size(width, height);
        map_box(face, file, edited, |point| {
            let stored = to_stored(self.file_orientation, width, height, point);
            let cropped = self.edited.edits.point_to_geometry(width, height, stored);
            to_upright(self.edited.orientation, crop_width, crop_height, cropped)
        })
    }

    /// `face`, drawn on the edited picture, in the photo as its file shows
    /// it, where faces are stored.
    pub fn to_original(&self, face: Fractions) -> Option<Fractions> {
        let (width, height) = (self.width, self.height);
        let file = upright_size(self.file_orientation, width, height);
        let (crop_width, crop_height) = self.edited.edits.geometry_size(width, height);
        let edited = self.edited.displayed_size(width, height);
        map_box(face, edited, file, |point| {
            let cropped = to_stored(self.edited.orientation, crop_width, crop_height, point);
            let stored = self
                .edited
                .edits
                .point_from_geometry(width, height, cropped);
            to_upright(self.file_orientation, width, height, stored)
        })
    }
}

/// The box around `face`'s corners moved by `map`, from a picture `from`
/// large to one `to` large, kept inside it; `None` if nothing is left.
fn map_box(
    face: Fractions,
    from: (u32, u32),
    to: (u32, u32),
    map: impl Fn((f64, f64)) -> (f64, f64),
) -> Option<Fractions> {
    let (from_width, from_height) = (f64::from(from.0), f64::from(from.1));
    let (to_width, to_height) = (f64::from(to.0), f64::from(to.1));
    let (left, top) = (f64::from(face.x), f64::from(face.y));
    let (right, bottom) = (left + f64::from(face.width), top + f64::from(face.height));
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)]
        .map(|(x, y)| map((x * from_width, y * from_height)));
    let fold = |pick: fn(&(f64, f64)) -> f64, extent: f64, min: bool| {
        let values = corners.iter().map(pick);
        let value = if min {
            values.fold(f64::INFINITY, f64::min)
        } else {
            values.fold(f64::NEG_INFINITY, f64::max)
        };
        (value / extent).clamp(0.0, 1.0)
    };
    let (x0, x1) = (
        fold(|p| p.0, to_width, true),
        fold(|p| p.0, to_width, false),
    );
    let (y0, y1) = (
        fold(|p| p.1, to_height, true),
        fold(|p| p.1, to_height, false),
    );
    (x1 > x0 && y1 > y0).then_some(Fractions {
        x: x0 as f32,
        y: y0 as f32,
        width: (x1 - x0) as f32,
        height: (y1 - y0) as f32,
    })
}

/// The size of `width` × `height` stored pixels once upright.
fn upright_size(orientation: Orientation, width: u32, height: u32) -> (u32, u32) {
    if orientation.swaps_dimensions() {
        (height, width)
    } else {
        (width, height)
    }
}

/// The point of `width` × `height` stored pixels that `orientation` shows
/// at (`x`, `y`), in coordinates whose unit is a pixel's side: the
/// mapping the JPEG reader's `orient` copies pixels by.
pub fn to_stored(
    orientation: Orientation,
    width: u32,
    height: u32,
    (x, y): (f64, f64),
) -> (f64, f64) {
    let (width, height) = (f64::from(width), f64::from(height));
    match orientation {
        Orientation::Normal => (x, y),
        Orientation::FlipHorizontal => (width - x, y),
        Orientation::Rotate180 => (width - x, height - y),
        Orientation::FlipVertical => (x, height - y),
        Orientation::Transpose => (y, x),
        Orientation::Rotate90 => (y, height - x),
        Orientation::Transverse => (width - y, height - x),
        Orientation::Rotate270 => (width - y, x),
    }
}

/// [`to_stored`], backwards: where `orientation` shows the stored point.
pub fn to_upright(
    orientation: Orientation,
    width: u32,
    height: u32,
    (x, y): (f64, f64),
) -> (f64, f64) {
    let (width, height) = (f64::from(width), f64::from(height));
    match orientation {
        Orientation::Normal => (x, y),
        Orientation::FlipHorizontal => (width - x, y),
        Orientation::Rotate180 => (width - x, height - y),
        Orientation::FlipVertical => (x, height - y),
        Orientation::Transpose => (y, x),
        Orientation::Rotate90 => (height - y, x),
        Orientation::Transverse => (height - y, width - x),
        Orientation::Rotate270 => (y, width - x),
    }
}

#[cfg(test)]
mod tests;
