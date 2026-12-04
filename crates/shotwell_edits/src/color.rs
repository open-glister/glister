// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright 2016 Software Freedom Conservancy Inc.
// Copyright 2017 Jens Georg <mail@jensge.org>
// Copyright (C) 2026 AnnoyingTechnology (Rust port)
//
// Ported from Shotwell 0.32.15 (tag shotwell-0.32.15, commit 8d7659a5):
// src/ColorTransformation.vala (the pixel transformations, their bundle and
// PixelTransformer) and src/_transformation.c (the per-pixel loop, the
// RGB/HSV conversions, the matrix and remap-table steps). Shotwell is
// licensed under the GNU LGPL, version 2.1 or later.

//! Shotwell's colour adjustments: the same single-precision arithmetic, in
//! the same order, with the same clamping and truncation as Shotwell.
//!
//! Shotwell builds one transformation per slider and chains the ones that
//! are not the identity, in `PixelTransformationType` order: its bundle is
//! a `Gee.HashMap` keyed by that small integer, which iterates in key order
//! (checked against libgee 0.20). Neighbours of the same kind are composed
//! into one step (`PixelTransformer.build_optimized_transformations`), so
//! a photo gets at most two steps: a lookup table on the HSV value (tone
//! expansion, shadows, highlights), then a 4 × 4 matrix on RGB
//! (temperature, tint, saturation, exposure, contrast). Each pixel goes
//! 8-bit → float → HSV → table → RGB → matrix (clamped to 0..1) → 8-bit,
//! truncating (`_transformation.c`).

use crate::RgbImage;

/// The values of Shotwell's colour sliders, as its `adjustments` group
/// stores them (`PixelTransformationBundle.save`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjustments {
    /// Tone expansion's black and white points, 0 to 255 (`expansion`,
    /// stored as "{ black, white }").
    pub black_point: i32,
    pub white_point: i32,
    /// 0 to 32.
    pub shadows: f32,
    /// -32 to 0.
    pub highlights: f32,
    /// -16 to 16, like the four below.
    pub temperature: f32,
    pub tint: f32,
    pub saturation: f32,
    pub exposure: f32,
    pub contrast: f32,
}

impl Default for Adjustments {
    /// Every slider at rest (`set_to_identity`).
    fn default() -> Self {
        Self {
            black_point: 0,
            white_point: 255,
            shadows: 0.0,
            highlights: 0.0,
            temperature: 0.0,
            tint: 0.0,
            saturation: 0.0,
            exposure: 0.0,
            contrast: 0.0,
        }
    }
}

impl Adjustments {
    /// Whether every slider is at rest, each as its transformation's
    /// `is_identity` decides: then Shotwell changes no pixel.
    pub fn is_identity(&self) -> bool {
        self.black_point == 0
            && self.white_point == 255
            && [
                self.shadows,
                self.highlights,
                self.temperature,
                self.tint,
                self.saturation,
                self.exposure,
                self.contrast,
            ]
            .iter()
            .all(|value| *value == 0.0)
    }
}

/// `rgb_lookup_table`: each 8-bit level over 255, in single precision.
const LEVELS: [f32; 256] = {
    let mut table = [0.0; 256];
    let mut level = 0;
    while level < 256 {
        table[level] = level as f32 / 255.0;
        level += 1;
    }
    table
};

/// GLib's `CLAMP`, which Vala's `clamp` is: a NaN stays NaN.
fn clamp(x: f32, low: f32, high: f32) -> f32 {
    if x > high {
        high
    } else if x < low {
        low
    } else {
        x
    }
}

