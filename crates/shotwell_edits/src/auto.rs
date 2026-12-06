// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright 2016 Software Freedom Conservancy Inc.
// Copyright (C) 2026 AnnoyingTechnology (Rust port)
//
// Ported from Shotwell 0.32.15 (tag shotwell-0.32.15, commit 8d7659a5):
// src/ColorTransformation.vala (IntensityHistogram,
// ExpansionTransformation's constructors from a histogram and from
// extrema, and AutoEnhance.create_auto_enhance_adjustments). Shotwell is
// licensed under the GNU LGPL, version 2.1 or later.

//! Shotwell's "Enhance": slider values worked out from a picture's
//! histogram of intensities (each pixel's HSV value). A picture with much
//! of it in shadow gets its shadows lifted and its top end expanded; any
//! other gets its levels expanded to discard the darkest and lightest 2 %.
//! Every other slider goes back to rest.

use crate::{RgbImage, color::Adjustments};

const SHADOW_DETECT_MIN_INTENSITY: i32 = 8;
const SHADOW_DETECT_MAX_INTENSITY: i32 = 100;
const SHADOW_DETECT_INTENSITY_RANGE: i32 =
    SHADOW_DETECT_MAX_INTENSITY - SHADOW_DETECT_MIN_INTENSITY;
const SHADOW_MODE_HIGH_DISCARD_MASS: f32 = 0.02;
const SHADOW_AGGRESSIVENESS_MUL: f32 = 0.4;
const EMPIRICAL_DARK: i32 = 30;
/// `ShadowDetailTransformation.MAX_PARAMETER`.
const MAX_SHADOWS: f32 = 32.0;
/// `ExpansionTransformation`'s `LOW_DISCARD_MASS` and `HIGH_DISCARD_MASS`.
const DISCARD_MASS: f32 = 0.02;

/// `IntensityHistogram`: the cumulative share of pixels at each intensity
/// or below, accumulated in single precision as Shotwell does.
struct IntensityHistogram {
    cumulative: [f32; 256],
}

impl IntensityHistogram {
    fn new(image: &RgbImage) -> Self {
        // An 8-bit level goes to 0..1 then back, `(int)(v * 255.0f)`:
        // truncated, a few levels come back one lower.
        let quantized: [usize; 256] =
            std::array::from_fn(|level| ((level as f32 / 255.0) * 255.0) as usize);
        let mut counts = [0u64; 256];
        for (level, count) in intensities(image).into_iter().enumerate() {
            counts[quantized[level]] += count;
        }
        let pixel_count = (u64::from(image.width) * u64::from(image.height)) as f32;
        let mut cumulative = [0.0; 256];
        let mut accumulator = 0.0f32;
        for (level, count) in counts.iter().enumerate() {
            accumulator += *count as f32 / pixel_count;
            cumulative[level] = accumulator;
        }
        Self { cumulative }
    }

    /// `get_cumulative_probability`, `level` clamped to 0..255.
    fn at(&self, level: i32) -> f32 {
        self.cumulative[level.clamp(0, 255) as usize]
    }
}

/// How many pixels of `image` have each intensity, the largest of their
/// three channels.
pub(crate) fn intensities(image: &RgbImage) -> [u64; 256] {
    let mut counts = [0u64; 256];
    for pixel in image.pixels.chunks_exact(3) {
        counts[usize::from(pixel[0].max(pixel[1]).max(pixel[2]))] += 1;
    }
    counts
}

/// `ExpansionTransformation(histogram)`: the levels that discard the
/// darkest and the lightest [`DISCARD_MASS`].
fn expansion_of(histogram: &IntensityHistogram) -> (i32, i32) {
    // Shotwell's two loops, bounded: the last level holds every pixel.
    let low = (0..=255)
        .find(|level| histogram.at(*level) >= DISCARD_MASS)
        .unwrap_or(255);
    let high = (1..=255)
        .rev()
        .find(|level| histogram.at(*level) <= 1.0 - DISCARD_MASS)
        .unwrap_or(0);
    (low, high)
}

