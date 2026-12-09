// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A picture's perceptual signature, for Duplicates: what stays the same
//! when a picture is resized or recompressed, and changes when what it
//! shows does.
//!
//! # The signature
//!
//! The picture, upright and in sRGB, reduced to its brightness (luma) and
//! averaged over a grid of 16 × 16 cells, each cell weighted by the share
//! of each pixel it covers: 256 bytes. Resizing averages pixels the same
//! way, so a resized copy gives the same cells; averaging also smooths the
//! noise recompression adds. Two pictures are copies when no cell differs
//! by more than [`MAX_CELL_DIFFERENCE`] levels ([`signatures_match`]).
//!
//! A JPEG's is computed from the original, decoded in process at a reduced
//! DCT scale ([`picture_signature`]). Any other picture decodes at full
//! size in glycin's sandbox however small the copy asked (a HEIC costs
//! hundreds of milliseconds), so Duplicates signs it from its cached
//! thumbnail, unedited ([`photo_signature`]), rendering and
//! caching one if needed: 1 level from its original's signature in every
//! test scene, the next frame of a burst still 5 or more away.
//!
//! # Why not a 64-bit hash
//!
//! Measured 2026-12-04 on the synthetic scenes of `tests`, with code since
//! removed: a 64-bit difference hash (dHash, the sign of the difference between
//! neighbouring cells of a 9 × 8 grid) keeps one bit per pair of cells,
//! however small their difference: over a flat sky or a wall, the bit is
//! noise. Two renders of one synthetic scene that differed only in sensor
//! noise were 9 to 23 bits apart, as far as the next frame of a burst (8 to
//! 27): no distance told them apart. The cells' values keep how different
//! they are, so flat areas weigh nothing.
//!
//! # The threshold
//!
//! On 16 synthetic scenes of 900 × 600 pixels, the largest cell difference
//! from the original was, for copies: resized to 300 or 160 px, 1 level;
//! to 64 px, up to 4; recompressed at JPEG quality 30, up to 2; resized to
//! 160 px and recompressed at quality 30 (a messenger's copy), up to 3. For
//! the next frame of a burst: the subject moved by 1 % of the width, 5 or
//! more; by 2 % with the camera moved by 0.3 %, 8 or more. So
//! [`MAX_CELL_DIFFERENCE`] is 4. A copy recompressed at quality 10 (up to
//! 5) or cropped by 1 % (5 or more) is not sought: a looser threshold would
//! take in bursts. A burst whose subject did not move (a blink) cannot be
//! told from a copy by any signature this coarse; Duplicates leaves the
//! decision to the user.

use std::{fs, io, path::Path};

use crate::{
    ThumbnailCache, jpeg,
    thumbnail::{Fit, Thumbnail, ThumbnailError, decode_original},
};

/// Cells across and down.
pub const SIGNATURE_SIDE: usize = 16;
/// Bytes in a signature: one cell each, row by row.
pub const SIGNATURE_BYTES: usize = SIGNATURE_SIDE * SIGNATURE_SIDE;

/// The brightness of each cell, 0 to 255, row by row.
pub type Signature = [u8; SIGNATURE_BYTES];

/// Two copies of a picture differ by at most this much in any cell.
pub const MAX_CELL_DIFFERENCE: u8 = 4;

/// The short edge a picture is decoded at: 8 pixels per cell. A JPEG
/// decodes at a reduced DCT scale, which rings at hard edges at 1/2 or
/// 1/4; at 64 pixels, a 225 × 150 copy of a picture of flat shapes was 6
/// levels off its original, at 128 one. A camera's photo still decodes
/// at 1/8, as fast.
const DECODE_SHORT_EDGE: u32 = 128;

/// The signature of the picture at `path`.
pub fn picture_signature(
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Signature, ThumbnailError> {
    let image = decode_original(path, cancellable, Some(Fit::ShortEdge(DECODE_SHORT_EDGE)))?;
    Ok(signature_of(&image))
}

/// The signature of the library's photo at `path`, whose thumbnail
/// `thumbnails` caches under `key`: a JPEG's from the original, as
/// [`picture_signature`] gives it; any other picture's from its thumbnail,
/// unedited ([`ThumbnailCache::unedited_picture`]).
pub fn photo_signature(
    thumbnails: &ThumbnailCache,
    key: &str,
    path: &Path,
    cancellable: &gio::Cancellable,
) -> Result<Signature, ThumbnailError> {
    let mut head = [0; 3];
    if io::Read::read_exact(&mut fs::File::open(path)?, &mut head).is_ok() && jpeg::is_jpeg(&head) {
        return picture_signature(path, cancellable);
    }
    let picture = thumbnails.unedited_picture(key, path, cancellable)?;
    Ok(signature_of(&picture))
}

/// Whether two signatures may be of copies of one picture: no cell differs
/// by more than [`MAX_CELL_DIFFERENCE`].
pub fn signatures_match(a: &Signature, b: &Signature) -> bool {
    a.iter()
        .zip(b)
        .all(|(a, b)| a.abs_diff(*b) <= MAX_CELL_DIFFERENCE)
}

/// The signature of decoded pixels, upright and in sRGB.
pub fn signature_of(image: &Thumbnail) -> Signature {
    let (width, height) = (image.width as usize, image.height as usize);
    let luma: Vec<f32> = image
        .pixels
        .chunks_exact(3)
        .map(|pixel| {
            0.299 * f32::from(pixel[0]) + 0.587 * f32::from(pixel[1]) + 0.114 * f32::from(pixel[2])
        })
        .collect();
    // Each row of pixels averaged into the columns of cells, then each
    // column of those into the rows of cells.
    let across = cell_weights(width, SIGNATURE_SIDE);
    let down = cell_weights(height, SIGNATURE_SIDE);
    let rows: Vec<[f32; SIGNATURE_SIDE]> = luma
        .chunks_exact(width)
        .map(|line| {
            let mut cells = [0.0; SIGNATURE_SIDE];
            for (cell, weights) in cells.iter_mut().zip(&across) {
                *cell = weights.iter().map(|&(x, weight)| line[x] * weight).sum();
            }
            cells
        })
        .collect();
    let mut signature = [0; SIGNATURE_BYTES];
    for (cells, weights) in signature.chunks_exact_mut(SIGNATURE_SIDE).zip(&down) {
        let mut sums = [0.0_f32; SIGNATURE_SIDE];
        for &(y, weight) in weights {
            for (sum, value) in sums.iter_mut().zip(&rows[y]) {
                *sum += value * weight;
            }
        }
        for (cell, sum) in cells.iter_mut().zip(sums) {
            *cell = sum.round().clamp(0.0, 255.0) as u8;
        }
    }
    signature
}

/// For each of `cells` equal cells along a side of `pixels` pixels, the
/// pixels it covers and the share of the cell each one takes (summing to
/// 1). A pixel on a boundary counts in both cells, by the part in each.
fn cell_weights(pixels: usize, cells: usize) -> Vec<Vec<(usize, f32)>> {
    let span = pixels as f64 / cells as f64;
    (0..cells)
        .map(|cell| {
            let (start, end) = (cell as f64 * span, (cell + 1) as f64 * span);
            let first = start.floor() as usize;
            let last = (end.ceil() as usize).min(pixels);
            (first..last)
                .map(|pixel| {
                    let covered = end.min(pixel as f64 + 1.0) - start.max(pixel as f64);
                    (pixel, (covered.max(0.0) / span) as f32)
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests;
