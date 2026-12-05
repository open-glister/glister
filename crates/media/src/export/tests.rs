// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Copies: their size, their orientation, and exactly the metadata given.

use std::path::{Path, PathBuf};

use super::*;
use crate::metadata::{
    CaptureModes, ExposureTime, ImageFormat, Orientation, PhotoMetadata, read_photo_metadata,
};
use crate::synthetic::{self, ifd0_tags, jpeg_segments};
use crate::thumbnail::fit_long_edge;

/// The EXIF IFD0 entry pointing to the GPS IFD.
const GPS_IFD_POINTER: u16 = 0x8825;
const APP1: u8 = 0xE1;

fn image(width: u32, height: u32) -> Thumbnail {
    Thumbnail {
        width,
        height,
        pixels: (0..width * height)
            .flat_map(|index| [(index % 251) as u8, (index / 7 % 256) as u8, 90])
            .collect(),
    }
}

fn full_metadata() -> CopyMetadata {
    CopyMetadata {
        captured: Some(CaptureTime {
            year: 2026,
            month: 11,
            day: 28,
            hour: 14,
            minute: 15,
            second: 22,
            nanosecond: 0,
            utc_offset_minutes: Some(-150),
        }),
        camera_make: Some("Google".into()),
        camera_model: Some("Pixel 9 Pro".into()),
        lens: Some("Main camera".into()),
        f_number: Some(1.68),
        exposure_time: Some(1.0 / 640.0),
        iso: Some(50),
        focal_length_mm: Some(6.9),
        focal_length_35mm: Some(24),
        gps: Some(GpsPosition {
            latitude: 48.858_37,
            longitude: -2.294_48,
            altitude_m: None,
        }),
        title: Some("Tom & Jerry <3".into()),
        comment: Some("Ciel dégagé".into()),
        keywords: vec!["Family".into(), "Tom & Jerry".into()],
        keyword_paths: vec!["Cartoons|Tom & Jerry".into(), "Family".into()],
    }
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("write");
    path
}

/// The EXIF block of a JPEG, without its `Exif\0\0` header.
fn exif_block_of(jpeg: &[u8]) -> Option<Vec<u8>> {
    jpeg_segments(jpeg)
        .into_iter()
        .find(|(marker, payload)| *marker == APP1 && payload.starts_with(b"Exif\0\0"))
        .map(|(_, payload)| payload[6..].to_vec())
}

/// The values of the array `namespace`:`name` in a JPEG's XMP packet,
/// read as XML.
fn xmp_array(jpeg: &[u8], namespace: &str, name: &str) -> Vec<String> {
    const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
    let (_, payload) = jpeg_segments(jpeg)
        .into_iter()
        .find(|(marker, payload)| *marker == APP1 && payload.starts_with(XMP_HEADER))
        .expect("an XMP packet");
    let text = std::str::from_utf8(&payload[XMP_HEADER.len()..]).expect("UTF-8");
    let document = roxmltree::Document::parse(text).expect("well-formed XML");
    document
        .descendants()
        .filter(|node| node.has_tag_name((namespace, name)))
        .flat_map(|property| property.descendants())
        .filter(|node| node.has_tag_name(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "li")))
        .filter_map(|item| item.text().map(str::to_owned))
        .collect()
}

#[test]
fn the_long_edge_fits_and_never_grows() {
    assert_eq!(fit_long_edge(3000, 2000, 2048), (2048, 1365));
    assert_eq!(fit_long_edge(2000, 3000, 2048), (1365, 2048));
    assert_eq!(fit_long_edge(800, 600, 2048), (800, 600));
    assert_eq!(fit_long_edge(4000, 10, 100), (100, 1));
}

#[test]
fn every_field_given_reads_back() {
    let dir = tempfile::tempdir().expect("temp dir");
    let metadata = full_metadata();
    let bytes = encode_copy(&image(64, 48), 90, Some(&metadata)).expect("encode");
    let read = read_photo_metadata(&write(dir.path(), "copy.jpg", &bytes)).expect("read");

    assert_eq!((read.width, read.height), (64, 48));
    assert_eq!(read.orientation, Orientation::Normal);
    assert_eq!(read.captured, metadata.captured);
    assert_eq!(read.camera_make.as_deref(), Some("Google"));
    assert_eq!(read.camera_model.as_deref(), Some("Pixel 9 Pro"));
    assert_eq!(read.lens.as_deref(), Some("Main camera"));
    assert_eq!(read.f_number, Some(1.68));
    assert_eq!(
        read.exposure_time,
        Some(ExposureTime {
            numerator: 1,
            denominator: 640
        })
    );
    assert_eq!(read.iso, Some(50));
    assert_eq!(read.focal_length_mm, Some(6.9));
    assert_eq!(read.focal_length_35mm, Some(24));
    let gps = read.gps.expect("the position given is written");
    assert!((gps.latitude - 48.858_37).abs() < 1e-6 && (gps.longitude + 2.294_48).abs() < 1e-6);
    assert_eq!(read.title.as_deref(), Some("Tom & Jerry <3"));
    assert_eq!(read.comment.as_deref(), Some("Ciel dégagé"));
    assert_eq!(
        xmp_array(&bytes, NS_DC, "subject"),
        ["Family", "Tom & Jerry"]
    );
    assert_eq!(
        xmp_array(&bytes, NS_LIGHTROOM, "hierarchicalSubject"),
        ["Cartoons|Tom & Jerry", "Family"]
    );
    let exif = exif_block_of(&bytes).expect("an EXIF block");
    assert!(ifd0_tags(&exif).contains(&GPS_IFD_POINTER));
}

