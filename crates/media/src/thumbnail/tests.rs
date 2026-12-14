// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Colours a file states by CICP reach every glycin reading path in sRGB
//! (#118): thumbnails, the viewer, exported copies and what edits apply to.

use std::borrow::Cow;
use std::path::Path;

use super::{
    PACKED_FORMATS, decode_frame, decode_photo, decode_picture, decode_stored, render_photo,
    srgb_rows,
};
use crate::PictureFormat;

/// A 1 × 1 PNG of `pixel`, RGB or RGBA, its colours stated by `cicp`.
fn png(pixel: &[u8], cicp: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 1, 1);
    encoder.set_color(match pixel.len() {
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    });
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("header");
    if let Some(cicp) = cicp {
        writer.write_chunk(png::chunk::cICP, &cicp).expect("cICP");
    }
    writer.write_image_data(pixel).expect("pixels");
    writer.finish().expect("PNG");
    out
}

/// Within one level of `expected`: `moxcms` rounds through fixed point.
fn assert_near(actual: &[u8], expected: &[u8], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}");
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(&actual, &expected)| actual.abs_diff(expected) <= 1),
        "{what}: {actual:?}, expected {expected:?}"
    );
}

/// The pixel (128, 64, 32) in a colour encoding.
struct Encoding {
    name: &'static str,
    cicp: Option<[u8; 4]>,
    /// The sRGB it shows (`docs/research/edit-engine.md`; GDK's own
    /// conversion gives the same).
    shown: [u8; 3],
}

const ENCODINGS: [Encoding; 5] = [
    Encoding {
        name: "no cICP",
        cicp: None,
        shown: [128, 64, 32],
    },
    Encoding {
        name: "sRGB",
        cicp: Some([1, 13, 0, 1]),
        shown: [128, 64, 32],
    },
    Encoding {
        name: "Display P3",
        cicp: Some([12, 13, 0, 1]),
        shown: [138, 59, 21],
    },
    Encoding {
        name: "linear sRGB",
        cicp: Some([1, 8, 0, 1]),
        shown: [188, 137, 99],
    },
    // Left as decoded, not darkened (`srgb_transform`).
    Encoding {
        name: "BT.2100 PQ",
        cicp: Some([9, 16, 0, 1]),
        shown: [128, 64, 32],
    },
];

fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(format!("{name}.png"));
    std::fs::write(&path, bytes).expect("write sample");
    path
}

#[test]
fn every_reading_path_shows_a_cicp_picture_in_srgb() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let cancellable = gio::Cancellable::new();
    for Encoding { name, cicp, shown } in ENCODINGS {
        let path = write(dir.path(), name, &png(&[128, 64, 32], cicp));
        let thumbnail = render_photo(&path, &cancellable).expect(name);
        assert_near(&thumbnail.pixels, &shown, &format!("{name} thumbnail"));
        let photo = decode_photo(&path, &cancellable).expect(name);
        assert_near(&photo.pixels, &shown, &format!("{name} photo"));
        let stored = decode_stored(&path, &cancellable).expect(name);
        assert_near(&stored.pixels, &shown, &format!("{name} stored"));
        let picture = decode_picture(&path, &cancellable).expect(name);
        assert_eq!(picture.format, PictureFormat::Rgb8, "{name}");
        assert_near(&picture.bytes[..3], &shown, &format!("{name} viewer"));
    }
}

#[test]
fn transparent_pixels_convert_their_colour_before_their_alpha_is_used() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let cancellable = gio::Cancellable::new();
    let path = write(
        dir.path(),
        "half-transparent Display P3",
        &png(&[128, 64, 32, 128], Some([12, 13, 0, 1])),
    );
    // (138, 59, 21) premultiplied by 128 / 255, as GDK converts it.
    let picture = decode_picture(&path, &cancellable).expect("viewer");
    assert_eq!(picture.format, PictureFormat::Rgba8Premultiplied);
    assert_near(&picture.bytes[..4], &[69, 30, 11, 128], "viewer");
    // (138, 59, 21) over the grey backdrop, half and half.
    let photo = decode_photo(&path, &cancellable).expect("photo");
    assert_near(&photo.pixels, &[133, 93, 74], "photo");
}

#[test]
fn an_srgb_frame_is_read_in_the_decoders_own_memory() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let cancellable = gio::Cancellable::new();
    for Encoding { name, cicp, .. } in &ENCODINGS[..2] {
        let path = write(dir.path(), name, &png(&[128, 64, 32], *cicp));
        let frame = decode_frame(&path, &cancellable, None, PACKED_FORMATS, true).expect(name);
        assert!(matches!(srgb_rows(&frame), Cow::Borrowed(_)), "{name}");
    }
}