/// `ExpansionTransformation.from_extrema`: clamped, and never one level.
fn from_extrema(black: i32, white: i32) -> (i32, i32) {
    let (mut black, mut white) = (black.clamp(0, 255), white.clamp(0, 255));
    if black == white {
        if black == 0 {
            white = 1;
        } else if white == 255 {
            black = 254;
        } else {
            black = white - 1;
        }
    }
    (black, white)
}

/// `create_auto_enhance_adjustments` for `image`. An empty image gets
/// every slider at rest.
pub(crate) fn auto_enhance(image: &RgbImage) -> Adjustments {
    if image.width == 0 || image.height == 0 {
        return Adjustments::default();
    }
    let histogram = IntensityHistogram::new(image);
    let pct_in_range = 100.0
        * (histogram.at(SHADOW_DETECT_MAX_INTENSITY) - histogram.at(SHADOW_DETECT_MIN_INTENSITY));
    let shadow_range_mean_prob_val = (histogram.at(SHADOW_DETECT_MIN_INTENSITY)
        + histogram.at(SHADOW_DETECT_MAX_INTENSITY))
        * 0.5;
    let mut shadow_mean_intensity = SHADOW_DETECT_MIN_INTENSITY;
    while shadow_mean_intensity <= SHADOW_DETECT_MAX_INTENSITY {
        if histogram.at(shadow_mean_intensity) >= shadow_range_mean_prob_val {
            break;
        }
        shadow_mean_intensity += 1;
    }
    let mut adjustments = Adjustments::default();
    if pct_in_range > 40.0 || (pct_in_range > 20.0 && shadow_mean_intensity < EMPIRICAL_DARK) {
        let effect = ((SHADOW_DETECT_MAX_INTENSITY as f32 - shadow_mean_intensity as f32)
            / SHADOW_DETECT_INTENSITY_RANGE as f32)
            * MAX_SHADOWS;
        adjustments.shadows = effect * SHADOW_AGGRESSIVENESS_MUL;
        let mut discard_point = 255;
        while discard_point > -1 {
            if 1.0 - histogram.at(discard_point) > SHADOW_MODE_HIGH_DISCARD_MASS {
                break;
            }
            discard_point -= 1;
        }
        (adjustments.black_point, adjustments.white_point) = from_extrema(0, discard_point);
    } else {
        (adjustments.black_point, adjustments.white_point) = expansion_of(&histogram);
    }
    adjustments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(levels: impl IntoIterator<Item = u8>) -> RgbImage {
        let pixels: Vec<u8> = levels.into_iter().flat_map(|level| [level; 3]).collect();
        RgbImage {
            width: (pixels.len() / 3) as u32,
            height: 1,
            pixels,
        }
    }

    #[test]
    fn a_bright_picture_gets_its_levels_expanded() {
        // Every level from 100 to 199 once: 2 % of 100 pixels each side.
        let adjustments = auto_enhance(&image(100..200));
        assert_eq!(adjustments.shadows, 0.0);
        assert!(
            (101..=103).contains(&adjustments.black_point),
            "{adjustments:?}"
        );
        assert!(
            (196..=198).contains(&adjustments.white_point),
            "{adjustments:?}"
        );
    }

    #[test]
    fn a_dark_picture_gets_its_shadows_lifted() {
        // Most pixels between 10 and 40, a few light ones.
        let adjustments = auto_enhance(&image((10..40).cycle().take(90).chain([250; 10])));
        assert!(adjustments.shadows > 0.0, "{adjustments:?}");
        assert!(adjustments.shadows <= MAX_SHADOWS * SHADOW_AGGRESSIVENESS_MUL);
        assert_eq!(adjustments.black_point, 0);
        assert!(adjustments.white_point < 255, "{adjustments:?}");
    }

    #[test]
    fn extrema_never_make_one_level() {
        assert_eq!(from_extrema(0, -1), (0, 1));
        assert_eq!(from_extrema(255, 255), (254, 255));
        assert_eq!(from_extrema(80, 80), (79, 80));
    }

    #[test]
    fn nothing_to_look_at_changes_nothing() {
        assert_eq!(auto_enhance(&RgbImage::default()), Adjustments::default());
    }
}
