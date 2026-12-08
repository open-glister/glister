// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The colour adjustments, made in linear light on floats and rounded
//! once, at the end.
//!
//! In order:
//!
//! 1. exposure, in stops, and the white balance: a gain for each
//!    channel, which leaves a grey's luminance where it was;
//! 2. the tone: one gain for a pixel's three channels, so that its hue
//!    and saturation stay, read from the brightest of the three. It
//!    makes, of that value:
//!    - the levels: the black and white points, set on the histogram,
//!      stretch the encoded value, which is the histogram's axis;
//!    - contrast: an S-shaped curve about mid-grey on the encoded value,
//!      which keeps black and white where they are;
//!    - shadows and highlights: stops of gain, most for the darkest
//!      values and for the bright ones short of white, which stays white;
//! 3. saturation: the chroma scaled in OKLab, the lightness kept
//!    (Björn Ottosson, "A perceptual color space for image processing").
//!
//! The result is cut to the sRGB gamut and encoded.

use std::sync::LazyLock;

use crate::{RgbImage, threads::for_each_band};

/// A photo's colour adjustments; [`Adjustments::default`] changes
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adjustments {
    /// The levels: the encoded values, 0 to 255, shown as black and as
    /// white. The black point is below the white point.
    pub black_point: i32,
    pub white_point: i32,
    /// In stops, [`Adjustments::MAX_EXPOSURE`] at most either way.
    pub exposure: f32,
    /// The other sliders: -1 to 1, 0 at rest.
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    /// Positive is warmer.
    pub temperature: f32,
    /// Positive is more magenta, negative more green.
    pub tint: f32,
    /// -1 leaves no colour.
    pub saturation: f32,
}

impl Default for Adjustments {
    fn default() -> Self {
        Self {
            black_point: 0,
            white_point: 255,
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            temperature: 0.0,
            tint: 0.0,
            saturation: 0.0,
        }
    }
}

/// Stops of gain a full Shadows slider gives the darkest values, and a
/// full Highlights slider the bright ones it acts most on.
const SHADOWS_STOPS: f32 = 4.0;
const HIGHLIGHTS_STOPS: f32 = 1.5;
/// Stops a full Temperature slider gives red and takes from blue, and a
/// full Tint slider takes from green.
const TEMPERATURE_STOPS: f32 = 1.0;
const TINT_STOPS: f32 = 1.0;

/// The luminance of linear sRGB (Rec. 709 primaries).
const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

impl Adjustments {
    /// The widest exposure change, in stops either way.
    pub const MAX_EXPOSURE: f32 = 2.0;

    /// Whether the adjustments change nothing.
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// The same adjustments, every value in its range.
    #[must_use]
    pub fn normalised(self) -> Self {
        let within = |value: f32, most: f32| {
            if value.is_finite() {
                // Adding 0.0 makes a negative zero the zero at rest.
                value.clamp(-most, most) + 0.0
            } else {
                0.0
            }
        };
        let (black_point, white_point) = if 0 <= self.black_point
            && self.black_point < self.white_point
            && self.white_point <= 255
        {
            (self.black_point, self.white_point)
        } else {
            (0, 255)
        };
        Self {
            black_point,
            white_point,
            exposure: within(self.exposure, Self::MAX_EXPOSURE),
            contrast: within(self.contrast, 1.0),
            highlights: within(self.highlights, 1.0),
            shadows: within(self.shadows, 1.0),
            temperature: within(self.temperature, 1.0),
            tint: within(self.tint, 1.0),
            saturation: within(self.saturation, 1.0),
        }
    }

    /// The adjustments Auto proposes for `image`: levels that leave out
    /// the emptiest half percent at each end of its histogram, and the
    /// shadows opened when most of it is still dark.
    pub fn auto_enhance(image: &RgbImage) -> Self {
        let histogram = intensities(image);
        let total: u64 = histogram.iter().sum();
        // The value below which `share` of the pixels lie.
        let below = |share: f64| {
            let wanted = (total as f64 * share) as u64;
            let mut seen = 0;
            for (value, count) in histogram.iter().enumerate() {
                seen += count;
                if seen > wanted {
                    return value as i32;
                }
            }
            255
        };
        // A stretch, never more than a quarter of the range at each end.
        let black = below(0.005).min(64);
        let white = below(0.995).max(191);
        let median = (below(0.5) - black) as f32 / (white - black) as f32;
        Self {
            black_point: black,
            white_point: white,
            shadows: ((DARK_MEDIAN - median) / DARK_MEDIAN).clamp(0.0, 0.5),
            ..Self::default()
        }
        .normalised()
    }
}

/// The median, as a share of the range, under which Auto opens the
/// shadows.
const DARK_MEDIAN: f32 = 0.35;

/// How many pixels of `image` have each intensity: the histogram the
/// levels are set on. A pixel's intensity is its brightest channel, the
/// value its tone is read from.
pub fn intensities(image: &RgbImage) -> [u64; 256] {
    let mut histogram = [0; 256];
    for pixel in image.pixels.chunks_exact(3) {
        histogram[usize::from(pixel[0].max(pixel[1]).max(pixel[2]))] += 1;
    }
    histogram
}

