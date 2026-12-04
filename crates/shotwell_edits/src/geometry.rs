// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright 2016 Software Freedom Conservancy Inc.
// Copyright (C) 2026 AnnoyingTechnology (Rust port)
//
// Ported from Shotwell 0.32.15 (tag shotwell-0.32.15, commit 8d7659a5):
// src/util/image.vala (rotate_arb, compute_arb_rotated_size,
// degrees_to_radians), src/Photo.vala (get_pixbuf_with_options' crop,
// do_redeye, red_reduce_pixel) and src/Box.vala (the crop box). Shotwell
// is licensed under the GNU LGPL, version 2.1 or later.

//! The steps Shotwell applies to a photo's stored pixels, before turning
//! them upright: red-eye reduction, straightening, cropping.
//!
//! Straightening keeps Shotwell's geometry exactly: the canvas grows to the
//! rotated picture's bounding box (each side rounded), black around it, the
//! picture turned about the centres both find by integer halving, with
//! Cairo's conventions (pixel centres at half-integers, a positive angle
//! turning clockwise on screen). Shotwell has Cairo sample with its `BEST`
//! filter; this samples bilinearly, which can differ by a few levels along
//! sharp edges.

use std::f64::consts::{FRAC_PI_2, PI};

use crate::RgbImage;

/// The crop box Shotwell stores: inclusive pixel bounds in the frame of
/// the stored pixels once straightened. Made as Shotwell's `Box` makes it:
/// `left` and `top` at least 0, `right` past `left` and `bottom` past
/// `top`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CropBox {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CropBox {
    /// `Box(left, top, right, bottom)`.
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        let left = left.max(0);
        let top = top.max(0);
        Self {
            left,
            top,
            // Saturating: Shotwell's `int` would wrap on a hostile value.
            right: if right <= left {
                left.saturating_add(1)
            } else {
                right
            },
            bottom: if bottom <= top {
                top.saturating_add(1)
            } else {
                bottom
            },
        }
    }

    /// The region `get_pixbuf_with_options` cuts from a `width` × `height`
    /// picture: left, top, width and height, the box kept inside the
    /// picture and at least 2 × 2. `None` for a picture too small for that,
    /// which Shotwell cannot crop either.
    pub(crate) fn region(&self, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
        let (width, height) = (i64::from(width), i64::from(height));
        let left = clamp(i64::from(self.left), 0, width - 2);
        let top = clamp(i64::from(self.top), 0, height - 2);
        let right = clamp(i64::from(self.right), left + 1, width - 1);
        let bottom = clamp(i64::from(self.bottom), top + 1, height - 1);
        (left >= 0 && top >= 0 && right > left && bottom > top).then(|| {
            (
                left as u32,
                top as u32,
                (right - left + 1) as u32,
                (bottom - top + 1) as u32,
            )
        })
    }
}

/// GLib's `CLAMP`, which Vala's `int.clamp` is; unlike Rust's, it accepts
/// `low > high` (and then gives `high`).
fn clamp(x: i64, low: i64, high: i64) -> i64 {
    if x > high {
        high
    } else if x < low {
        low
    } else {
        x
    }
}

/// One red-eye correction: a disc in the stored pixels' frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RedEye {
    pub center_x: i32,
    pub center_y: i32,
    /// At least 1.
    pub radius: i32,
}

/// `red_reduce_pixel`: the red channel becomes the mean of green and blue.
fn reduce_red(image: &mut RgbImage, x: i64, y: i64) {
    if x < 0 || y < 0 || x >= i64::from(image.width) || y >= i64::from(image.height) {
        return;
    }
    let at = (y as usize * image.width as usize + x as usize) * 3;
    let (green, blue) = (
        u16::from(image.pixels[at + 1]),
        u16::from(image.pixels[at + 2]),
    );
    image.pixels[at] = ((green + blue) / 2) as u8;
}

