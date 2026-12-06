// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Every format Glister imports ([`synthetic::format_samples`]) through
//! every reading path: metadata, thumbnail, viewer and export. The glycin
//! loaders come with the system: a format none of them is configured for
//! is not decoded here, and the test says so instead of failing.

use std::path::{Path, PathBuf};

use crate::export::{CopyMetadata, decode_copy, encode_copy};
use crate::metadata::{ImageFormat, read_photo_metadata};
use crate::synthetic::{self, FormatSample, SAMPLE_CAPTURED};
use crate::thumbnail::{THUMBNAIL_SHORT_EDGE, fit, render_photo};
use crate::{PictureFormat, decode_picture};

fn mime_type(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Png => "image/png",
        ImageFormat::Tiff => "image/tiff",
        ImageFormat::Heif => "image/heif",
        ImageFormat::Avif => "image/avif",
        ImageFormat::Webp => "image/webp",
        ImageFormat::Bmp => "image/bmp",
        ImageFormat::Gif => "image/gif",
        ImageFormat::Jxl => "image/jxl",
    }
}

/// Each sample written to `dir` as `photo.<extension>`.
fn written(dir: &Path) -> Vec<(FormatSample, PathBuf)> {
    synthetic::format_samples()
        .expect("samples")
        .into_iter()
        .map(|sample| {
            let path = dir.join(format!("photo.{}", sample.extension));
            std::fs::write(&path, &sample.bytes).expect("write sample");
            (sample, path)
        })
        .collect()
}

fn is_red(rgb: &[u8]) -> bool {
    rgb[0] > 150 && rgb[2] < 100
}

fn is_blue(rgb: &[u8]) -> bool {
    rgb[2] > 150 && rgb[0] < 100
}

/// Whether `pixel(x, y)` shows the sample as displayed: red on top and
/// blue below after the quarter turn, else red left and blue right.
fn shows_upright(
    sample: &FormatSample,
    (width, height): (u32, u32),
    pixel: impl Fn(u32, u32) -> [u8; 3],
) -> bool {
    let (first, second) = if sample.exif {
        (pixel(width / 2, 2), pixel(width / 2, height - 3))
    } else {
        (pixel(2, height / 2), pixel(width - 3, height / 2))
    };
    is_red(&first) && is_blue(&second)
}

#[test]
fn every_format_states_its_size_orientation_and_capture_time() {
    let dir = tempfile::tempdir().expect("temporary folder");
    for (sample, path) in written(dir.path()) {
        let metadata = read_photo_metadata(&path).expect(sample.extension);
        assert_eq!(metadata.format, sample.format, "{}", sample.extension);
        assert_eq!(
            metadata.display_size(),
            sample.displayed,
            "{}",
            sample.extension
        );
        assert_eq!(
            metadata.captured,
            sample.exif.then_some(SAMPLE_CAPTURED),
            "{}",
            sample.extension
        );
    }
}

#[test]
fn every_format_decodes_upright_for_thumbnails_the_viewer_and_export() {
    let loaders: Vec<String> =
        futures_lite::future::block_on(glycin::Loader::supported_mime_types())
            .iter()
            .map(|mime_type| mime_type.as_str().to_owned())
            .collect();
    let dir = tempfile::tempdir().expect("temporary folder");
    let cancellable = gio::Cancellable::new();
    for (sample, path) in written(dir.path()) {
        let name = sample.extension;
        let mime_type = mime_type(sample.format);
        if !loaders.iter().any(|loader| loader == mime_type) {
            eprintln!("{name}: not decoded, no glycin loader for {mime_type} on this system");
            continue;
        }
        let (width, height) = sample.displayed;

        let thumbnail = render_photo(&path, &cancellable).expect(name);
        let size = (thumbnail.width, thumbnail.height);
        assert_eq!(size, fit(width, height, THUMBNAIL_SHORT_EDGE), "{name}");
        let pixel = |x: u32, y: u32| {
            let at = ((y * thumbnail.width + x) * 3) as usize;
            [
                thumbnail.pixels[at],
                thumbnail.pixels[at + 1],
                thumbnail.pixels[at + 2],
            ]
        };
        // A GIF shows its first frame, not the negative after it.
        assert!(shows_upright(&sample, size, pixel), "{name} thumbnail");

        let picture = decode_picture(&path, &cancellable).expect(name);
        assert_eq!((picture.width, picture.height), (width, height), "{name}");
        let bytes_per_pixel = match picture.format {
            PictureFormat::Rgb8 => 3,
            PictureFormat::Rgba8Premultiplied => 4,
        };
        let pixel = |x: u32, y: u32| {
            let at = (y * picture.stride + x * bytes_per_pixel) as usize;
            [
                picture.bytes[at],
                picture.bytes[at + 1],
                picture.bytes[at + 2],
            ]
        };
        assert!(
            shows_upright(&sample, (width, height), pixel),
            "{name} viewer"
        );

        let image = decode_copy(&path, &cancellable, Some(32)).expect(name);
        let copy = dir.path().join(format!("copy-of-{name}.jpg"));
        let metadata = CopyMetadata {
            captured: Some(SAMPLE_CAPTURED),
            ..CopyMetadata::default()
        };
        std::fs::write(&copy, encode_copy(&image, 90, Some(&metadata)).expect(name))
            .expect("write copy");
        let exported = read_photo_metadata(&copy).expect(name);
        assert_eq!(exported.format, ImageFormat::Jpeg, "{name}");
        assert_eq!(
            exported.display_size(),
            crate::fit_long_edge(width, height, 32),
            "{name}"
        );
        assert_eq!(exported.captured, Some(SAMPLE_CAPTURED), "{name}");
    }
}

