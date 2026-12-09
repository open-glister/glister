// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The signature against synthetic scenes: copies of a picture (resized,
//! recompressed) match it, the next frame of a burst does not.

use jpeg_encoder::{ColorType, Encoder};

use super::*;
use crate::metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata};
use crate::thumbnail::{fit_long_edge, resample};

/// How many scenes each property is checked on.
const SCENES: u64 = 16;

/// A small deterministic generator (xorshift64*).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `0.0..1.0`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1_u64 << 24) as f32
    }
}

/// An ellipse of one colour.
#[derive(Clone, Copy)]
struct Shape {
    centre: (f32, f32),
    radii: (f32, f32),
    colour: [f32; 3],
}

/// A scene: a sky and ground in gradients, a few shapes, and the subject,
/// in fractions of the frame.
struct Scene {
    horizon: f32,
    sky: [f32; 3],
    ground: [f32; 3],
    shapes: Vec<Shape>,
    subject: Shape,
}

impl Scene {
    fn new(seed: u64) -> Self {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let colour = |random: &mut Random| {
            [
                40.0 + 180.0 * random.unit(),
                40.0 + 180.0 * random.unit(),
                40.0 + 180.0 * random.unit(),
            ]
        };
        let shapes = (0..6)
            .map(|_| Shape {
                centre: (random.unit(), 0.2 + 0.7 * random.unit()),
                radii: (0.04 + 0.12 * random.unit(), 0.04 + 0.12 * random.unit()),
                colour: colour(&mut random),
            })
            .collect();
        Self {
            horizon: 0.35 + 0.3 * random.unit(),
            sky: colour(&mut random),
            ground: colour(&mut random),
            shapes,
            subject: Shape {
                centre: (0.3 + 0.4 * random.unit(), 0.45 + 0.2 * random.unit()),
                radii: (0.08, 0.2),
                colour: colour(&mut random),
            },
        }
    }

    /// The scene as a camera at `shift` (fractions of the frame) sees it,
    /// with the subject moved by `moved` across, `width × height` pixels
    /// with sensor noise drawn from `noise`.
    fn render(&self, width: u32, height: u32, shift: f32, moved: f32, noise: u64) -> Thumbnail {
        let mut random = Random(noise | 1);
        let subject = Shape {
            centre: (self.subject.centre.0 + moved, self.subject.centre.1),
            ..self.subject
        };
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let u = (x as f32 + 0.5) / width as f32 + shift;
                let v = (y as f32 + 0.5) / height as f32 + shift / 2.0;
                let (base, light) = if v < self.horizon {
                    (self.sky, 1.2 - 0.5 * v / self.horizon)
                } else {
                    (self.ground, 0.7 + 0.3 * (v - self.horizon))
                };
                let mut colour = base.map(|channel| channel * light);
                for shape in self.shapes.iter().chain(std::iter::once(&subject)) {
                    let (dx, dy) = (
                        (u - shape.centre.0) / shape.radii.0,
                        (v - shape.centre.1) / shape.radii.1,
                    );
                    if dx * dx + dy * dy <= 1.0 {
                        colour = shape.colour;
                    }
                }
                for channel in colour {
                    let grain = (random.unit() - 0.5) * 12.0;
                    pixels.push((channel + grain).clamp(0.0, 255.0) as u8);
                }
            }
        }
        Thumbnail {
            width,
            height,
            pixels,
        }
    }
}

/// A 900 × 600 photo of `scene`.
fn photo(scene: &Scene) -> Thumbnail {
    scene.render(900, 600, 0.0, 0.0, 1)
}

/// The next frame of a burst: the camera moved by `shift` and the subject
/// by `moved` (fractions of the frame), with other sensor noise.
fn next_frame(scene: &Scene, shift: f32, moved: f32) -> Thumbnail {
    scene.render(900, 600, shift, moved, 2)
}

fn resized(image: &Thumbnail, long_edge: u32) -> Thumbnail {
    let (width, height) = fit_long_edge(image.width, image.height, long_edge);
    resample(&image.pixels, image.width, image.height, width, height)
}

fn jpeg(image: &Thumbnail, quality: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    Encoder::new(&mut bytes, quality)
        .encode(
            &image.pixels,
            image.width as u16,
            image.height as u16,
            ColorType::Rgb,
        )
        .expect("encode");
    bytes
}

fn recompressed(image: &Thumbnail, quality: u8) -> Thumbnail {
    crate::thumbnail::decode(&jpeg(image, quality)).expect("decode")
}

