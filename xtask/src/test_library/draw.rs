// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Procedural picture content: a gradient, a few shapes, and the item number
//! in large seven-segment digits so a screenshot names its files.

use super::plan::Rng;

/// An RGB8 picture.
pub(super) struct Canvas {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 3],
        }
    }

    fn fill_rect(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, color: [u8; 3]) {
        let clamp = |value: i64, limit: u32| value.clamp(0, i64::from(limit)) as usize;
        let (x0, x1) = (clamp(x0, self.width), clamp(x1, self.width));
        let (y0, y1) = (clamp(y0, self.height), clamp(y1, self.height));
        if x0 >= x1 {
            return;
        }
        let stride = self.width as usize * 3;
        for y in y0..y1 {
            for pixel in self.pixels[y * stride + x0 * 3..y * stride + x1 * 3].chunks_exact_mut(3) {
                pixel.copy_from_slice(&color);
            }
        }
    }

    fn fill_circle(&mut self, cx: i64, cy: i64, radius: i64, color: [u8; 3]) {
        let stride = self.width as usize * 3;
        for y in (cy - radius).max(0)..(cy + radius).min(i64::from(self.height)) {
            let dy = y - cy;
            let half = ((radius * radius - dy * dy) as f64).sqrt() as i64;
            let x0 = (cx - half).max(0) as usize;
            let x1 = (cx + half).min(i64::from(self.width)).max(0) as usize;
            let row = y as usize * stride;
            for pixel in self.pixels[row + x0 * 3..row + x1.max(x0) * 3].chunks_exact_mut(3) {
                pixel.copy_from_slice(&color);
            }
        }
    }

    /// Rotates the picture a quarter turn, clockwise or not, in 64-pixel
    /// tiles so both sides stay in cache.
    pub(super) fn rotated_quarter(&self, clockwise: bool) -> Canvas {
        const TILE: usize = 64;
        let mut out = Canvas::new(self.height, self.width);
        let (width, height) = (self.width as usize, self.height as usize);
        for tile_y in (0..height).step_by(TILE) {
            for tile_x in (0..width).step_by(TILE) {
                for y in tile_y..(tile_y + TILE).min(height) {
                    for x in tile_x..(tile_x + TILE).min(width) {
                        let (target_x, target_y) = if clockwise {
                            (height - 1 - y, x)
                        } else {
                            (y, width - 1 - x)
                        };
                        let source = (y * width + x) * 3;
                        let target = (target_y * height + target_x) * 3;
                        out.pixels[target..target + 3]
                            .copy_from_slice(&self.pixels[source..source + 3]);
                    }
                }
            }
        }
        out
    }

    pub(super) fn rotated_half_turn(mut self) -> Canvas {
        let pixels = self.pixels.as_chunks_mut::<3>().0;
        pixels.reverse();
        self
    }
}

fn hsv(hue: f64, saturation: f64, value: f64) -> [u8; 3] {
    let sector = (hue.rem_euclid(1.0) * 6.0).floor();
    let fraction = hue.rem_euclid(1.0) * 6.0 - sector;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * fraction);
    let t = value * (1.0 - saturation * (1.0 - fraction));
    let (r, g, b) = match sector as u8 {
        0 => (value, t, p),
        1 => (q, value, p),
        2 => (p, value, t),
        3 => (p, q, value),
        4 => (t, p, value),
        _ => (value, p, q),
    };
    [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8]
}

