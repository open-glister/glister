// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Reference pixels worked out by hand from Shotwell 0.32.15's formulas
//! (`ColorTransformation.vala`, `_transformation.c`), each 8-bit level
//! over 255 in single precision, then back with `(guchar)(x * 255.0f)`,
//! which truncates. The same values come out of an independent
//! single-precision evaluation of those formulas.

use super::*;

const PIXEL: [u8; 3] = [100, 150, 200];

fn render(adjustments: &Adjustments, pixel: [u8; 3]) -> [u8; 3] {
    let mut image = RgbImage {
        width: 1,
        height: 1,
        pixels: pixel.to_vec(),
    };
    Transformer::new(adjustments).transform(&mut image);
    [image.pixels[0], image.pixels[1], image.pixels[2]]
}

fn with(change: impl FnOnce(&mut Adjustments)) -> Adjustments {
    let mut adjustments = Adjustments::default();
    change(&mut adjustments);
    adjustments
}

#[test]
fn sliders_at_rest_change_nothing() {
    let transformer = Transformer::new(&Adjustments::default());
    assert!(transformer.is_identity());
    assert!(Adjustments::default().is_identity());
    // Each slider moved alone gives a step, and is no identity.
    for moved in [
        with(|a| a.black_point = 1),
        with(|a| a.white_point = 254),
        with(|a| a.shadows = 1.0),
        with(|a| a.highlights = -1.0),
        with(|a| a.temperature = 1.0),
        with(|a| a.tint = 1.0),
        with(|a| a.saturation = 1.0),
        with(|a| a.exposure = 1.0),
        with(|a| a.contrast = 1.0),
    ] {
        assert!(!moved.is_identity(), "{moved:?}");
        assert!(!Transformer::new(&moved).is_identity(), "{moved:?}");
    }
    // What Shotwell's loop would do with no step: every level survives the
    // round trip through single precision.
    for level in 0..=255_u8 {
        assert_eq!((LEVELS[usize::from(level)] * 255.0) as u8, level);
    }
}

#[test]
fn exposure() {
    // +8: (8 + 16) / 32 + 0.5 = 1.25 on each channel; 200 × 1.25 clamps.
    assert_eq!(render(&with(|a| a.exposure = 8.0), PIXEL), [125, 187, 250]);
    // -16: 0.5 on each channel.
    assert_eq!(render(&with(|a| a.exposure = -16.0), PIXEL), [50, 75, 100]);
}

#[test]
fn contrast() {
    // +8: adjustment 0.25, coefficient 1.25, offset -0.125:
    // 100 / 255 × 1.25 - 0.125 = 0.36520 → 93.1 → 93.
    assert_eq!(render(&with(|a| a.contrast = 8.0), PIXEL), [93, 155, 218]);
}

#[test]
fn saturation() {
    // -16: every channel becomes the mean, by a third Shotwell writes
    // 0.3333333 (one level short of 150 once truncated).
    assert_eq!(
        render(&with(|a| a.saturation = -16.0), PIXEL),
        [149, 149, 149]
    );
    // +16: own 1.6666667, others -0.3333333.
    assert_eq!(
        render(&with(|a| a.saturation = 16.0), PIXEL),
        [50, 150, 250]
    );
}

#[test]
fn temperature() {
    // +16: 0.33; red and green + 0.165, blue - 0.33:
    // 100 + 42.075 → 142, 150 + 42.075 → 192, 200 - 84.15 → 115.
    assert_eq!(
        render(&with(|a| a.temperature = 16.0), PIXEL),
        [142, 192, 115]
    );
}

#[test]
fn tint() {
    // +16: 0.25; green + 0.25, red and blue - 0.125:
    // 100 - 31.875 → 68, 150 + 63.75 → 213, 200 - 31.875 → 168.
    assert_eq!(render(&with(|a| a.tint = 16.0), PIXEL), [68, 213, 168]);
}

