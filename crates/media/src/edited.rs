// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Photos shown with the edits Shotwell stores for them (#29): red-eye,
//! straightening, crop and colour adjustments, rendered by
//! `glister_shotwell_edits` (a port of Shotwell's own code) each time the
//! photo is decoded. The original is never written.
//!
//! The steps follow Shotwell's `Photo.get_pixbuf_with_options`: the stored
//! pixels, decoded at full size without their orientation; the red-eye,
//! straightening and crop; the orientation Shotwell shows the photo in;
//! the scaling; the colour adjustments, last. Shotwell scales bilinearly,
//! this with Lanczos 3, as every other picture here. The scaling is done
//! before the orientation, which only moves whole pixels and so gives the
//! same picture, to turn a thumbnail rather than the full-size picture.
//!
//! Edited photos are decoded in glycin's sandbox, never through the
//! in-process JPEG fast path, which can only decode them upright.

use std::path::Path;

use gio::prelude::CancellableExt;
use glister_shotwell_edits::{Edits, RgbImage};

use crate::jpeg;
use crate::metadata::Orientation;
use crate::thumbnail::{self, Fit, Picture, PictureFormat, Thumbnail, ThumbnailError};

/// A photo's Shotwell edits, with the orientation Shotwell shows it in.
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

    /// Identifies what is rendered: another digest means another picture.
    pub(crate) fn digest(&self) -> u64 {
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
        let stored = thumbnail::decode_stored(path, cancellable)?;
        let edited = self.edits.apply_geometry(RgbImage {
            width: stored.width,
            height: stored.height,
            pixels: stored.pixels,
        });
        if cancellable.is_cancelled() {
            return Err(ThumbnailError::Cancelled);
        }
        let mut image = Thumbnail {
            width: edited.width,
            height: edited.height,
            pixels: edited.pixels,
        };
        if let Some(fit) = fit {
            let swaps = self.orientation.swaps_dimensions();
            let (width, height) = if swaps {
                fit.size(image.height, image.width)
            } else {
                fit.size(image.width, image.height)
            };
            let (width, height) = if swaps {
                (height, width)
            } else {
                (width, height)
            };
            if (width, height) != (image.width, image.height) {
                image = thumbnail::downscale(&image, width, height);
            }
        }
        let image = jpeg::orient(image, self.orientation);
        let mut image = RgbImage {
            width: image.width,
            height: image.height,
            pixels: image.pixels,
        };
        self.edits.apply_adjustments(&mut image);
        Ok(Thumbnail {
            width: image.width,
            height: image.height,
            pixels: image.pixels,
        })
    }
}