/// Draws one picture, upright. `label` is the large number; `caption` the
/// smaller line under it (digits and dashes only).
pub(super) fn picture(width: u32, height: u32, seed: u64, label: &str, caption: &str) -> Canvas {
    let mut rng = Rng::new(seed);
    let mut canvas = Canvas::new(width, height);

    let hue = rng.unit();
    let from = hsv(hue, 0.55 + 0.3 * rng.unit(), 0.55 + 0.35 * rng.unit());
    let to = hsv(
        hue + 0.25 + 0.5 * rng.unit(),
        0.5 + 0.4 * rng.unit(),
        0.3 + 0.4 * rng.unit(),
    );
    let angle = rng.unit() * std::f64::consts::TAU;
    let (dx, dy) = (angle.cos(), angle.sin());
    let span = f64::from(width) * dx.abs() + f64::from(height) * dy.abs();
    let origin = f64::from(width) * dx.min(0.0) + f64::from(height) * dy.min(0.0);
    // A 1,024-entry colour ramp: per pixel, one index and a 3-byte copy.
    const RAMP: usize = 1024;
    let ramp: Vec<[u8; 3]> = (0..RAMP)
        .map(|index| {
            let t = index as f64 / (RAMP - 1) as f64;
            std::array::from_fn(|channel| {
                (f64::from(from[channel]) + (f64::from(to[channel]) - f64::from(from[channel])) * t)
                    as u8
            })
        })
        .collect();
    let stride = width as usize * 3;
    let step = dx / span * (RAMP - 1) as f64;
    for (y, row) in canvas.pixels.chunks_exact_mut(stride).enumerate() {
        let start = (y as f64 * dy - origin) / span * (RAMP - 1) as f64;
        for (x, pixel) in row.chunks_exact_mut(3).enumerate() {
            let index = (start + step * x as f64) as usize;
            pixel.copy_from_slice(&ramp[index.min(RAMP - 1)]);
        }
    }

    let short = i64::from(width.min(height));
    for _ in 0..3 + rng.below(4) {
        let color = hsv(rng.unit(), 0.4 + 0.5 * rng.unit(), 0.35 + 0.6 * rng.unit());
        let cx = (rng.unit() * f64::from(width)) as i64;
        let cy = (rng.unit() * f64::from(height)) as i64;
        let size = short / 10 + (rng.unit() * short as f64 / 3.0) as i64;
        if rng.below(2) == 0 {
            canvas.fill_circle(cx, cy, size, color);
        } else {
            canvas.fill_rect(cx - size, cy - size / 2, cx + size, cy + size / 2, color);
        }
    }

    let digit_height = short * 2 / 5;
    let caption_height = short / 12;
    let block = digit_height + caption_height * 2;
    let top = (i64::from(height) - block) / 2;
    draw_text(&mut canvas, label, i64::from(width) / 2, top, digit_height);
    draw_text(
        &mut canvas,
        caption,
        i64::from(width) / 2,
        top + digit_height + caption_height,
        caption_height,
    );
    canvas
}

/// Seven segments per glyph: a (top), b, c (right), d (bottom), e, f (left),
/// g (middle).
fn segments(glyph: char) -> [bool; 7] {
    let bits: u8 = match glyph {
        '0' => 0b011_1111,
        '1' => 0b000_0110,
        '2' => 0b101_1011,
        '3' => 0b100_1111,
        '4' => 0b110_0110,
        '5' => 0b110_1101,
        '6' => 0b111_1101,
        '7' => 0b000_0111,
        '8' => 0b111_1111,
        '9' => 0b110_1111,
        '-' => 0b100_0000,
        _ => 0,
    };
    std::array::from_fn(|segment| bits & (1 << segment) != 0)
}

/// White seven-segment text with a dark outline, centred on `center_x`.
fn draw_text(canvas: &mut Canvas, text: &str, center_x: i64, top: i64, height: i64) {
    let width = height * 11 / 20;
    let gap = height / 5;
    let count = text.chars().count() as i64;
    let total = count * width + (count - 1).max(0) * gap;
    let mut left = center_x - total / 2;
    let outline = (height / 30).max(1);
    for glyph in text.chars() {
        // A '1' is only its right-hand segments: centre it in its cell.
        let offset = if glyph == '1' {
            (width - height / 7) / 2
        } else {
            0
        };
        for (grow, color) in [(outline, [24, 24, 24]), (0, [250, 250, 250])] {
            draw_glyph(
                canvas,
                glyph,
                left - offset,
                top,
                width,
                height,
                grow,
                color,
            );
        }
        left += width + gap;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    canvas: &mut Canvas,
    glyph: char,
    left: i64,
    top: i64,
    width: i64,
    height: i64,
    grow: i64,
    color: [u8; 3],
) {
    let thick = (height / 7).max(1);
    let half = top + height / 2;
    let (right, bottom) = (left + width, top + height);
    let rects = [
        (left, top, right, top + thick),
        (right - thick, top, right, half),
        (right - thick, half, right, bottom),
        (left, bottom - thick, right, bottom),
        (left, half, left + thick, bottom),
        (left, top, left + thick, half),
        (left, half - thick / 2, right, half + thick - thick / 2),
    ];
    for (on, (x0, y0, x1, y1)) in segments(glyph).into_iter().zip(rects) {
        if on {
            canvas.fill_rect(x0 - grow, y0 - grow, x1 + grow, y1 + grow, color);
        }
    }
}
