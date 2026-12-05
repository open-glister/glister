// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The fast path against glycin, the reference decoder.

use std::path::{Path, PathBuf};

use jpeg_encoder::{ColorType, Encoder};

use super::*;
use crate::metadata::{CaptureModes, ImageFormat, PhotoMetadata};
use crate::synthetic;
use crate::thumbnail::{Fit, THUMBNAIL_SHORT_EDGE, decode_in_sandbox};

/// The size of a cached thumbnail.
const THUMBNAIL: Fit = Fit::ShortEdge(THUMBNAIL_SHORT_EDGE);

/// Smooth, asymmetric content: waves of different periods along x and y
/// and a diagonal ramp, so any wrong orientation shows.
fn pixels(width: u16, height: u16) -> Vec<u8> {
    let (width, height) = (usize::from(width), usize::from(height));
    (0..width * height)
        .flat_map(|index| {
            let (x, y) = ((index % width) as f32, (index / width) as f32);
            [
                (128.0 + 100.0 * (x / 23.0).sin()) as u8,
                (128.0 + 100.0 * (y / 37.0).cos()) as u8,
                ((x + 2.0 * y) * 255.0 / (width + 2 * height) as f32) as u8,
            ]
        })
        .collect()
}

fn metadata(orientation: Orientation) -> PhotoMetadata {
    PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 0,
        height: 0,
        orientation,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    }
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write photo");
    path
}

/// The largest mean signed difference of a channel (a colour shift), and
/// the PSNR in dB (any other difference).
fn difference(fast: &Thumbnail, reference: &Thumbnail) -> (f64, f64) {
    assert_eq!(
        (fast.width, fast.height),
        (reference.width, reference.height),
        "same displayed size"
    );
    let (mut signed, mut squared) = ([0_i64; 3], 0_u64);
    for (index, (a, b)) in fast.pixels.iter().zip(&reference.pixels).enumerate() {
        let delta = i64::from(*a) - i64::from(*b);
        signed[index % 3] += delta;
        squared += delta.unsigned_abs().pow(2);
    }
    let count = fast.pixels.len() as f64;
    let shift = signed
        .iter()
        .map(|sum| (*sum as f64 * 3.0 / count).abs())
        .fold(0.0, f64::max);
    let mse = squared as f64 / count;
    let psnr = if mse == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (255.0 * 255.0 / mse).log10()
    };
    (shift, psnr)
}

/// Glycin's thumbnail-sized decode, the reference.
fn glycin(path: &Path) -> Thumbnail {
    decode_in_sandbox(path, &gio::Cancellable::new(), Some(THUMBNAIL)).expect("glycin decodes")
}

/// Smaller than a thumbnail: decoded at full size, no resampling.
#[test]
fn small_photo_matches_glycin_in_every_orientation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let rgb = pixels(320, 240);
    for value in 1..=8 {
        let orientation = Orientation::from_exif(value).expect("valid");
        let bytes = synthetic::jpeg(&rgb, 320, 240, &metadata(orientation), None).expect("encode");
        let path = write(dir.path(), &format!("{value}.jpg"), &bytes);
        let fast = decode(&bytes, THUMBNAIL).expect("fast path accepts it");
        let (shift, psnr) = difference(&fast, &glycin(&path));
        assert!(
            shift <= 0.5 && psnr >= 40.0,
            "{orientation:?}: shift {shift:.2}, PSNR {psnr:.1} dB"
        );
    }
}

#[test]
fn scaled_thumbnail_matches_glycin() {
    let dir = tempfile::tempdir().expect("temp dir");
    // 2400 × 1600 decodes at 1/2 (1200 × 800), then resamples to 672 × 448.
    let bytes = synthetic::jpeg(
        &pixels(2400, 1600),
        2400,
        1600,
        &metadata(Orientation::Rotate90),
        None,
    )
    .expect("encode");
    let path = write(dir.path(), "large.jpg", &bytes);
    let fast = decode(&bytes, THUMBNAIL).expect("fast path accepts it");
    assert_eq!((fast.width, fast.height), (448, 672));
    let (shift, psnr) = difference(&fast, &glycin(&path));
    assert!(
        shift <= 0.5 && psnr >= 38.0,
        "shift {shift:.2}, PSNR {psnr:.1} dB"
    );
}