#[test]
fn tone_expansion() {
    // { 50, 200 }: the HSV value 200 / 255 is at the white point → 1, the
    // hue and saturation kept: 255 × (100/200, 150/200, 1) → 127, 191, 255.
    let expanded = with(|a| {
        a.black_point = 50;
        a.white_point = 200;
    });
    assert_eq!(render(&expanded, PIXEL), [127, 191, 255]);
    // Grey 128: (128 - 50) / 150 = 0.52 → 132.6 → 132.
    assert_eq!(render(&expanded, [128, 128, 128]), [132, 132, 132]);
    // Below the black point: black.
    assert_eq!(render(&expanded, [40, 30, 20]), [0, 0, 0]);
}

#[test]
fn shadows() {
    // 32: shift 0.5; value x = 80 / 255 = 0.31373, Hermite weight
    // 6 (x³ - 2x² + x) = 0.88653, new value x + 0.88653 × 0.5 = 0.75699,
    // read from the table at (int)(x × 255) = 80; hue and saturation kept,
    // so the RGB scales by 0.75699 / x: (40, 60, 80) → 96, 144, 193.
    assert_eq!(
        render(&with(|a| a.shadows = 32.0), [40, 60, 80]),
        [96, 144, 193]
    );
}

#[test]
fn highlights() {
    // -32: shift 0.5, weighted by the Hermite of 1 - value.
    assert_eq!(
        render(&with(|a| a.highlights = -32.0), [200, 220, 240]),
        [166, 183, 200]
    );
}

#[test]
fn matrices_compose_into_one_step() {
    // Exposure then contrast, composed before any pixel: the composed
    // matrix clamps once where applying them one after the other clamps
    // twice; both give the same pixel here.
    let both = with(|a| {
        a.exposure = 8.0;
        a.contrast = 8.0;
    });
    assert_eq!(Transformer::new(&both).steps.len(), 1);
    assert_eq!(render(&both, [250, 128, 10]), [255, 168, 0]);
}

#[test]
fn steps_follow_shotwell_order() {
    // Tables first (expansion, shadows, highlights composed into one),
    // then the matrices, whatever slider moved first.
    let everything = Adjustments {
        black_point: 10,
        white_point: 240,
        shadows: 4.0,
        highlights: -4.0,
        temperature: 2.0,
        tint: -2.0,
        saturation: 3.0,
        exposure: 1.0,
        contrast: -1.0,
    };
    let steps = Transformer::new(&everything).steps;
    assert!(matches!(
        steps.as_slice(),
        [Step::Value(_), Step::Matrix(_)]
    ));
}

#[test]
fn hsv_round_trips_as_in_shotwell() {
    let round_trip = |pixel: [u8; 3]| {
        let rgb = Rgb {
            red: LEVELS[usize::from(pixel[0])],
            green: LEVELS[usize::from(pixel[1])],
            blue: LEVELS[usize::from(pixel[2])],
        };
        let back = hsv_to_rgb(rgb_to_hsv(rgb));
        [back.red, back.green, back.blue].map(|channel| (channel * 255.0) as u8)
    };
    for pixel in [
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
        [1, 2, 3],
    ] {
        assert_eq!(round_trip(pixel), pixel);
    }
    // Single precision loses a level here, in Shotwell too.
    assert_eq!(round_trip([12, 200, 77]), [12, 200, 76]);
    let hsv = rgb_to_hsv(Rgb {
        red: 0.0,
        green: 1.0,
        blue: 0.0,
    });
    assert_eq!(hsv.hue, 1.0 / 3.0);
}

#[test]
fn expansion_points_that_meet_are_moved_apart() {
    // from_extrema: equal points at 0 → white 1; at 255 → black 254.
    let remap = |transformation: Transformation| match transformation.step {
        Step::Value(remap) => Some(remap),
        Step::Matrix(_) => None,
    };
    let low = remap(expansion(0, 0)).expect("a table");
    assert_eq!((low[0], low[1]), (0.0, 1.0));
    let high = remap(expansion(255, 255)).expect("a table");
    assert_eq!((high[254], high[255]), (0.0, 1.0));
}

#[test]
fn transform_covers_every_band() {
    let mut image = RgbImage {
        width: 7,
        height: 33,
        pixels: [100, 150, 200].repeat(7 * 33),
    };
    Transformer::new(&with(|a| a.exposure = 8.0)).transform(&mut image);
    assert!(image.pixels.chunks_exact(3).all(|p| p == [125, 187, 250]));
}