/// `do_redeye`, with its quirks: the disc's top half is walked from its
/// first row inside the picture but with the insets of the disc's own
/// first row, and its centre row twice (harmless: the change is
/// idempotent).
pub(crate) fn reduce_red_eye(image: &mut RgbImage, eye: &RedEye) {
    let radius = i64::from(eye.radius);
    let r = f64::from(eye.radius);
    let mut insets = Vec::with_capacity(eye.radius as usize + 1);
    // Shotwell counts a double down from the radius by 1 to 0: exactly
    // the integers.
    for y in (0..=eye.radius).rev() {
        let theta = (f64::from(y) / r).asin();
        let x = ((r * theta.cos()) + 0.5) as i64;
        insets.push(radius - x);
    }
    let (center_x, center_y) = (i64::from(eye.center_x), i64::from(eye.center_y));
    let (width, height) = (i64::from(image.width), i64::from(image.height));
    let (x_min_bound, x_max_bound) = (center_x - radius, center_x + radius);
    let row = |image: &mut RgbImage, y: i64, inset: i64| {
        let x_min = (x_min_bound + inset).max(0);
        let x_max = (x_max_bound - inset).min(width - 1);
        for x in x_min..=x_max {
            reduce_red(image, x, y);
        }
    };

    let y_min = (center_y - radius).max(0);
    let y_max = center_y.min(height - 1);
    for (index, y) in (y_min..=y_max).enumerate() {
        row(image, y, insets[index]);
    }
    for (index, y) in (center_y..=center_y + radius).enumerate() {
        row(image, y, insets[insets.len() - 1 - index]);
    }
}

fn degrees_to_radians(degrees: f64) -> f64 {
    degrees * (PI / 180.0)
}

/// Whether Shotwell can straighten by `degrees`: `compute_arb_rotated_size`
/// asserts a quarter turn at most.
pub(crate) fn is_straightenable(degrees: f64) -> bool {
    degrees.is_finite() && degrees_to_radians(degrees).abs() <= FRAC_PI_2
}

/// `compute_arb_rotated_size`, rounded as `rotate_arb` rounds it: the
/// bounding box of a `width` × `height` picture turned by `degrees`.
pub(crate) fn straightened_size(width: u32, height: u32, degrees: f64) -> (u32, u32) {
    if degrees == 0.0 {
        return (width, height);
    }
    let angle = degrees_to_radians(degrees).abs();
    let (width, height) = (f64::from(width), f64::from(height));
    let (sin, cos) = angle.sin_cos();
    (
        (width * cos + height * sin).round() as u32,
        (height * cos + width * sin).round() as u32,
    )
}

/// `rotate_arb`: the picture turned by `degrees` on a black canvas sized
/// by [`straightened_size`].
pub(crate) fn straighten(image: &RgbImage, degrees: f64) -> RgbImage {
    if degrees == 0.0 {
        return image.clone();
    }
    let (out_width, out_height) = straightened_size(image.width, image.height, degrees);
    let mut pixels = vec![0; out_width as usize * out_height as usize * 3];
    // Cairo's user-to-device matrix: translate(out / 2), rotate(angle),
    // translate(-in / 2), halves in integer division. Each device pixel's
    // centre maps back through its inverse onto the source.
    let (sin, cos) = degrees_to_radians(degrees).sin_cos();
    let out_centre = (f64::from(out_width / 2), f64::from(out_height / 2));
    let in_centre = (f64::from(image.width / 2), f64::from(image.height / 2));
    crate::for_each_band(&mut pixels, out_width as usize * 3, |first_row, rows| {
        for (offset, row) in rows.chunks_exact_mut(out_width as usize * 3).enumerate() {
            let dy = (first_row + offset) as f64 + 0.5 - out_centre.1;
            for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
                let dx = x as f64 + 0.5 - out_centre.0;
                let source_x = dx * cos + dy * sin + in_centre.0;
                let source_y = -dx * sin + dy * cos + in_centre.1;
                sample(image, source_x - 0.5, source_y - 0.5, pixel);
            }
        }
    });
    RgbImage {
        width: out_width,
        height: out_height,
        pixels,
    }
}