#[test]
fn icc_profile_is_converted_to_srgb_like_glycin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let profile = moxcms::ColorProfile::new_display_p3()
        .encode()
        .expect("encode profile");
    let rgb = pixels(320, 240);
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 90);
    encoder.add_icc_profile(&profile).expect("add profile");
    encoder
        .encode(&rgb, 320, 240, ColorType::Rgb)
        .expect("encode");
    let path = write(dir.path(), "p3.jpg", &bytes);
    let fast = decode(&bytes, THUMBNAIL).expect("fast path accepts it");
    let (shift, psnr) = difference(&fast, &glycin(&path));
    assert!(
        shift <= 0.5 && psnr >= 40.0,
        "shift {shift:.2}, PSNR {psnr:.1} dB"
    );
    // The conversion did happen: Display P3 values are not sRGB values.
    let unconverted = Thumbnail {
        width: 320,
        height: 240,
        pixels: rgb,
    };
    let (shift, _) = difference(&fast, &unconverted);
    assert!(shift > 2.0, "converted: colours shifted by {shift:.2}");
}

#[test]
fn declines_what_glycin_handles_instead() {
    let dir = tempfile::tempdir().expect("temp dir");
    let grey: Vec<u8> = (0..64 * 48).map(|index| (index % 256) as u8).collect();
    let mut bytes = Vec::new();
    Encoder::new(&mut bytes, 90)
        .encode(&grey, 64, 48, ColorType::Luma)
        .expect("encode");
    assert!(
        decode(&bytes, THUMBNAIL).is_none(),
        "greyscale goes to glycin"
    );
    // Still decoded, by glycin.
    let path = write(dir.path(), "grey.jpg", &bytes);
    let image = crate::decode_photo(&path, &gio::Cancellable::new()).expect("glycin decodes it");
    assert_eq!((image.width, image.height), (64, 48));

    let cmyk = vec![40; 64 * 48 * 4];
    let mut bytes = Vec::new();
    Encoder::new(&mut bytes, 90)
        .encode(&cmyk, 64, 48, ColorType::Cmyk)
        .expect("encode");
    assert!(decode(&bytes, THUMBNAIL).is_none(), "CMYK goes to glycin");

    let mut broken = vec![0xFF, 0xD8, 0xFF, 0xE0];
    broken.extend((0..4096_u32).map(|index| (index * 7919 % 251) as u8));
    assert!(
        decode(&broken, THUMBNAIL).is_none(),
        "broken JPEG goes to glycin"
    );
    assert!(
        decode(b"\x89PNG\r\n\x1a\n", THUMBNAIL).is_none(),
        "not a JPEG"
    );
}

/// The cached thumbnail from the fast path against glycin's, on about 400
/// photos sampled evenly from `test-library/` (`cargo xtask test-library`)
/// and every photo in `test-images/` (`cargo xtask fetch-models`).
///
/// Tolerance: the cache stores thumbnails as JPEG q75, which alone costs
/// 31–36 dB PSNR against the decoded thumbnail (measured on the synthetic
/// library, median 35.8 dB): the decoders may differ by less, and must not
/// shift colours (each channel's mean difference within half a level).
#[test]
#[ignore = "needs the synthetic library or the public test photos"]
fn thumbnails_match_glycin_on_the_test_photos() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut library = Vec::new();
    collect(&root.join("test-library"), &mut library);
    library.sort();
    let step = library.len().div_ceil(400).max(1);
    let mut files: Vec<PathBuf> = library.into_iter().step_by(step).collect();
    collect(&root.join("test-images"), &mut files);
    assert!(!files.is_empty(), "no test photos: see the doc comment");
    let (mut worst_shift, mut worst_psnr, mut declined) = (0.0, f64::INFINITY, 0);
    for path in &files {
        let bytes = std::fs::read(path).expect("read photo");
        let Some(fast) = decode(&bytes, THUMBNAIL) else {
            declined += 1;
            continue;
        };
        let (shift, psnr) = difference(&fast, &glycin(path));
        assert!(
            shift <= 0.5 && psnr >= 33.0,
            "{}: shift {shift:.2}, PSNR {psnr:.1} dB",
            path.display()
        );
        worst_shift = f64::max(worst_shift, shift);
        worst_psnr = f64::min(worst_psnr, psnr);
    }
    println!(
        "{} compared, {declined} declined; worst shift {worst_shift:.2}, worst PSNR {worst_psnr:.1} dB",
        files.len() - declined
    );
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            collect(&path, files);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("jpg"))
        {
            files.push(path);
        }
    }
}