#[test]
fn the_xmp_packet_is_there_only_for_a_title_or_keywords() {
    let xmp_segments = |metadata: &CopyMetadata| {
        let bytes = encode_copy(&image(16, 16), 90, Some(metadata)).expect("encode");
        jpeg_segments(&bytes)
            .into_iter()
            .filter(|(marker, payload)| {
                *marker == APP1 && payload.starts_with(b"http://ns.adobe.com/xap/1.0/\0")
            })
            .count()
    };
    let keywords_only = CopyMetadata {
        keywords: vec!["Family".into()],
        keyword_paths: vec!["Family".into()],
        ..CopyMetadata::default()
    };
    assert_eq!(xmp_segments(&keywords_only), 1);
    let bytes = encode_copy(&image(16, 16), 90, Some(&keywords_only)).expect("encode");
    assert_eq!(xmp_array(&bytes, NS_DC, "subject"), ["Family"]);
    assert_eq!(xmp_segments(&CopyMetadata::default()), 0);
}

#[test]
fn without_a_position_there_is_no_gps_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let metadata = CopyMetadata {
        gps: None,
        ..full_metadata()
    };
    let bytes = encode_copy(&image(64, 48), 90, Some(&metadata)).expect("encode");
    let read = read_photo_metadata(&write(dir.path(), "copy.jpg", &bytes)).expect("read");

    assert_eq!(read.gps, None);
    assert_eq!(read.captured, metadata.captured);
    let exif = exif_block_of(&bytes).expect("an EXIF block");
    let tags = ifd0_tags(&exif);
    assert!(tags.contains(&Tag::Orientation.number()), "{tags:x?}");
    assert!(!tags.contains(&GPS_IFD_POINTER), "{tags:x?}");
}

#[test]
fn without_metadata_only_the_jfif_header_and_the_pixels_remain() {
    let bytes = encode_copy(&image(64, 48), 90, None).expect("encode");
    let markers: Vec<u8> = jpeg_segments(&bytes)
        .iter()
        .map(|(marker, _)| *marker)
        .collect();

    // APP0 (JFIF), then only what decoding needs: tables, frame, scan.
    assert_eq!(markers.first(), Some(&0xE0), "{markers:x?}");
    assert!(
        markers[1..]
            .iter()
            .all(|marker| matches!(marker, 0xDB | 0xC0 | 0xC4 | 0xDA)),
        "{markers:x?}"
    );
}

#[test]
fn exposure_times_keep_the_form_cameras_write() {
    let written = |seconds| match exposure_time(seconds) {
        Value::Rational(rationals) => (rationals[0].num, rationals[0].denom),
        _ => unreachable!(),
    };
    assert_eq!(written(1.0 / 640.0), (1, 640));
    assert_eq!(written(1.0 / 3.0), (1, 3));
    assert_eq!(written(2.5), (25, 10));
    assert_eq!(written(0.7), (700_000, 1_000_000));
}

#[test]
fn a_side_beyond_jpeg_limits_is_refused() {
    let wide = Thumbnail {
        width: 70_000,
        height: 1,
        pixels: vec![0; 70_000 * 3],
    };
    assert!(matches!(
        encode_copy(&wide, 90, None),
        Err(EncodeError::TooLarge { width: 70_000, .. })
    ));
}

fn photo_metadata(orientation: Orientation) -> PhotoMetadata {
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

/// Left half red, right half blue.
fn halves(width: u16, height: u16) -> Vec<u8> {
    (0..u32::from(width) * u32::from(height))
        .flat_map(|index| {
            if index % u32::from(width) < u32::from(width) / 2 {
                [220, 20, 20]
            } else {
                [20, 20, 220]
            }
        })
        .collect()
}

#[test]
fn a_copy_is_upright_and_resized_through_either_decoder() {
    let dir = tempfile::tempdir().expect("temp dir");
    // Stored 400 × 200, shown rotated 90° clockwise: 200 × 400, the red
    // half on top.
    let jpeg = synthetic::jpeg(
        &halves(400, 200),
        400,
        200,
        &photo_metadata(Orientation::Rotate90),
        None,
    )
    .expect("encode");
    let jpeg = write(dir.path(), "rotated.jpg", &jpeg);
    let png = synthetic::png(
        &halves(400, 200),
        400,
        200,
        &photo_metadata(Orientation::Normal),
    )
    .expect("encode");
    let png = write(dir.path(), "plain.png", &png);
    let cancellable = gio::Cancellable::new();

    let full = decode_copy(&jpeg, &cancellable, None).expect("decode");
    assert_eq!((full.width, full.height), (200, 400));
    let pixel = |image: &Thumbnail, x: u32, y: u32| {
        let at = ((y * image.width + x) * 3) as usize;
        [image.pixels[at], image.pixels[at + 2]]
    };
    let (top, bottom) = (pixel(&full, 100, 50), pixel(&full, 100, 350));
    assert!(top[0] > 150 && top[1] < 80, "red on top: {top:?}");
    assert!(bottom[1] > 150 && bottom[0] < 80, "blue below: {bottom:?}");

    let small = decode_copy(&jpeg, &cancellable, Some(100)).expect("decode");
    assert_eq!((small.width, small.height), (50, 100));
    let larger = decode_copy(&jpeg, &cancellable, Some(1000)).expect("decode");
    assert_eq!((larger.width, larger.height), (200, 400), "never upscaled");
    let png = decode_copy(&png, &cancellable, Some(100)).expect("decode");
    assert_eq!((png.width, png.height), (100, 50));
}