/// The largest cell difference between `a` and `b`.
fn difference(a: &Signature, b: &Signature) -> u8 {
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

/// For each scene, whether what `variant` makes of its photo matches the
/// photo, with the largest cell difference.
fn compared(variant: impl Fn(&Scene, &Thumbnail) -> Thumbnail) -> Vec<(bool, u8)> {
    (0..SCENES)
        .map(|seed| {
            let scene = Scene::new(seed);
            let original = photo(&scene);
            let (a, b) = (
                signature_of(&original),
                signature_of(&variant(&scene, &original)),
            );
            (signatures_match(&a, &b), difference(&a, &b))
        })
        .collect()
}

#[test]
fn resized_copies_match() {
    for long_edge in [300, 160, 64] {
        let compared = compared(|_, original| resized(original, long_edge));
        assert!(
            compared.iter().all(|(matched, _)| *matched),
            "{long_edge} px: {compared:?}"
        );
    }
}

#[test]
fn recompressed_copies_match() {
    for quality in [50, 30] {
        let compared = compared(|_, original| recompressed(original, quality));
        assert!(
            compared.iter().all(|(matched, _)| *matched),
            "quality {quality}: {compared:?}"
        );
    }
    // Smaller and recompressed, as a messenger sends it.
    let compared = compared(|_, original| recompressed(&resized(original, 160), 30));
    assert!(compared.iter().all(|(matched, _)| *matched), "{compared:?}");
}

#[test]
fn the_next_frame_of_a_burst_does_not_match() {
    for (shift, moved) in [(0.0, 0.01), (0.003, 0.02), (0.005, 0.04)] {
        let compared = compared(|scene, _| next_frame(scene, shift, moved));
        assert!(
            compared.iter().all(|(matched, _)| !*matched),
            "camera {shift}, subject {moved}: {compared:?}"
        );
    }
}

#[test]
fn another_picture_does_not_match() {
    for seed in 0..SCENES {
        let a = signature_of(&photo(&Scene::new(seed)));
        let b = signature_of(&photo(&Scene::new(seed + SCENES)));
        assert!(!signatures_match(&a, &b), "scene {seed}");
    }
}

#[test]
fn a_file_and_its_thumbnail_match_through_the_decoders() {
    let dir = tempfile::tempdir().expect("dir");
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 0,
        height: 0,
        orientation: Orientation::Normal,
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
    };
    let scene = Scene::new(7);
    let original = photo(&scene);
    let small = resized(&original, 160);
    let jpeg_file = |name: &str, image: &Thumbnail| {
        let path = dir.path().join(name);
        let bytes = crate::synthetic::jpeg(
            &image.pixels,
            image.width as u16,
            image.height as u16,
            &metadata,
            None,
        )
        .expect("jpeg");
        std::fs::write(&path, bytes).expect("write");
        path
    };
    let full = jpeg_file("full.jpg", &original);
    let thumbnail = jpeg_file("small.jpg", &small);
    let burst = jpeg_file("burst.jpg", &next_frame(&scene, 0.003, 0.02));
    let png = dir.path().join("small.png");
    let png_bytes =
        crate::synthetic::png(&small.pixels, small.width, small.height, &metadata).expect("png");
    std::fs::write(&png, png_bytes).expect("write");

    let cancellable = gio::Cancellable::new();
    let signature = |path: &Path| picture_signature(path, &cancellable).expect("signature");
    let original = signature(&full);
    assert!(signatures_match(&original, &signature(&thumbnail)));
    // Through glycin's sandbox: the same.
    assert!(signatures_match(&original, &signature(&png)));
    assert!(!signatures_match(&original, &signature(&burst)));

    // In the library, a JPEG is signed from its original and nothing is
    // cached; any other picture from its thumbnail, cached for the grid.
    let thumbnails = ThumbnailCache::new(dir.path().join("cache"));
    let signed = |key: &str, path: &Path| {
        photo_signature(&thumbnails, key, path, &cancellable).expect("signature")
    };
    assert_eq!(signed("jpeg", &full), original);
    assert!(!thumbnails.path_for("jpeg").exists());
    assert!(signatures_match(&original, &signed("png", &png)));
    assert!(thumbnails.path_for("png").exists());
}

#[test]
fn cells_share_the_pixels_on_their_boundaries() {
    for (pixels, cells) in [(16, 16), (17, 16), (64, 16), (5, 16), (1000, 16)] {
        let weights = cell_weights(pixels, cells);
        assert_eq!(weights.len(), cells);
        let mut per_pixel = vec![0.0_f32; pixels];
        for cell in &weights {
            let total: f32 = cell.iter().map(|(_, weight)| weight).sum();
            assert!((total - 1.0).abs() < 1e-4, "{pixels} into {cells}: {total}");
            for &(pixel, weight) in cell {
                per_pixel[pixel] += weight;
            }
        }
        let expected = cells as f32 / pixels as f32;
        assert!(
            per_pixel
                .iter()
                .all(|share| (share - expected).abs() < 1e-4)
        );
    }
}

#[test]
fn a_plain_picture_has_plain_cells() {
    let grey = Thumbnail {
        width: 37,
        height: 23,
        pixels: vec![100; 37 * 23 * 3],
    };
    assert_eq!(signature_of(&grey), [100; SIGNATURE_BYTES]);
}

/// `image` as the thumbnail cache gives it back: at the cached size,
/// through its JPEG.
fn cached(image: &Thumbnail) -> Thumbnail {
    let dir = tempfile::tempdir().expect("dir");
    let cache = crate::ThumbnailCache::new(dir.path().to_path_buf());
    let fingerprint = crate::SourceFingerprint {
        size: 1,
        mtime_ns: 1,
        edits: None,
    };
    let (width, height) = crate::thumbnail::fit(
        image.width,
        image.height,
        crate::thumbnail::THUMBNAIL_SHORT_EDGE,
    );
    let small = resample(&image.pixels, image.width, image.height, width, height);
    cache.store("item", fingerprint, &small).expect("store");
    cache.load("item", fingerprint).expect("load")
}

/// Duplicates signs a picture other than a JPEG from its cached thumbnail
/// (`ThumbnailCache::unedited_picture`): 1 level from its original's
/// signature in every scene, so a messenger's copy still matches it and
/// the next frame of a burst still does not.
#[test]
fn a_cached_thumbnail_signs_as_its_original() {
    let compared = compared(|_, original| cached(original));
    assert!(compared.iter().all(|(_, by)| *by <= 1), "{compared:?}");
    for seed in 0..SCENES {
        let scene = Scene::new(seed);
        let thumbnail = signature_of(&cached(&photo(&scene)));
        let messenger = signature_of(&recompressed(&resized(&photo(&scene), 160), 30));
        assert!(signatures_match(&thumbnail, &messenger), "scene {seed}");
        let burst = signature_of(&next_frame(&scene, 0.0, 0.01));
        assert!(!signatures_match(&thumbnail, &burst), "scene {seed}");
    }
}
