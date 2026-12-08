// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The geometry of a photo's edits: the red-eye fixes, the straightening
//! and the crop.
//!
//! Straightening turns the stored pixels clockwise about their centre,
//! onto a canvas just large enough to hold them all turned: its corners,
//! where the photo is not, are black, and the crop that goes with a
//! straightening leaves them out. Points are in coordinates whose unit is
//! a pixel's side, the first pixel's centre at (0.5, 0.5).

use crate::{RgbImage, threads::for_each_band};

/// The widest straightening, in degrees either way.
pub const MAX_STRAIGHTEN: f64 = 15.0;

/// A crop: the first and last columns and rows kept, in the pixels of
/// the straightened canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropBox {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CropBox {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The part of a `width` × `height` canvas the box keeps, as `(left,
    /// top, width, height)`: the box inside the canvas. `None` when
    /// nothing is left.
    pub fn region(&self, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
        let side = |first: i32, last: i32, extent: u32| {
            let first = i64::from(first).max(0);
            let end = (i64::from(last) + 1).min(i64::from(extent));
            (end > first).then(|| (first as u32, (end - first) as u32))
        };
        let (left, width) = side(self.left, self.right, width)?;
        let (top, height) = side(self.top, self.bottom, height)?;
        Some((left, top, width, height))
    }
}

/// A red-eye fix: a disc of the stored pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RedEye {
    pub center_x: i32,
    pub center_y: i32,
    /// In pixels, at least 1.
    pub radius: i32,
}

/// Takes the red out of the pupil under `eye`: in its disc, a pixel much
/// redder than it is green and blue gets the red of a neutral one.
pub(crate) fn fix_red_eye(image: &mut RgbImage, eye: &RedEye) {
    let radius = i64::from(eye.radius.max(1));
    let (center_x, center_y) = (i64::from(eye.center_x), i64::from(eye.center_y));
    let (width, height) = (i64::from(image.width), i64::from(image.height));
    for y in (center_y - radius).max(0)..(center_y + radius + 1).min(height) {
        for x in (center_x - radius).max(0)..(center_x + radius + 1).min(width) {
            let (dx, dy) = (x - center_x, y - center_y);
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let at = ((y * width + x) * 3) as usize;
            let [red, green, blue] = [0, 1, 2].map(|channel| u16::from(image.pixels[at + channel]));
            let neutral = (green + blue) / 2;
            if red > 60 && red * 2 > neutral * 3 {
                image.pixels[at] = neutral as u8;
            }
        }
    }
}

fn sin_cos(degrees: f64) -> (f64, f64) {
    degrees.to_radians().sin_cos()
}

/// The canvas holding `width` × `height` pixels turned by `degrees`.
pub(crate) fn canvas(width: u32, height: u32, degrees: f64) -> (u32, u32) {
    let (sin, cos) = sin_cos(degrees.abs());
    let (width, height) = (f64::from(width), f64::from(height));
    (
        (width * cos + height * sin).round() as u32,
        (width * sin + height * cos).round() as u32,
    )
}

/// `point` turned by `degrees` clockwise about the centre `from`, to
/// about the centre `to`.
fn turn(degrees: f64, from: (f64, f64), to: (f64, f64), (x, y): (f64, f64)) -> (f64, f64) {
    let (sin, cos) = sin_cos(degrees);
    let (dx, dy) = (x - from.0, y - from.1);
    (to.0 + dx * cos - dy * sin, to.1 + dx * sin + dy * cos)
}

fn centre((width, height): (u32, u32)) -> (f64, f64) {
    (f64::from(width) / 2.0, f64::from(height) / 2.0)
}

/// Where the canvas shows `point` of `width` × `height` stored pixels
/// straightened by `degrees`.
pub(crate) fn to_canvas(width: u32, height: u32, degrees: f64, point: (f64, f64)) -> (f64, f64) {
    turn(
        degrees,
        centre((width, height)),
        centre(canvas(width, height, degrees)),
        point,
    )
}

/// [`to_canvas`], backwards.
pub(crate) fn from_canvas(width: u32, height: u32, degrees: f64, point: (f64, f64)) -> (f64, f64) {
    turn(
        -degrees,
        centre(canvas(width, height, degrees)),
        centre((width, height)),
        point,
    )
}

/// The part `kept` (`left, top, width, height`) of `image`.
pub(crate) fn crop(image: &RgbImage, (left, top, width, height): (u32, u32, u32, u32)) -> RgbImage {
    let row = image.width as usize * 3;
    let (start, length) = (left as usize * 3, width as usize * 3);
    let mut pixels = Vec::with_capacity(length * height as usize);
    for y in top as usize..(top + height) as usize {
        pixels.extend_from_slice(&image.pixels[y * row + start..][..length]);
    }
    RgbImage {
        width,
        height,
        pixels,
    }
}

/// The part `kept` (`left, top, width, height`) of the canvas `image` is
/// straightened onto by `degrees`: each pixel is read back from the
/// stored ones, between the four nearest (bilinear), black outside them.
pub(crate) fn straighten(
    image: &RgbImage,
    degrees: f64,
    (left, top, width, height): (u32, u32, u32, u32),
) -> RgbImage {
    let mut pixels = vec![0; width as usize * height as usize * 3];
    let (sin, cos) = sin_cos(degrees);
    let (source_width, source_height) = (f64::from(image.width), f64::from(image.height));
    let (last_x, last_y) = (
        image.width.saturating_sub(1) as usize,
        image.height.saturating_sub(1) as usize,
    );
    let source_row = image.width as usize * 3;
    for_each_band(&mut pixels, width as usize * 3, |band, first_row| {
        for (row, out) in band.chunks_exact_mut(width as usize * 3).enumerate() {
            let y = f64::from(top) + (first_row + row) as f64 + 0.5;
            // The row's first pixel in the stored ones; each next pixel
            // is one step along the turned row.
            let (start_x, start_y) = from_canvas(
                image.width,
                image.height,
                degrees,
                (f64::from(left) + 0.5, y),
            );
            for (column, pixel) in out.chunks_exact_mut(3).enumerate() {
                let (x, y) = (start_x + column as f64 * cos, start_y - column as f64 * sin);
                if x < 0.0 || y < 0.0 || x >= source_width || y >= source_height {
                    continue;
                }
                let (x, y) = (
                    (x - 0.5).clamp(0.0, last_x as f64),
                    (y - 0.5).clamp(0.0, last_y as f64),
                );
                let (x0, y0) = (x as usize, y as usize);
                let (x1, y1) = ((x0 + 1).min(last_x), (y0 + 1).min(last_y));
                let (across, down) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
                let (above, below) = (
                    &image.pixels[y0 * source_row..][..source_row],
                    &image.pixels[y1 * source_row..][..source_row],
                );
                for channel in 0..3 {
                    let mix = |row: &[u8]| {
                        let (a, b) = (
                            f32::from(row[x0 * 3 + channel]),
                            f32::from(row[x1 * 3 + channel]),
                        );
                        a + (b - a) * across
                    };
                    let (a, b) = (mix(above), mix(below));
                    pixel[channel] = (a + (b - a) * down + 0.5) as u8;
                }
            }
        }
    });
    RgbImage {
        width,
        height,
        pixels,
    }
}