/// The sRGB transfer function: an encoded value, 0 to 1, to linear light.
fn decode(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// [`decode`], backwards.
fn encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

fn to_byte(encoded: f32) -> u8 {
    (encoded.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The steps the table of encoded bytes cuts linear light into: fine
/// enough that the darkest steps are a fifth of a byte apart.
const ENCODE_STEPS: usize = 1 << 14;

/// The byte each step of linear light, 0 to 1, encodes to.
static ENCODED: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=ENCODE_STEPS)
        .map(|step| to_byte(encode(step as f32 / ENCODE_STEPS as f32)))
        .collect()
});

/// The steps the table of tone gains cuts a pixel's lightness into.
const GAIN_STEPS: usize = 1024;

/// The gain exposure and the white balance give each channel.
fn channel_gains(adjustments: &Adjustments) -> [f32; 3] {
    let warm = TEMPERATURE_STOPS * adjustments.temperature;
    let green = -TINT_STOPS * adjustments.tint;
    let balance = [warm, green, -warm].map(f32::exp2);
    let grey: f32 = balance
        .iter()
        .zip(LUMINANCE)
        .map(|(gain, weight)| gain * weight)
        .sum();
    balance.map(|gain| adjustments.exposure.exp2() * gain / grey)
}

/// The gain the tone gives a pixel, by its lightness in [`GAIN_STEPS`]
/// steps: the square root of its brightest channel, in linear light.
fn tone_gains(adjustments: &Adjustments) -> Vec<f32> {
    let black = adjustments.black_point as f32 / 255.0;
    let range = (adjustments.white_point - adjustments.black_point) as f32 / 255.0;
    let steepness = adjustments.contrast.exp2();
    let value = |step: usize| {
        let lightness = step as f32 / GAIN_STEPS as f32;
        lightness * lightness
    };
    let mut brightest = 0.0_f32;
    (0..=GAIN_STEPS)
        .map(|step| {
            let value = value(step);
            if value == 0.0 {
                return 1.0;
            }
            let levelled = ((encode(value) - black) / range).clamp(0.0, 1.0);
            // Steeper about mid-grey, black and white kept.
            let contrasted = if levelled < 0.5 {
                0.5 * (2.0 * levelled).powf(steepness)
            } else {
                1.0 - 0.5 * (2.0 * (1.0 - levelled)).powf(steepness)
            };
            let linear = decode(contrasted);
            let lightness = linear.sqrt();
            // Most at black, none at white.
            let dark = (1.0 - lightness).powf(1.5);
            // Most at two thirds of the way to white, none at white.
            let bright = 6.75 * lightness * lightness * (1.0 - lightness);
            let stops = SHADOWS_STOPS * adjustments.shadows * dark
                + HIGHLIGHTS_STOPS * adjustments.highlights * bright;
            // Never darker than a darker value: opposite shadows and
            // highlights flatten the tones between them, at most.
            brightest = brightest.max((linear * stops.exp2()).min(1.0));
            brightest / value
        })
        .collect()
}

/// The cube root of `value`, not negative, to a few parts in a hundred
/// thousand: a third of the exponent, taken on the float's bits, then
/// one of Halley's steps. Several times faster than the exact one, which
/// three roots a pixel made the cost of saturation.
fn cube_root(value: f32) -> f32 {
    let root = f32::from_bits(value.to_bits() / 3 + 0x2a51_37a0);
    let cube = root * root * root;
    root * (cube + 2.0 * value) / (2.0 * cube + value)
}

/// `rgb`, linear light, with its OKLab chroma scaled by `factor` at the
/// same lightness. The way back from OKLab adds the chroma to the
/// lightness in the cone responses' cube roots, so the scaling is done
/// there, without working out the two chroma axes.
fn saturate([red, green, blue]: [f32; 3], factor: f32) -> [f32; 3] {
    let cones = [
        0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue,
        0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue,
        0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue,
    ]
    .map(cube_root);
    let lightness = 0.210_454_26 * cones[0] + 0.793_617_8 * cones[1] - 0.004_072_047 * cones[2];
    let [long, medium, short] = cones.map(|root| {
        let root = lightness + factor * (root - lightness);
        root * root * root
    });
    [
        4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
        -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_38 * short,
        -0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
    ]
}

/// Adjusts `image` by `adjustments`, which are in their ranges.
pub(crate) fn apply(adjustments: &Adjustments, image: &mut RgbImage) {
    let channel_gains = channel_gains(adjustments);
    // Each channel's 256 values, in linear light.
    let linear: [[f32; 256]; 3] =
        channel_gains.map(|gain| std::array::from_fn(|value| decode(value as f32 / 255.0) * gain));
    let gains = tone_gains(adjustments);
    let saturation = 1.0 + adjustments.saturation;
    let encoded: &[u8] = &ENCODED;
    let row_bytes = image.width as usize * 3;
    for_each_band(&mut image.pixels, row_bytes, |band, _| {
        for pixel in band.chunks_exact_mut(3) {
            let mut rgb: [f32; 3] =
                std::array::from_fn(|channel| linear[channel][usize::from(pixel[channel])]);
            let value = rgb[0].max(rgb[1]).max(rgb[2]).min(1.0);
            let gain = gains[(value.sqrt() * GAIN_STEPS as f32 + 0.5) as usize];
            rgb = rgb.map(|channel| channel * gain);
            if saturation != 1.0 {
                rgb = saturate(rgb, saturation);
            }
            for channel in 0..3 {
                let step = rgb[channel].clamp(0.0, 1.0) * ENCODE_STEPS as f32 + 0.5;
                pixel[channel] = encoded[step as usize];
            }
        }
    });
}