/// A JPEG of RGB8 `pixels` without metadata.
fn plain_jpeg(pixels: &[u8], width: u16, height: u16) -> Vec<u8> {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 95)
        .encode(pixels, width, height, jpeg_encoder::ColorType::Rgb)
        .expect("jpeg");
    jpeg
}

/// A JPEG whose EXIF block holds `thumbnail` and states `orientation`.
fn with_exif_thumbnail(thumbnail: &[u8], orientation: u16) -> Vec<u8> {
    // Little-endian TIFF: IFD0 at 8 with the orientation, IFD1 after it
    // with the thumbnail's offset and length, then the thumbnail.
    let mut tiff = b"II*\0".to_vec();
    tiff.extend(8u32.to_le_bytes());
    let entry = |tiff: &mut Vec<u8>, tag: u16, kind: u16, value: u32| {
        tiff.extend(tag.to_le_bytes());
        tiff.extend(kind.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(value.to_le_bytes());
    };
    let ifd1 = 8 + 2 + 12 + 4;
    let data = ifd1 + 2 + 2 * 12 + 4;
    tiff.extend(1u16.to_le_bytes());
    entry(&mut tiff, 0x0112, 3, u32::from(orientation));
    tiff.extend((ifd1 as u32).to_le_bytes());
    tiff.extend(2u16.to_le_bytes());
    entry(&mut tiff, 0x0201, 4, data as u32);
    entry(&mut tiff, 0x0202, 4, thumbnail.len() as u32);
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(thumbnail);
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend(tiff);
    let main = plain_jpeg(&[128; 64 * 48 * 3], 64, 48);
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg.extend(((app1.len() + 2) as u16).to_be_bytes());
    jpeg.extend(app1);
    jpeg.extend(&main[2..]);
    jpeg
}

#[test]
fn a_photo_shows_its_exif_thumbnail_from_its_first_bytes_turned_as_it_is() {
    // Red left, blue right, as stored.
    let pixels: Vec<u8> = (0..16)
        .flat_map(|_| (0..32).flat_map(|x| if x < 16 { [255, 0, 0] } else { [0, 0, 255] }))
        .collect();
    let thumbnail = plain_jpeg(&pixels, 32, 16);
    // Turned a quarter clockwise: red on top, blue below.
    let photo = with_exif_thumbnail(&thumbnail, 6);

    let shown = crate::decode_exif_thumbnail(&photo[..photo.len().min(64 * 1024)], 16)
        .expect("its thumbnail");

    assert_eq!((shown.width, shown.height), (16, 32));
    let pixel = |x: u32, y: u32| {
        let at = ((y * shown.width + x) * 3) as usize;
        [shown.pixels[at], shown.pixels[at + 1], shown.pixels[at + 2]]
    };
    assert!(is_red(&pixel(8, 3)) && is_blue(&pixel(8, 28)));
    // None in a photo without one, or cut before it ends.
    assert!(crate::decode_exif_thumbnail(&thumbnail, 16).is_none());
    assert!(crate::decode_exif_thumbnail(&photo[..40], 16).is_none());
}
