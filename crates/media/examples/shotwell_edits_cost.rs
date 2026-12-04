// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Measures what rendering Shotwell's edits (#29) costs on a synthetic
//! 24 MP photo (6000 × 4000), against showing it unedited:
//!
//! ```sh
//! cargo run --release -p glister-media --example shotwell_edits_cost
//! ```
//!
//! Writes the photo to a temporary folder; reads nothing else. Each figure
//! is the median of several runs, in milliseconds of wall-clock time.

use std::path::Path;
use std::time::Instant;

use glister_media::metadata::Orientation;
use glister_media::{Edited, decode_picture, export::decode_copy};
use glister_shotwell_edits::{Edits, RgbImage};

const WIDTH: u32 = 6000;
const HEIGHT: u32 = 4000;
const RUNS: usize = 5;

/// What Shotwell stores for a photo straightened, cropped and adjusted.
const EDITS: &str = "[straighten]\nangle=2.5\n\n[crop]\nleft=300\ntop=250\nright=5899\nbottom=3949\n\n\
                     [adjustments]\nexpansion={ 10, 245 }\nshadows=8\nhighlights=-6\n\
                     temperature=3\ntint=-1\nsaturation=2\nexposure=1.5\ncontrast=2\n";

fn median(mut run: impl FnMut()) -> f64 {
    let mut times: Vec<f64> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[RUNS / 2]
}

/// Smooth gradients with fine texture, so the JPEG decodes at a realistic
/// cost.
fn pixels() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 3) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let noise = ((x * 7919 + y * 104_729) % 23) as u8;
            pixels.extend_from_slice(&[
                (x * 255 / WIDTH) as u8 ^ noise,
                (y * 255 / HEIGHT) as u8,
                ((x + y) % 256) as u8,
            ]);
        }
    }
    pixels
}

fn write_photo(path: &Path) {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 90)
        .encode(
            &pixels(),
            WIDTH as u16,
            HEIGHT as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .expect("encode");
    std::fs::write(path, jpeg).expect("write");
}

fn main() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("photo.jpg");
    write_photo(&path);
    let cancellable = gio::Cancellable::new();
    let edited = Edited::from_shotwell(EDITS, Orientation::Rotate90).expect("edits");
    let (edits, problems) = Edits::from_shotwell(EDITS);
    assert!(problems.is_empty());

    println!("24 MP JPEG, {RUNS} runs each, median (ms):");
    let viewer = median(|| {
        decode_picture(&path, &cancellable).expect("decode");
    });
    println!("  viewer, unedited (glycin, upright):         {viewer:8.1}");
    let viewer_edited = median(|| {
        edited.decode_picture(&path, &cancellable).expect("decode");
    });
    println!("  viewer, edited:                             {viewer_edited:8.1}");
    let thumbnail = median(|| {
        decode_copy(&path, &cancellable, Some(672)).expect("decode");
    });
    println!("  672 px copy, unedited (JPEG fast path):     {thumbnail:8.1}");
    let thumbnail_edited = median(|| {
        edited
            .decode_copy(&path, &cancellable, Some(672))
            .expect("decode");
    });
    println!("  672 px copy, edited:                        {thumbnail_edited:8.1}");

    // The edits alone, on pixels already decoded.
    let stored = RgbImage {
        width: WIDTH,
        height: HEIGHT,
        pixels: pixels(),
    };
    let straighten_only = Edits {
        straighten_degrees: edits.straighten_degrees,
        ..Edits::default()
    };
    let straighten = median(|| {
        straighten_only.apply_geometry(stored.clone());
    });
    println!("  straightening 2.5°:                         {straighten:8.1}");
    let geometry = median(|| {
        edits.apply_geometry(stored.clone());
    });
    println!("  straightening and crop:                     {geometry:8.1}");
    let cropped = edits.apply_geometry(stored.clone());
    let adjustments = median(|| {
        let mut image = cropped.clone();
        edits.apply_adjustments(&mut image);
    });
    println!(
        "  colour adjustments on {}x{}:            {adjustments:8.1}",
        cropped.width, cropped.height
    );
    println!(
        "  threads: {}",
        std::thread::available_parallelism().map_or(1, usize::from)
    );
}
