// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use super::*;

fn flat(width: u32, height: u32, pixel: [u8; 3]) -> RgbImage {
    RgbImage {
        width,
        height,
        pixels: pixel.repeat((width * height) as usize),
    }
}

/// One pixel adjusted.
fn adjusted(pixel: [u8; 3], adjustments: Adjustments) -> [u8; 3] {
    let mut image = flat(1, 1, pixel);
    Edits {
        adjustments: Some(adjustments),
        ..Edits::default()
    }
    .apply_adjustments(&mut image);
    [image.pixels[0], image.pixels[1], image.pixels[2]]
}

fn every_edit() -> Edits {
    Edits {
        red_eyes: vec![RedEye {
            center_x: 120,
            center_y: 340,
            radius: 12,
        }],
        straighten_degrees: Some(-2.5),
        crop: Some(CropBox::new(300, 250, 5899, 3949)),
        adjustments: Some(Adjustments {
            black_point: 10,
            white_point: 245,
            exposure: 0.35,
            contrast: -0.2,
            highlights: -0.4,
            shadows: 0.6,
            temperature: 0.1,
            tint: -0.05,
            saturation: 0.25,
        }),
    }
}

#[test]
fn edits_go_to_text_and_back_the_same() {
    let edits = every_edit();
    let text = edits.to_text();
    assert!(text.starts_with("glister-edits 2\n"), "{text}");
    assert_eq!(Edits::from_text(&text), edits);
    assert_eq!(Edits::default().to_text(), "");
    assert_eq!(Edits::from_text(""), Edits::default());
}

#[test]
fn text_of_another_form_holds_no_edit() {
    // What Glister held before its own engine: Shotwell's units.
    let shotwell = "[adjustments]\nexposure=8\n\n[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n";
    assert!(Edits::from_text(shotwell).is_empty());
    assert!(Edits::from_text("exposure=1\n").is_empty());
    assert!(Edits::from_text("glister-edits 3\nexposure=1\n").is_empty());
}

#[test]
fn values_out_of_range_or_unreadable_are_left_out() {
    let edits = Edits::from_text(
        "glister-edits 2\nexposure=9\nshadows=NaN\ncontrast=much\nlevels=200 100\n\
         straighten=40\ncrop=1 2 3\nred-eye=5 5 0\nunknown=1\n",
    );
    assert_eq!(edits.straighten_degrees, Some(MAX_STRAIGHTEN));
    assert_eq!(edits.crop, None);
    assert!(edits.red_eyes.is_empty());
    assert_eq!(
        edits.adjustments,
        Some(Adjustments {
            exposure: Adjustments::MAX_EXPOSURE,
            ..Adjustments::default()
        })
    );
}

#[test]
fn edits_that_change_nothing_are_empty() {
    let edits = Edits {
        straighten_degrees: Some(0.0),
        adjustments: Some(Adjustments::default()),
        ..Edits::default()
    };
    assert!(edits.is_empty());
    assert_eq!(edits.to_text(), "");
    let mut image = flat(4, 4, [10, 200, 90]);
    let before = image.clone();
    edits.apply_adjustments(&mut image);
    assert_eq!(edits.apply_geometry(image), before);
}

#[test]
fn the_fingerprint_follows_the_edits() {
    let edits = every_edit();
    assert_eq!(edits.fingerprint(), every_edit().fingerprint());
    let mut other = every_edit();
    other.straighten_degrees = Some(2.5);
    assert_ne!(edits.fingerprint(), other.fingerprint());
    assert_ne!(edits.fingerprint(), Edits::default().fingerprint());
}

#[test]
fn a_stop_of_exposure_doubles_the_light() {
    let brighter = Adjustments {
        exposure: 1.0,
        ..Adjustments::default()
    };
    // sRGB 128 is 21.6 % of white; 43.2 % encodes to 176.
    assert_eq!(adjusted([128, 128, 128], brighter), [176, 176, 176]);
    assert_eq!(adjusted([0, 0, 0], brighter), [0, 0, 0]);
    assert_eq!(adjusted([250, 250, 250], brighter), [255, 255, 255]);
}

