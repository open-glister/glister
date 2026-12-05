// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! In-process decoding of JPEG originals, the one exception to "untrusted
//! originals decode in a glycin sandbox".
//!
//! # Why
//!
//! JPEG is most of a photo library, and glycin dominates a first import:
//! the loader decodes the full frame, ships it through shared memory, and
//! this process then orients and colour-converts all of it; the loader
//! processes also scale poorly across renderers. A thumbnail needs a 448 px
//! short edge, and JPEG can decode straight to 1/2 or 1/4 of its size by
//! running a reduced inverse DCT, which skips most of the work.
//!
//! Measured on the synthetic library (16-core laptop, cold cache): 28
//! thumbnails/s through glycin at 8 renderers, 343/s with this path.
//! Full-size decodes stay with glycin: without SIMD, this decoder is
//! slower than glycin's at full size (100–180 ms against 60–140 ms on
//! 10–21 MP photos), so it only pays when it can scale.
//!
//! # Why this is acceptable for untrusted input
//!
//! The decoder is `jpeg-decoder` built with `platform_independent`, which
//! makes the crate `#![forbid(unsafe_code)]`: a malformed file can make it
//! fail or panic, not corrupt memory. A panic is caught here and the file
//! goes to glycin like any file this path declines. Colour conversion uses
//! `moxcms` and orientation `kamadak-exif`, which already parse the same
//! untrusted ICC profiles and EXIF blocks in this process (glycin converts
//! colours on the caller's side, and the metadata reader reads EXIF).
//!
//! # What it handles
//!
//! Baseline and progressive 8-bit YCbCr or RGB JPEGs, which is what cameras
//! and phones write. Anything else (CMYK, greyscale, 12-bit, lossless,
//! arithmetic coding, oversized or broken files) returns `None` and is left
//! to glycin, which is also the reference: the output matches glycin's
//! within a tested tolerance, with the same ICC to sRGB conversion
//! (`moxcms`, default options, as `glycin-core`) and the same EXIF
//! orientation.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use jpeg_decoder::{CodingProcess, Decoder, PixelFormat};

use crate::metadata::{self, Orientation};
use crate::thumbnail::{Fit, Thumbnail, resample};

/// Larger frames go to glycin. 2^27 pixels (134 MP) is beyond any camera
/// and keeps one decode here under 1 GB: a progressive JPEG holds all its
/// DCT coefficients, 6 bytes per pixel at worst (4:4:4).
const MAX_PIXELS: u64 = 1 << 27;
/// Larger files go to glycin, so a JPEG with a huge trailing payload is
/// never read whole into memory. Camera JPEGs, Motion Photos included, stay
/// well under it.
pub(crate) const MAX_BYTES: u64 = 64 << 20;

/// Whether `bytes` start like a JPEG file (SOI then a marker).
pub(crate) fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// Decodes a JPEG, converted to sRGB, oriented for display and resampled as
/// `fit` says: the size is computed from the original's, as for a glycin
/// frame. Decodes at the smallest DCT scale (1/4, 1/2 or full) that covers
/// it. `None` when this path declines the file.
pub(crate) fn decode(bytes: &[u8], fit: Fit) -> Option<Thumbnail> {
    decode_shown(bytes, fit, None)
}

/// [`decode`], the picture shown in the orientation `shown` when given
/// (a photo rotated in the library), else in its file's own.
pub(crate) fn decode_shown(
    bytes: &[u8],
    fit: Fit,
    shown: Option<Orientation>,
) -> Option<Thumbnail> {
    if !is_jpeg(bytes) {
        return None;
    }
    // A panic only unwinds out of the decoder's own state, dropped here.
    catch_unwind(AssertUnwindSafe(|| decode_unchecked(bytes, fit, shown)))
        .ok()
        .flatten()
}

fn decode_unchecked(bytes: &[u8], fit: Fit, shown: Option<Orientation>) -> Option<Thumbnail> {
    let mut decoder = Decoder::new(Cursor::new(bytes));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    // Lossless JPEGs also report RGB24, but jpeg-decoder does not scale
    // them: a scaled decode would keep only the start of the image.
    if info.pixel_format != PixelFormat::RGB24
        || info.coding_process == CodingProcess::Lossless
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        return None;
    }
    let (target_width, target_height) = fit.size(width, height);
    // The decoder picks the smallest scale reaching the target on either
    // side; both sides share the original's aspect ratio. It never picks
    // 1/8: jpeg-decoder 0.3.2 truncates the DC term there instead of
    // rounding it, which shifts colours by about one level (red and blue
    // down). Its 1/4 and 1/2 scales round.
    let past_eighth = |side: u32| side.div_ceil(8) + 1;
    decoder
        .scale(
            target_width.max(past_eighth(width)) as u16,
            target_height.max(past_eighth(height)) as u16,
        )
        .ok()?;
    let mut pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    if pixels.len() != width as usize * height as usize * 3 {
        return None;
    }
    // Glycin's order: colours first, on the decoded pixels.
    if let Some(profile) = decoder.icc_profile() {
        to_srgb(&profile, &mut pixels);
    }
    let image = resample(&pixels, width, height, target_width, target_height);
    let orientation = shown.unwrap_or_else(|| {
        decoder.exif_data().map_or(Orientation::Normal, |tiff| {
            metadata::exif_orientation(tiff.to_vec())
        })
    });
    Some(orient(image, orientation))
}

/// Converts RGB8 pixels from their embedded ICC profile to sRGB, as
/// `glycin-core` does (`icc::transformation`). A profile that cannot be
/// parsed or applied leaves the pixels as they are; glycin also only logs
/// that.
fn to_srgb(profile: &[u8], pixels: &mut [u8]) {
    let Ok(source) = moxcms::ColorProfile::new_from_slice(profile) else {
        return;
    };
    let Ok(transform) = source.create_in_place_transform_8bit(
        moxcms::Layout::Rgb,
        &moxcms::ColorProfile::new_srgb(),
        moxcms::TransformOptions::default(),
    ) else {
        return;
    };
    let _ = transform.transform(pixels);
}

/// Applies an EXIF orientation: the stored pixels become the displayed ones.
pub(crate) fn orient(image: Thumbnail, orientation: Orientation) -> Thumbnail {
    if orientation == Orientation::Normal {
        return image;
    }
    let (width, height) = (image.width as usize, image.height as usize);
    let (out_width, out_height) = if orientation.swaps_dimensions() {
        (height, width)
    } else {
        (width, height)
    };
    // Displayed (x, y) shows stored (source_x, source_y).
    let source = |x: usize, y: usize| match orientation {
        Orientation::Normal => (x, y),
        Orientation::FlipHorizontal => (width - 1 - x, y),
        Orientation::Rotate180 => (width - 1 - x, height - 1 - y),
        Orientation::FlipVertical => (x, height - 1 - y),
        Orientation::Transpose => (y, x),
        Orientation::Rotate90 => (y, height - 1 - x),
        Orientation::Transverse => (width - 1 - y, height - 1 - x),
        Orientation::Rotate270 => (width - 1 - y, x),
    };
    let mut pixels = Vec::with_capacity(image.pixels.len());
    for y in 0..out_height {
        for x in 0..out_width {
            let (source_x, source_y) = source(x, y);
            let at = (source_y * width + source_x) * 3;
            pixels.extend_from_slice(&image.pixels[at..at + 3]);
        }
    }
    Thumbnail {
        width: out_width as u32,
        height: out_height as u32,
        pixels,
    }
}

#[cfg(test)]
mod tests;