/// The centres [`straighten`] turns about: each picture's, by integer
/// halving, as `rotate_arb` finds them.
fn centres(width: u32, height: u32, degrees: f64) -> ((f64, f64), (f64, f64)) {
    let (out_width, out_height) = straightened_size(width, height, degrees);
    (
        (f64::from(width / 2), f64::from(height / 2)),
        (f64::from(out_width / 2), f64::from(out_height / 2)),
    )
}

/// Where the point (`x`, `y`) of a `width` × `height` picture, in
/// coordinates whose unit is a pixel's side, lies once [`straighten`]ed by
/// `degrees`: Cairo's user-to-device matrix, forward.
pub(crate) fn straightened_point(
    width: u32,
    height: u32,
    degrees: f64,
    (x, y): (f64, f64),
) -> (f64, f64) {
    if degrees == 0.0 {
        return (x, y);
    }
    let (in_centre, out_centre) = centres(width, height, degrees);
    let (sin, cos) = degrees_to_radians(degrees).sin_cos();
    let (dx, dy) = (x - in_centre.0, y - in_centre.1);
    (
        dx * cos - dy * sin + out_centre.0,
        dx * sin + dy * cos + out_centre.1,
    )
}

/// [`straightened_point`], backwards: the point of the picture before.
pub(crate) fn unstraightened_point(
    width: u32,
    height: u32,
    degrees: f64,
    (x, y): (f64, f64),
) -> (f64, f64) {
    if degrees == 0.0 {
        return (x, y);
    }
    let (in_centre, out_centre) = centres(width, height, degrees);
    let (sin, cos) = degrees_to_radians(degrees).sin_cos();
    let (dx, dy) = (x - out_centre.0, y - out_centre.1);
    (
        dx * cos + dy * sin + in_centre.0,
        -dx * sin + dy * cos + in_centre.1,
    )
}

/// Bilinear sample at (`x`, `y`) in pixel-index space; outside the
/// picture is black, as Cairo's transparent surround painted over
/// Shotwell's black canvas is.
fn sample(image: &RgbImage, x: f64, y: f64, out: &mut [u8]) {
    let (width, height) = (i64::from(image.width), i64::from(image.height));
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    if x0 < -1 || y0 < -1 || x0 >= width || y0 >= height {
        return;
    }
    let mut sum = [0.0_f64; 3];
    for (dy, wy) in [(0, 1.0 - fy), (1, fy)] {
        let sy = y0 + dy;
        if sy < 0 || sy >= height || wy == 0.0 {
            continue;
        }
        for (dx, wx) in [(0, 1.0 - fx), (1, fx)] {
            let sx = x0 + dx;
            if sx < 0 || sx >= width || wx == 0.0 {
                continue;
            }
            let at = (sy as usize * image.width as usize + sx as usize) * 3;
            let weight = wx * wy;
            for (channel, value) in sum.iter_mut().enumerate() {
                *value += weight * f64::from(image.pixels[at + channel]);
            }
        }
    }
    for (channel, value) in out.iter_mut().zip(sum) {
        *channel = value.round().clamp(0.0, 255.0) as u8;
    }
}

/// `Gdk.Pixbuf.subpixbuf` of [`CropBox::region`], copied; the picture as
/// it is when too small to crop.
pub(crate) fn crop(image: RgbImage, crop: &CropBox) -> RgbImage {
    let Some((left, top, width, height)) = crop.region(image.width, image.height) else {
        return image;
    };
    let row_bytes = width as usize * 3;
    let mut pixels = Vec::with_capacity(row_bytes * height as usize);
    for y in top..top + height {
        let at = (y as usize * image.width as usize + left as usize) * 3;
        pixels.extend_from_slice(&image.pixels[at..at + row_bytes]);
    }
    RgbImage {
        width,
        height,
        pixels,
    }
}

#[cfg(test)]
mod tests;