#[test]
fn the_levels_stretch_the_encoded_values() {
    let levels = Adjustments {
        black_point: 32,
        white_point: 232,
        ..Adjustments::default()
    };
    for (grey, wanted) in [
        (0, 0),
        (32, 0),
        (82, 64),
        (132, 128),
        (232, 255),
        (250, 255),
    ] {
        assert_eq!(adjusted([grey; 3], levels), [wanted; 3], "{grey}");
    }
    // By a pixel's brightest channel: the others follow, and its hue and
    // saturation stay.
    assert_eq!(adjusted([232, 0, 116], levels), [255, 0, 128]);
    assert_eq!(adjusted([20, 32, 10], levels), [0, 0, 0]);
}

#[test]
fn the_tone_keeps_a_pixels_hue_and_saturation() {
    let linear = |value: u8| (f64::from(value) / 255.0 + 0.055).powf(2.4);
    let before = [150, 90, 60];
    for adjustments in [
        Adjustments {
            shadows: 0.6,
            ..Adjustments::default()
        },
        Adjustments {
            contrast: 0.5,
            highlights: -0.5,
            black_point: 20,
            ..Adjustments::default()
        },
    ] {
        let after = adjusted(before, adjustments);
        assert_ne!(after, before);
        for channel in [1, 2] {
            let ratio = |pixel: [u8; 3]| linear(pixel[channel]) / linear(pixel[0]);
            assert!(
                (ratio(after) / ratio(before) - 1.0).abs() < 0.04,
                "{after:?}"
            );
        }
    }
}

#[test]
fn contrast_keeps_black_white_and_mid_grey() {
    for contrast in [-1.0, -0.4, 0.5, 1.0] {
        let adjustments = Adjustments {
            contrast,
            ..Adjustments::default()
        };
        assert_eq!(adjusted([0, 0, 0], adjustments), [0, 0, 0]);
        assert_eq!(adjusted([255, 255, 255], adjustments), [255, 255, 255]);
        let [dark, mid, bright] = [64, 128, 192].map(|grey| adjusted([grey; 3], adjustments)[0]);
        assert!(mid.abs_diff(128) <= 1, "{contrast}: {mid}");
        assert_eq!(dark < 64, contrast > 0.0, "{contrast}: {dark}");
        assert_eq!(bright > 192, contrast > 0.0, "{contrast}: {bright}");
    }
}

#[test]
fn shadows_and_highlights_act_on_their_end() {
    let lifted = Adjustments {
        shadows: 0.5,
        ..Adjustments::default()
    };
    let [dark, _, _] = adjusted([40, 40, 40], lifted);
    let [bright, _, _] = adjusted([230, 230, 230], lifted);
    assert!(dark > 55, "{dark}");
    assert!(bright.abs_diff(230) <= 6, "{bright}");
    assert_eq!(adjusted([0, 0, 0], lifted), [0, 0, 0]);

    let tamed = Adjustments {
        highlights: -0.5,
        ..Adjustments::default()
    };
    let [dark, _, _] = adjusted([40, 40, 40], tamed);
    let [bright, _, _] = adjusted([230, 230, 230], tamed);
    assert!(dark.abs_diff(40) <= 2, "{dark}");
    assert!(bright < 215, "{bright}");
    assert_eq!(adjusted([255, 255, 255], tamed), [255, 255, 255]);

    // Pulled both ways at once, a brighter grey never ends up darker.
    let both = Adjustments {
        shadows: 1.0,
        highlights: -1.0,
        ..Adjustments::default()
    };
    let ramp: Vec<u8> = (0..=255).map(|grey| adjusted([grey; 3], both)[0]).collect();
    assert!(ramp.windows(2).all(|pair| pair[0] <= pair[1]), "{ramp:?}");
}

#[test]
fn the_white_balance_moves_grey_and_keeps_its_luminance() {
    let luminance = |[red, green, blue]: [u8; 3]| {
        let linear = |value: u8| (f32::from(value) / 255.0).powf(2.2);
        0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    };
    let grey = [128, 128, 128];
    let warm = adjusted(
        grey,
        Adjustments {
            temperature: 0.5,
            ..Adjustments::default()
        },
    );
    assert!(warm[0] > 128 && warm[2] < 128, "{warm:?}");
    let magenta = adjusted(
        grey,
        Adjustments {
            tint: 0.5,
            ..Adjustments::default()
        },
    );
    assert!(
        magenta[1] < 128 && magenta[0] > 128 && magenta[2] > 128,
        "{magenta:?}"
    );
    for moved in [warm, magenta] {
        assert!(
            (luminance(moved) / luminance(grey) - 1.0).abs() < 0.03,
            "{moved:?}"
        );
    }
}