/// A lookup index from a value Shotwell expects in 0..1: `(int)(v * 255)`.
/// Shotwell reads out of its table for a value outside; this stays in.
fn table_index(value: f32) -> usize {
    ((value * 255.0) as i32).clamp(0, 255) as usize
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rgb {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Hsv {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
}

/// `hsv_analytic_pixel_init_from_rgb`.
pub(crate) fn rgb_to_hsv(p: Rgb) -> Hsv {
    let max = if p.red > p.green { p.red } else { p.green };
    let max = if max > p.blue { max } else { p.blue };
    let min = if p.red < p.green { p.red } else { p.green };
    let min = if min < p.blue { min } else { p.blue };
    let delta = max - min;
    let saturation = if max != 0.0 { delta / max } else { 0.0 };
    if saturation == 0.0 {
        return Hsv {
            hue: 0.0,
            saturation,
            value: max,
        };
    }
    let mut hue = if p.red == max {
        (p.green - p.blue) / delta
    } else if p.green == max {
        2.0 + ((p.blue - p.red) / delta)
    } else {
        4.0 + ((p.red - p.green) / delta)
    };
    hue *= 60.0;
    if hue < 0.0 {
        hue += 360.0;
    }
    hue /= 360.0;
    Hsv {
        hue: clamp(hue, 0.0, 1.0),
        saturation: clamp(saturation, 0.0, 1.0),
        value: clamp(max, 0.0, 1.0),
    }
}

/// `hsv_analytic_pixel_to_rgb`.
pub(crate) fn hsv_to_rgb(p: Hsv) -> Rgb {
    let v = p.value;
    if p.saturation == 0.0 {
        return Rgb {
            red: v,
            green: v,
            blue: v,
        };
    }
    let mut hue = p.hue * 360.0;
    if hue == 360.0 {
        hue = 0.0;
    }
    let hexant = hue / 60.0;
    let whole = hexant as i32;
    let fraction = hexant - whole as f32;
    let s = p.saturation;
    let low = v * (1.0 - s);
    let falling = v * (1.0 - (s * fraction));
    let rising = v * (1.0 - (s * (1.0 - fraction)));
    let (red, green, blue) = match whole {
        0 => (v, rising, low),
        1 => (falling, v, low),
        2 => (low, v, rising),
        3 => (low, falling, v),
        4 => (rising, low, v),
        // 5; Shotwell asserts nothing else is reached (hue < 1).
        _ => (v, low, falling),
    };
    Rgb { red, green, blue }
}

/// One step of a transformer: a remap table on the HSV value, or a
/// row-major 4 × 4 matrix on RGB.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Value(Box<[f32; 256]>),
    Matrix([f32; 16]),
}

/// A transformation and whether it is the identity, which the transformer
/// leaves out.
struct Transformation {
    step: Step,
    identity: bool,
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

fn matrix(matrix: [f32; 16], identity: bool) -> Transformation {
    Transformation {
        step: Step::Matrix(matrix),
        identity,
    }
}

fn table(table: Box<[f32; 256]>, identity: bool) -> Transformation {
    Transformation {
        step: Step::Value(table),
        identity,
    }
}

/// `ExpansionTransformation`, as the transformer uses it: its `copy()`,
/// made `from_extrema`, which moves a black point equal to the white one.
/// The identity is decided on the values read, before that copy.
fn expansion(black: i32, white: i32) -> Transformation {
    let identity = black == 0 && white == 255;
    let mut white = white.clamp(0, 255);
    let mut black = black.clamp(0, 255);
    if black == white {
        if black == 0 {
            white = 1;
        } else if white == 255 {
            black = 254;
        } else {
            black = white - 1;
        }
    }
    // build_remap_table
    let low = black as f32 / 255.0;
    let high = white as f32 / 255.0;
    let slope = 1.0 / (high - low);
    let intercept = -(low / (high - low));
    let mut remap = Box::new([0.0; 256]);
    for (level, entry) in remap.iter_mut().enumerate() {
        let level = level as i32;
        *entry = if level <= black {
            0.0
        } else if level < white {
            slope * (level as f32 / 255.0) + intercept
        } else {
            1.0
        };
    }
    table(remap, identity)
}

/// `HermiteGammaApproximationFunction(1.0).evaluate`.
fn hermite(x: f32) -> f32 {
    // nonzero_interval_upper = clamp(1.0, 0.1, 1.0); x_scale = 1 / it.
    let upper = 1.0_f32;
    let x_scale = 1.0 / upper;
    if x < 0.0 || x > upper {
        return 0.0;
    }
    let t = x_scale * x;
    clamp(6.0 * ((t * t * t) - (2.0 * (t * t)) + t), 0.0, 1.0)
}

/// `ShadowDetailTransformation`: 0 to 32.
fn shadows(intensity: f32) -> Transformation {
    let shift = 0.5 * clamp(intensity / 32.0, 0.0, 1.0);
    let mut remap = Box::new([0.0; 256]);
    for (level, entry) in remap.iter_mut().enumerate() {
        let x = level as f32 / 255.0;
        let weight = hermite(x);
        *entry = (weight * (x + shift)) + ((1.0 - weight) * x);
    }
    table(remap, intensity == 0.0)
}

/// `HighlightDetailTransformation`: -32 to 0.
fn highlights(intensity: f32) -> Transformation {
    let shift = 0.5 * clamp(intensity / -32.0, 0.0, 1.0);
    let mut remap = Box::new([0.0; 256]);
    for (level, entry) in remap.iter_mut().enumerate() {
        let x = level as f32 / 255.0;
        let weight = hermite(1.0 - x);
        *entry = (weight * (x - shift)) + ((1.0 - weight) * x);
    }
    table(remap, intensity == 0.0)
}

/// `TemperatureTransformation`.
fn temperature(parameter: f32) -> Transformation {
    let parameter = clamp(parameter, -16.0, 16.0);
    let mut m = IDENTITY;
    if parameter != 0.0 {
        let adjusted = parameter / 16.0 * 0.33;
        m[11] -= adjusted;
        m[7] += adjusted / 2.0;
        m[3] += adjusted / 2.0;
    }
    matrix(m, parameter == 0.0)
}

/// `TintTransformation`.
fn tint(parameter: f32) -> Transformation {
    let parameter = clamp(parameter, -16.0, 16.0);
    let mut m = IDENTITY;
    if parameter != 0.0 {
        let adjusted = parameter / 16.0 * 0.25;
        m[11] -= adjusted / 2.0;
        m[7] += adjusted;
        m[3] -= adjusted / 2.0;
    }
    matrix(m, parameter == 0.0)
}

/// `SaturationTransformation`.
fn saturation(parameter: f32) -> Transformation {
    let parameter = clamp(parameter, -16.0, 16.0);
    let mut m = IDENTITY;
    if parameter != 0.0 {
        let adjusted = parameter / 16.0 + 1.0;
        let one_third = 0.333_333_3_f32;
        let other = (1.0 - adjusted) * one_third;
        let own = ((1.0 - adjusted) * one_third) + adjusted;
        m[0] = own;
        m[1] = other;
        m[2] = other;
        m[4] = other;
        m[5] = own;
        m[6] = other;
        m[8] = other;
        m[9] = other;
        m[10] = own;
    }
    matrix(m, parameter == 0.0)
}

/// `ExposureTransformation`.
fn exposure(parameter: f32) -> Transformation {
    let parameter = clamp(parameter, -16.0, 16.0);
    let mut m = IDENTITY;
    if parameter != 0.0 {
        let adjusted = ((parameter + 16.0) / 32.0) + 0.5;
        m[0] = adjusted;
        m[5] = adjusted;
        m[10] = adjusted;
    }
    matrix(m, parameter == 0.0)
}

/// `ContrastTransformation`.
fn contrast(parameter: f32) -> Transformation {
    let parameter = clamp(parameter, -16.0, 16.0);
    let mut m = IDENTITY;
    if parameter != 0.0 {
        let adjustment = (parameter / 16.0) * 0.5;
        let coefficient = 1.0 + adjustment;
        let offset = adjustment / -2.0;
        m[0] = coefficient;
        m[5] = coefficient;
        m[10] = coefficient;
        m[3] = offset;
        m[7] = offset;
        m[11] = offset;
    }
    matrix(m, parameter == 0.0)
}

/// `RGBTransformation.compose_with`: `first` becomes `then × first`, each
/// entry summed in Shotwell's order.
fn compose_matrices(first: &mut [f32; 16], then: &[f32; 16]) {
    let mut result = [0.0; 16];
    for row in 0..4 {
        for column in 0..4 {
            result[row * 4 + column] = (then[row * 4] * first[column])
                + (then[row * 4 + 1] * first[4 + column])
                + (then[row * 4 + 2] * first[8 + column])
                + (then[row * 4 + 3] * first[12 + column]);
        }
    }
    *first = result;
}

/// `HSVTransformation.compose_with`: `first` looks its result up in `then`.
fn compose_tables(first: &mut [f32; 256], then: &[f32; 256]) {
    for entry in first.iter_mut() {
        *entry = clamp(then[table_index(*entry)], 0.0, 1.0);
    }
}

/// `PixelTransformer`, built from a bundle loaded from `adjustments`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Transformer {
    steps: Vec<Step>,
}

impl Transformer {
    /// `PixelTransformationBundle.load` then `generate_transformer` and
    /// `build_optimized_transformations`.
    pub(crate) fn new(adjustments: &Adjustments) -> Self {
        let a = adjustments;
        let transformations = [
            expansion(a.black_point, a.white_point),
            shadows(a.shadows),
            highlights(a.highlights),
            temperature(a.temperature),
            tint(a.tint),
            saturation(a.saturation),
            exposure(a.exposure),
            contrast(a.contrast),
        ];
        let mut steps: Vec<Step> = Vec::with_capacity(2);
        for transformation in transformations {
            if transformation.identity {
                continue;
            }
            match (steps.last_mut(), transformation.step) {
                (Some(Step::Value(first)), Step::Value(then)) => compose_tables(first, &then),
                (Some(Step::Matrix(first)), Step::Matrix(then)) => compose_matrices(first, &then),
                (_, step) => steps.push(step),
            }
        }
        Self { steps }
    }

    /// Whether it leaves every pixel as it is: with no step, Shotwell's
    /// loop turns each level into a float and back, which gives it back
    /// unchanged.
    pub(crate) fn is_identity(&self) -> bool {
        self.steps.is_empty()
    }

    /// `_pixel_transformer_apply_transformations`.
    pub(crate) fn apply(&self, pixel: Rgb) -> Rgb {
        enum Current {
            Rgb(Rgb),
            Hsv(Hsv),
        }
        let mut current = Current::Rgb(pixel);
        for step in &self.steps {
            match step {
                Step::Matrix(m) => {
                    let p = match current {
                        Current::Rgb(p) => p,
                        Current::Hsv(p) => hsv_to_rgb(p),
                    };
                    current = Current::Rgb(Rgb {
                        red: clamp(
                            p.red * m[0] + p.green * m[1] + p.blue * m[2] + m[3],
                            0.0,
                            1.0,
                        ),
                        green: clamp(
                            p.red * m[4] + p.green * m[5] + p.blue * m[6] + m[7],
                            0.0,
                            1.0,
                        ),
                        blue: clamp(
                            p.red * m[8] + p.green * m[9] + p.blue * m[10] + m[11],
                            0.0,
                            1.0,
                        ),
                    });
                }
                Step::Value(remap) => {
                    let p = match current {
                        Current::Rgb(p) => rgb_to_hsv(p),
                        Current::Hsv(p) => p,
                    };
                    current = Current::Hsv(Hsv {
                        value: clamp(remap[table_index(p.value)], 0.0, 1.0),
                        ..p
                    });
                }
            }
        }
        match current {
            Current::Rgb(p) => p,
            Current::Hsv(p) => hsv_to_rgb(p),
        }
    }

    /// `pixel_transformer_apply_transformation` over every pixel, on as
    /// many threads as Shotwell uses (one per processor but one).
    pub(crate) fn transform(&self, image: &mut RgbImage) {
        if self.is_identity() {
            return;
        }
        crate::for_each_band(&mut image.pixels, image.width as usize * 3, |_, rows| {
            for pixel in rows.chunks_exact_mut(3) {
                let out = self.apply(Rgb {
                    red: LEVELS[usize::from(pixel[0])],
                    green: LEVELS[usize::from(pixel[1])],
                    blue: LEVELS[usize::from(pixel[2])],
                });
                pixel[0] = (out.red * 255.0) as u8;
                pixel[1] = (out.green * 255.0) as u8;
                pixel[2] = (out.blue * 255.0) as u8;
            }
        });
    }
}

#[cfg(test)]
mod tests;