#[test]
fn saturation_scales_the_colour_and_leaves_greys() {
    let saturation = |saturation| Adjustments {
        saturation,
        ..Adjustments::default()
    };
    for grey in [0, 37, 128, 255] {
        for amount in [-1.0, 0.5, 1.0] {
            assert_eq!(adjusted([grey; 3], saturation(amount)), [grey; 3]);
        }
    }
    let red = [192, 64, 64];
    let [r, g, b] = adjusted(red, saturation(-1.0));
    assert!(r == g && g == b, "no colour left: {r} {g} {b}");
    let [r, g, _] = adjusted(red, saturation(0.5));
    assert!(r > 192 && g < 64, "{r} {g}");
}

#[test]
fn saturation_is_as_exact_as_the_bytes_it_ends_in() {
    // The quick cube root against the exact one: every colour of a coarse
    // cube, at most one step of a byte apart from the exact OKLab.
    let exact = |pixel: [u8; 3], factor: f32| {
        let decode = |value: u8| {
            let encoded = f32::from(value) / 255.0;
            if encoded <= 0.04045 {
                encoded / 12.92
            } else {
                ((encoded + 0.055) / 1.055).powf(2.4)
            }
        };
        let [red, green, blue] = pixel.map(decode);
        let cones = [
            0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue,
            0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue,
            0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue,
        ]
        .map(f32::cbrt);
        let lightness = 0.210_454_26 * cones[0] + 0.793_617_8 * cones[1] - 0.004_072_047 * cones[2];
        let [long, medium, short] =
            cones.map(|root| (lightness + factor * (root - lightness)).powi(3));
        [
            4.076_741_7 * long - 3.307_711_6 * medium + 0.230_969_94 * short,
            -1.268_438 * long + 2.609_757_4 * medium - 0.341_319_38 * short,
            -0.004_196_086_3 * long - 0.703_418_6 * medium + 1.707_614_7 * short,
        ]
        .map(|linear: f32| {
            let linear = linear.clamp(0.0, 1.0);
            let encoded = if linear <= 0.003_130_8 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            (encoded * 255.0 + 0.5) as u8
        })
    };
    for red in (0..=255).step_by(15) {
        for green in (0..=255).step_by(15) {
            for blue in (0..=255).step_by(15) {
                let pixel = [red as u8, green as u8, blue as u8];
                let got = adjusted(
                    pixel,
                    Adjustments {
                        saturation: -0.5,
                        ..Adjustments::default()
                    },
                );
                let wanted = exact(pixel, 0.5);
                for channel in 0..3 {
                    assert!(
                        got[channel].abs_diff(wanted[channel]) <= 1,
                        "{pixel:?}: {got:?} for {wanted:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_large_picture_is_adjusted_as_a_small_one() {
    // Large enough for several threads; every pixel as when alone.
    let (width, height) = (1024, 512);
    let mut image = RgbImage {
        width,
        height,
        pixels: (0..width * height * 3)
            .map(|i| (i * 7 % 256) as u8)
            .collect(),
    };
    let before = image.clone();
    let edits = every_edit();
    edits.apply_adjustments(&mut image);
    for at in [0usize, 1023, 77_777, (width * height - 1) as usize] {
        let pixel = [0, 1, 2].map(|channel| before.pixels[at * 3 + channel]);
        let wanted = adjusted(pixel, edits.adjustments.expect("adjustments"));
        assert_eq!(image.pixels[at * 3..at * 3 + 3], wanted, "pixel {at}");
    }
}

#[test]
fn auto_stretches_a_flat_dark_picture() {
    let mut image = flat(100, 100, [40, 40, 40]);
    for (at, pixel) in image.pixels.chunks_exact_mut(3).enumerate() {
        pixel.fill(20 + (at % 100) as u8);
    }
    let auto = Adjustments::auto_enhance(&image);
    assert_eq!(auto.black_point, 20);
    assert_eq!(auto.white_point, 191, "at most a quarter of the range");
    assert!(auto.shadows > 0.0);
    // A picture using the whole range is all but left alone.
    let mut full = flat(256, 4, [0, 0, 0]);
    for (at, pixel) in full.pixels.chunks_exact_mut(3).enumerate() {
        pixel.fill((at % 256) as u8);
    }
    let auto = Adjustments::auto_enhance(&full);
    assert!(auto.black_point <= 2 && auto.white_point >= 253 && auto.shadows == 0.0);
    assert_eq!(intensities(&full), [4; 256]);
    // A pixel counts where the levels read it: at its brightest channel.
    assert_eq!(intensities(&flat(1, 1, [255, 0, 10]))[255], 1);
}

#[test]
fn a_crop_keeps_its_box_of_the_picture() {
    let mut image = flat(100, 80, [0, 0, 0]);
    image.pixels[(20 * 100 + 10) * 3] = 255;
    let edits = Edits {
        crop: Some(CropBox::new(10, 20, 29, 49)),
        ..Edits::default()
    };
    assert_eq!(edits.geometry_size(100, 80), (20, 30));
    let cropped = edits.apply_geometry(image);
    assert_eq!((cropped.width, cropped.height), (20, 30));
    assert_eq!(cropped.pixels[0], 255);
    assert_eq!(edits.point_to_geometry(100, 80, (10.0, 20.0)), (0.0, 0.0));
    // Kept inside the picture; nothing left is no crop.
    assert_eq!(
        CropBox::new(-5, -5, 500, 500).region(100, 80),
        Some((0, 0, 100, 80))
    );
    assert_eq!(CropBox::new(30, 0, 10, 40).region(100, 80), None);
    assert_eq!(CropBox::new(100, 0, 120, 40).region(100, 80), None);
}

/// `image` mirrored horizontally if `mirrored`, then turned
/// `quarter_turns` quarter turns clockwise.
fn turned_image(image: &RgbImage, mirrored: bool, quarter_turns: u8) -> RgbImage {
    let mut image = image.clone();
    let pixel = |image: &RgbImage, x: u32, y: u32| {
        let at = ((y * image.width + x) * 3) as usize;
        [image.pixels[at], image.pixels[at + 1], image.pixels[at + 2]]
    };
    if mirrored {
        let mut pixels = Vec::new();
        for y in 0..image.height {
            for x in 0..image.width {
                pixels.extend(pixel(&image, image.width - 1 - x, y));
            }
        }
        image.pixels = pixels;
    }
    for _ in 0..quarter_turns {
        let (width, height) = (image.height, image.width);
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                // Shown at (x, y), it was at (y, height - 1 - x).
                pixels.extend(pixel(&image, y, image.height - 1 - x));
            }
        }
        image = RgbImage {
            width,
            height,
            pixels,
        };
    }
    image
}

#[test]
fn edits_turned_with_the_picture_keep_the_same_part_of_it() {
    // Every pixel its own colour, two of them red enough to be fixed.
    let (width, height) = (40, 30);
    let mut image = flat(width, height, [0, 0, 0]);
    for (index, pixel) in image.pixels.chunks_exact_mut(3).enumerate() {
        pixel.copy_from_slice(&[40, (index % 251) as u8, (index / 251) as u8]);
    }
    for at in [(12 * width + 7) * 3, (12 * width + 8) * 3] {
        image.pixels[at as usize..at as usize + 3].copy_from_slice(&[250, 20, 20]);
    }
    let edits = Edits {
        red_eyes: vec![RedEye {
            center_x: 7,
            center_y: 12,
            radius: 3,
        }],
        crop: Some(CropBox::new(3, 5, 30, 20)),
        ..Edits::default()
    };
    let edited = edits.apply_geometry(image.clone());
    assert_ne!(edited, image);
    for mirrored in [false, true] {
        for quarter_turns in 0..4 {
            let turned = edits
                .clone()
                .turned(mirrored, quarter_turns, (width, height));
            assert_eq!(
                turned.apply_geometry(turned_image(&image, mirrored, quarter_turns)),
                turned_image(&edited, mirrored, quarter_turns),
                "mirrored {mirrored}, {quarter_turns} quarter turns"
            );
        }
    }

    // A straightening goes the other way in a mirror, and its crop is a
    // box of the canvas turned.
    let straightened = Edits {
        straighten_degrees: Some(5.0),
        crop: Some(CropBox::new(4, 6, 35, 25)),
        ..Edits::default()
    };
    let canvas = straightened.geometry_size(width, height);
    let quarter = straightened.clone().turned(false, 1, (width, height));
    assert_eq!(quarter.straighten_degrees, Some(5.0));
    assert_eq!(quarter.geometry_size(height, width), (canvas.1, canvas.0));
    let mirrored = straightened.clone().turned(true, 0, (width, height));
    assert_eq!(mirrored.straighten_degrees, Some(-5.0));
    assert_eq!(mirrored.geometry_size(width, height), canvas);
    let full = Edits {
        crop: None,
        ..straightened
    };
    let (canvas_width, _) = full.geometry_size(width, height);
    assert_eq!(
        mirrored.crop,
        Some(CropBox::new(
            canvas_width as i32 - 1 - 35,
            6,
            canvas_width as i32 - 1 - 4,
            25
        ))
    );
}

#[test]
fn straightening_turns_the_picture_clockwise_onto_a_larger_canvas() {
    let edits = Edits {
        straighten_degrees: Some(10.0),
        ..Edits::default()
    };
    // 4000 cos 10° + 3000 sin 10°, and 4000 sin 10° + 3000 cos 10°.
    assert_eq!(edits.geometry_size(4000, 3000), (4460, 3649));
    let other_way = Edits {
        straighten_degrees: Some(-10.0),
        ..Edits::default()
    };
    assert_eq!(other_way.geometry_size(4000, 3000), (4460, 3649));
    // The centre stays the centre; the top right corner goes down, to
    // the canvas's right side.
    assert_eq!(
        edits.point_to_geometry(4000, 3000, (2000.0, 1500.0)),
        (2230.0, 1824.5)
    );
    let (x, y) = edits.point_to_geometry(4000, 3000, (4000.0, 0.0));
    assert!(
        (x - 4460.0).abs() < 0.6 && (y - 694.6).abs() < 0.6,
        "{x} {y}"
    );
    for point in [(0.0, 0.0), (123.4, 2876.5), (4000.0, 3000.0)] {
        let there = edits.point_to_geometry(4000, 3000, point);
        let back = edits.point_from_geometry(4000, 3000, there);
        assert!((back.0 - point.0).abs() < 1e-6 && (back.1 - point.1).abs() < 1e-6);
    }
}

#[test]
fn a_straightened_picture_shows_each_pixel_where_its_point_goes() {
    let (width, height) = (101, 81);
    let mut image = flat(width, height, [40, 40, 40]);
    for y in 38..43 {
        for x in 88..93 {
            image.pixels[(y * width as usize + x) * 3] = 250;
        }
    }
    for (degrees, crop) in [(10.0, None), (-7.5, Some(CropBox::new(12, 9, 100, 80)))] {
        let edits = Edits {
            straighten_degrees: Some(degrees),
            crop,
            ..Edits::default()
        };
        let turned = edits.apply_geometry(image.clone());
        assert_eq!(
            (turned.width, turned.height),
            edits.geometry_size(width, height)
        );
        // The centre of the red square, by its weight.
        let (mut sum_x, mut sum_y, mut weight) = (0.0, 0.0, 0.0);
        for (at, pixel) in turned.pixels.chunks_exact(3).enumerate() {
            let red = f64::from(pixel[0].saturating_sub(pixel[1]));
            sum_x += red * ((at as u32 % turned.width) as f64 + 0.5);
            sum_y += red * ((at as u32 / turned.width) as f64 + 0.5);
            weight += red;
        }
        let wanted = edits.point_to_geometry(width, height, (90.5, 40.5));
        let found = (sum_x / weight, sum_y / weight);
        assert!(
            (found.0 - wanted.0).abs() < 0.1 && (found.1 - wanted.1).abs() < 0.1,
            "{degrees}: {found:?} for {wanted:?}"
        );
        // The canvas's corner, outside the photo, is black.
        if crop.is_none() {
            assert_eq!(turned.pixels[..3], [0, 0, 0]);
        }
    }
}

#[test]
fn a_red_eye_fix_takes_the_red_out_of_its_disc() {
    let mut image = flat(40, 40, [200, 30, 40]);
    // Skin next to the pupil: not red enough to be touched.
    image.pixels[(20 * 40 + 22) * 3..][..3].copy_from_slice(&[210, 160, 140]);
    let edits = Edits {
        red_eyes: vec![RedEye {
            center_x: 20,
            center_y: 20,
            radius: 5,
        }],
        ..Edits::default()
    };
    let fixed = edits.apply_geometry(image);
    let at = |x: usize, y: usize| fixed.pixels[(y * 40 + x) * 3..][..3].to_vec();
    assert_eq!(at(20, 20), [35, 30, 40]);
    assert_eq!(at(22, 20), [210, 160, 140]);
    assert_eq!(at(20, 26), [200, 30, 40], "outside the disc");
    assert_eq!(at(25, 20), [35, 30, 40], "its edge");
}
