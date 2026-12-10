// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Heavy pictures shrunk: the allowlist, each gate, and what carries over,
//! on synthetic pictures. JPEG XL needs `cjxl` (libjxl-tools).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use exif::{Context, Field, In, Rational, Tag, Value};
use jpeg_encoder::{ColorType, Encoder};

use super::*;

const XMP: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
    xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description \
    xmlns:dc='http://purl.org/dc/elements/1.1/'><dc:title>Scan</dc:title>\
    </rdf:Description></rdf:RDF></x:xmpmeta>";

/// An Adobe RGB profile: always the same bytes, though the encoder dates
/// each one it writes.
fn adobe_rgb() -> Vec<u8> {
    static PROFILE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PROFILE
        .get_or_init(|| {
            moxcms::ColorProfile::new_adobe_rgb()
                .encode()
                .expect("encodes")
        })
        .clone()
}

/// A smooth photograph-like picture: gradients, a soft disc, and a faint
/// deterministic grain of ±`grain`; `grain` 255 gives noise only. 16-bit
/// samples.
fn samples(width: u32, height: u32, channels: u32, grain: u32) -> Vec<u16> {
    let mut seed = 0x2545_F491_u32;
    let mut out = Vec::with_capacity((width * height * channels) as usize);
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (
                f64::from(x) - f64::from(width) / 2.0,
                f64::from(y) - f64::from(height) / 2.0,
            );
            let disc = (-(dx * dx + dy * dy) / (f64::from(width) * f64::from(width) / 16.0)).exp();
            for channel in 0..channels {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let value = if grain >= 255 {
                    f64::from(seed % 256)
                } else {
                    let noise = f64::from(seed % (2 * grain + 1)) - f64::from(grain);
                    let base = match channel {
                        0 => 40.0 + 150.0 * f64::from(x) / f64::from(width),
                        1 => 60.0 + 120.0 * f64::from(y) / f64::from(height),
                        _ => 90.0 + 100.0 * disc,
                    };
                    (base + noise).clamp(0.0, 255.0)
                };
                out.push((value * 257.0) as u16);
            }
        }
    }
    out
}

fn ascii(text: &str) -> Value {
    Value::Ascii(vec![text.as_bytes().to_vec()])
}

fn field(tag: Tag, value: Value) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    }
}

fn rational(num: u32) -> Value {
    Value::Rational(vec![Rational { num, denom: 1 }])
}

/// A TIFF's own tags for a page of `width × height`, `photometric`,
/// `channels` samples of `bits`.
fn structure(width: u32, height: u32, photometric: u16, channels: u16, bits: u16) -> Vec<Field> {
    vec![
        field(Tag::ImageWidth, Value::Long(vec![width])),
        field(Tag::ImageLength, Value::Long(vec![height])),
        field(
            Tag::BitsPerSample,
            Value::Short(vec![bits; usize::from(channels)]),
        ),
        field(Tag::Compression, Value::Short(vec![1])),
        field(
            Tag::PhotometricInterpretation,
            Value::Short(vec![photometric]),
        ),
        field(Tag::SamplesPerPixel, Value::Short(vec![channels])),
        field(Tag::RowsPerStrip, Value::Long(vec![height])),
        field(Tag::PlanarConfiguration, Value::Short(vec![1])),
    ]
}

/// The metadata of a scan: descriptive tags, one EXIF tag misplaced in
/// IFD0 as some scanners do, the EXIF IFD, a resolution, XMP, and an RGB
/// scan's ICC profile.
fn scan_metadata(width: u32, height: u32, rgb: bool) -> Vec<Field> {
    let mut fields = vec![
        field(Tag::Make, ascii("Glister Scanners")),
        field(Tag::Copyright, ascii("Test")),
        field(Tag::XResolution, rational(600)),
        field(Tag::YResolution, rational(600)),
        field(Tag::ResolutionUnit, Value::Short(vec![2])),
        field(Tag(Context::Tiff, 36867), ascii("2024:07:14 18:30:05")),
        field(Tag::PixelXDimension, Value::Long(vec![width])),
        field(Tag::PixelYDimension, Value::Long(vec![height])),
        field(Tag(Context::Tiff, 700), Value::Byte(XMP.to_vec())),
    ];
    if rgb {
        fields.push(field(
            Tag(Context::Tiff, 34675),
            Value::Undefined(adobe_rgb(), 0),
        ));
    }
    fields
}

/// An uncompressed little-endian TIFF: one page per `(fields, pixels)`.
fn tiff(pages: &[(Vec<Field>, Vec<u8>)]) -> Vec<u8> {
    let strips: Vec<[&[u8]; 1]> = pages
        .iter()
        .map(|(_, pixels)| [pixels.as_slice()])
        .collect();
    let fields: Vec<Field> = pages
        .iter()
        .enumerate()
        .flat_map(|(page, (fields, _))| {
            fields.iter().cloned().map(move |mut field| {
                field.ifd_num = In(page as u16);
                field
            })
        })
        .collect();
    let mut writer = exif::experimental::Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    for (page, strip) in strips.iter().enumerate() {
        writer.set_strips(strip, In(page as u16));
    }
    let mut out = Cursor::new(Vec::new());
    writer.write(&mut out, true).expect("writes");
    out.into_inner()
}

fn bytes(samples: &[u16], bits: u16) -> Vec<u8> {
    if bits == 8 {
        samples.iter().map(|&value| (value >> 8) as u8).collect()
    } else {
        samples
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }
}

/// A scan with its metadata: `channels` (1 or 3) samples of `bits`.
fn scan(width: u32, height: u32, channels: u16, bits: u16, grain: u32) -> Vec<u8> {
    let photometric = if channels == 1 { 1 } else { 2 };
    let mut fields = structure(width, height, photometric, channels, bits);
    fields.extend(scan_metadata(width, height, channels == 3));
    let pixels = bytes(&samples(width, height, u32::from(channels), grain), bits);
    tiff(&[(fields, pixels)])
}

/// A JPEG at quality 100 with EXIF (a camera's, oriented a quarter turn),
/// XMP and an ICC profile; and its EXIF block.
fn camera_jpeg(width: u32, height: u32) -> (Vec<u8>, Vec<u8>) {
    let exif_fields = [
        field(Tag::Make, ascii("Glister Cameras")),
        field(Tag::Orientation, Value::Short(vec![6])),
        field(Tag::XResolution, rational(72)),
        field(Tag::YResolution, rational(72)),
        field(Tag::ResolutionUnit, Value::Short(vec![2])),
        field(Tag::PixelXDimension, Value::Long(vec![width])),
        field(Tag::PixelYDimension, Value::Long(vec![height])),
    ];
    let mut writer = exif::experimental::Writer::new();
    for field in &exif_fields {
        writer.push_field(field);
    }
    let mut exif = Cursor::new(Vec::new());
    writer.write(&mut exif, false).expect("writes");
    let exif = exif.into_inner();
    let pixels = bytes(&samples(width, height, 3, 2), 8);
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 100);
    encoder.add_icc_profile(&adobe_rgb()).expect("adds");
    encoder.add_exif_metadata(&exif).expect("adds");
    encoder
        .add_app_segment(1, [inspect::JPEG_XMP_SIGNATURE, XMP].concat())
        .expect("adds");
    encoder
        .encode(&pixels, width as u16, height as u16, ColorType::Rgb)
        .expect("encodes");
    (out, exif)
}

struct Workspace {
    _folder: tempfile::TempDir,
    work: PathBuf,
    sources: PathBuf,
}

fn workspace() -> Workspace {
    let folder = tempfile::tempdir().expect("temporary folder");
    let work = folder.path().join("work");
    let sources = folder.path().join("sources");
    std::fs::create_dir_all(&work).expect("test data");
    std::fs::create_dir_all(&sources).expect("test data");
    Workspace {
        _folder: folder,
        work,
        sources,
    }
}

impl Workspace {
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.sources.join(name);
        std::fs::write(&path, bytes).expect("test data");
        path
    }

    fn shrink(&self, source: &Path, encoding: Encoding, long_edge: u32) -> Result<Shrunk, Kept> {
        let cancel = AtomicBool::new(false);
        shrink(&Request {
            source,
            encoding,
            long_edge,
            work_dir: &self.work,
            cancel: &cancel,
            threads: 2,
        })
    }

    /// Only `shrunk`'s file is left in the working folder.
    fn assert_clean(&self, shrunk: Option<&Shrunk>) {
        let left: Vec<PathBuf> = std::fs::read_dir(&self.work)
            .expect("test data")
            .map(|entry| entry.expect("test data").path())
            .collect();
        let expected: Vec<PathBuf> = shrunk.iter().map(|s| s.file.to_path_buf()).collect();
        assert_eq!(left, expected);
    }
}

fn jxl_boxes(path: &Path) -> crate::metadata::container::JxlFacts {
    scan_jxl(&mut Cursor::new(std::fs::read(path).expect("test data"))).expect("test data")
}

#[test]
fn lossless_is_bit_exact_and_carries_every_tag() {
    let space = workspace();
    for (name, channels, bits) in [("grey8.tif", 1, 8), ("rgb16.tif", 3, 16)] {
        let source = space.write(name, &scan(320, 240, channels, bits, 2));
        let shrunk = space
            .shrink(&source, Encoding::JpegXlLossless, 2048)
            .expect("shrunk");
        assert_eq!(
            (shrunk.width, shrunk.height, shrunk.score),
            (320, 240, None)
        );
        assert!(shrunk.file.to_string_lossy().ends_with(".jxl"));
        assert!(shrunk.size as f64 <= shrunk.original_size as f64 * MAX_RESULT_RATIO);

        // The same stored pixels, at the same depth, and the same profile.
        let (original, stated) = decode_native(&source).expect("test data");
        let (made, made_stated) = decode_native(&shrunk.file).expect("test data");
        assert_eq!(made, original, "{name}");
        assert_eq!(made.channels, channels as u8);
        if channels == 3 {
            assert_eq!(made_stated.icc, Some(adobe_rgb()));
            assert_eq!(stated.icc, Some(adobe_rgb()));
        }

        let boxes = jxl_boxes(&shrunk.file);
        assert_eq!(boxes.xmp.as_deref(), Some(XMP));
        let exif = exif::Reader::new()
            .read_raw(boxes.exif.expect("test data"))
            .expect("test data");
        let text = |tag| {
            exif.get_field(tag, In::PRIMARY)
                .map(|field| field.display_value().to_string())
        };
        assert_eq!(text(Tag::Make).as_deref(), Some("\"Glister Scanners\""));
        assert_eq!(text(Tag::Copyright).as_deref(), Some("\"Test\""));
        // Moved from IFD0 to the EXIF IFD.
        assert_eq!(
            text(Tag::DateTimeOriginal).as_deref(),
            Some("2024-07-14 18:30:05")
        );
        assert_eq!(text(Tag::XResolution).as_deref(), Some("600"));
        // Nothing of the TIFF's structure.
        for tag in [Tag::StripOffsets, Tag::ImageWidth, Tag::BitsPerSample] {
            assert!(exif.get_field(tag, In::PRIMARY).is_none());
        }
        space.assert_clean(Some(&shrunk));
    }
}

#[test]
fn a_turned_scan_is_shrunk_lossless_and_downscaled_with_its_turn() {
    let space = workspace();
    let (width, height) = (320, 240);
    let mut fields = structure(width, height, 2, 3, 8);
    fields.extend(scan_metadata(width, height, true));
    fields.push(field(Tag::Orientation, Value::Short(vec![6])));
    let pixels = bytes(&samples(width, height, 3, 2), 8);
    let source = space.write("turned.tif", &tiff(&[(fields, pixels)]));
    let (_, stated) = decode_native(&source).expect("test data");
    assert_eq!(stated.orientation, 6);

    // Lossless: the result decodes upright, and the gate compares it
    // with the original turned the same way, for every orientation.
    for orientation in 2..=8u16 {
        let mut fields = structure(width, height, 2, 3, 8);
        fields.extend(scan_metadata(width, height, true));
        fields.push(field(Tag::Orientation, Value::Short(vec![orientation])));
        let pixels = bytes(&samples(width, height, 3, 2), 8);
        let turned = space.write("each.tif", &tiff(&[(fields, pixels)]));
        let shrunk = space.shrink(&turned, Encoding::JpegXlLossless, 2048);
        assert!(shrunk.is_ok(), "orientation {orientation}: {shrunk:?}");
        let shrunk = shrunk.expect("checked");
        let upright =
            decode_in_sandbox(&shrunk.file, &gio::Cancellable::new(), None).expect("test data");
        let expected = if orientation >= 5 {
            (240, 320)
        } else {
            (320, 240)
        };
        assert_eq!((upright.width, upright.height), expected);
    }

    // Downscaled, the quarter turn goes along, and the gate checks it
    // upright.
    let shrunk = space
        .shrink(&source, Encoding::JpegXl, 160)
        .expect("shrunk");
    let exif = exif::Reader::new()
        .read_raw(jxl_boxes(&shrunk.file).exif.expect("test data"))
        .expect("test data");
    let orientation = exif
        .get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|field| field.value.get_uint(0));
    assert_eq!(orientation, Some(6));
    let upright =
        decode_in_sandbox(&shrunk.file, &gio::Cancellable::new(), None).expect("test data");
    assert_eq!((upright.width, upright.height), (120, 160));
}

#[test]
fn iptc_and_photoshop_blocks_go_along_in_the_exif() {
    let space = workspace();
    let (width, height) = (320, 240);
    // As writers store them: IPTC as longs, Photoshop's resources as bytes.
    let iptc = Value::Long(vec![0x1C02_0500, 0x0454_6573, 0x7400_0000]);
    let photoshop = Value::Byte(b"8BIM\x04\x04\0\0\0\0\0\0".to_vec());
    let mut fields = structure(width, height, 2, 3, 8);
    fields.extend(scan_metadata(width, height, true));
    fields.push(field(Tag(Context::Tiff, 33723), iptc.clone()));
    fields.push(field(Tag(Context::Tiff, 34377), photoshop.clone()));
    let pixels = bytes(&samples(width, height, 3, 2), 8);
    let source = space.write("blocks.tif", &tiff(&[(fields, pixels)]));
    for (encoding, long_edge) in [(Encoding::JpegXlLossless, 2048), (Encoding::JpegXl, 160)] {
        let shrunk = space.shrink(&source, encoding, long_edge).expect("shrunk");
        let exif = exif::Reader::new()
            .read_raw(jxl_boxes(&shrunk.file).exif.expect("test data"))
            .expect("test data");
        let longs = exif
            .get_field(Tag(Context::Tiff, 33723), In::PRIMARY)
            .expect("the IPTC block");
        assert!(matches!((&longs.value, &iptc), (Value::Long(a), Value::Long(b)) if a == b));
        let block = exif
            .get_field(Tag(Context::Tiff, 34377), In::PRIMARY)
            .expect("the Photoshop block");
        assert!(matches!((&block.value, &photoshop), (Value::Byte(a), Value::Byte(b)) if a == b));
    }
}

#[test]
fn a_reduced_copy_on_a_second_page_is_left_behind() {
    let space = workspace();
    let (width, height) = (320, 240);
    let mut first = structure(width, height, 2, 3, 8);
    first.extend(scan_metadata(width, height, true));
    let mut preview = structure(32, 24, 2, 3, 8);
    preview.push(field(Tag(Context::Tiff, 254), Value::Long(vec![1])));
    let source = space.write(
        "preview.tif",
        &tiff(&[
            (first, bytes(&samples(width, height, 3, 2), 8)),
            (preview, bytes(&samples(32, 24, 3, 2), 8)),
        ]),
    );
    let shrunk = space
        .shrink(&source, Encoding::JpegXlLossless, 2048)
        .expect("shrunk");
    assert_eq!((shrunk.width, shrunk.height), (320, 240));
}

#[test]
fn a_tag_repeated_with_the_same_value_is_kept_once() {
    let space = workspace();
    let (width, height) = (320, 240);
    let mut fields = structure(width, height, 2, 3, 8);
    let orientation = |value| field(Tag::Orientation, Value::Short(vec![value]));
    fields.extend([orientation(1), orientation(1)]);
    let pixels = bytes(&samples(width, height, 3, 2), 8);
    let source = space.write("repeated.tif", &tiff(&[(fields.clone(), pixels.clone())]));
    space
        .shrink(&source, Encoding::JpegXlLossless, 2048)
        .expect("shrunk");
    fields.pop();
    fields.push(orientation(3));
    let source = space.write("conflicting.tif", &tiff(&[(fields, pixels)]));
    let result = space.shrink(&source, Encoding::JpegXlLossless, 2048);
    assert!(
        matches!(&result, Err(Kept::Refused(reason)) if reason.contains("twice")),
        "{result:?}"
    );
}

#[test]
fn a_picture_appended_after_a_jpeg_is_left_behind() {
    let space = workspace();
    let (jpeg, _) = camera_jpeg(640, 480);
    let (preview, _) = camera_jpeg(64, 48);
    let source = space.write("with-preview.jpg", &[jpeg, preview].concat());
    let shrunk = space.shrink(&source, Encoding::Jpeg, 320).expect("shrunk");
    assert_eq!((shrunk.width, shrunk.height), (320, 240));
}

#[test]
fn an_iptc_block_goes_along_into_a_jpeg_only() {
    let space = workspace();
    let (jpeg, _) = camera_jpeg(640, 480);
    let iptc = [b"Photoshop 3.0\0".as_slice(), b"8BIM\x04\x04\0\0\0\0\0\0"].concat();
    let length = u16::try_from(iptc.len() + 2).expect("short");
    let segment = [&[0xFF, 0xED][..], &length.to_be_bytes(), &iptc].concat();
    let source = space.write("iptc.jpg", &[&jpeg[..2], &segment, &jpeg[2..]].concat());
    let shrunk = space.shrink(&source, Encoding::Jpeg, 320).expect("shrunk");
    let written = std::fs::read(&shrunk.file).expect("read");
    assert!(written.windows(iptc.len()).any(|window| window == iptc));
    let result = space.shrink(&source, Encoding::JpegXl, 320);
    assert!(
        matches!(&result, Err(Kept::Refused(reason)) if reason.contains("APP13")),
        "{result:?}"
    );
}

#[test]
fn downscaling_fits_the_long_edge_and_scales_the_resolution() {
    let space = workspace();
    let source = space.write("scan.tif", &scan(640, 480, 3, 16, 2));
    for encoding in [Encoding::JpegXl, Encoding::Jpeg] {
        let shrunk = space.shrink(&source, encoding, 320).expect("shrunk");
        assert_eq!((shrunk.width, shrunk.height), (320, 240));
        let score = shrunk.score.expect("a lossy result is scored");
        assert!(score >= encoding.min_score().expect("test data"), "{score}");
        let bytes = std::fs::read(&shrunk.file).expect("test data");
        let block = match encoding {
            Encoding::Jpeg => {
                let parts = inspect::jpeg_parts(&bytes).expect("test data");
                let found = inspect::jpeg_metadata(&bytes, &parts).expect("test data");
                assert_eq!(found.icc, Some(adobe_rgb()));
                assert_eq!(found.xmp.as_deref(), Some(XMP));
                found.exif.expect("test data")
            }
            _ => jxl_boxes(&shrunk.file).exif.expect("test data"),
        };
        let exif = exif::Reader::new().read_raw(block).expect("test data");
        let uint = |tag| {
            exif.get_field(tag, In::PRIMARY)
                .expect("test data")
                .value
                .get_uint(0)
        };
        assert_eq!(uint(Tag::PixelXDimension), Some(320));
        assert_eq!(uint(Tag::PixelYDimension), Some(240));
        let resolution = exif
            .get_field(Tag::XResolution, In::PRIMARY)
            .expect("test data");
        assert_eq!(resolution.display_value().to_string(), "300");
    }
}

#[test]
fn a_picture_within_the_long_edge_is_never_upscaled() {
    let space = workspace();
    let (jpeg, exif) = camera_jpeg(400, 300);
    let source = space.write("camera.jpg", &jpeg);
    let shrunk = space.shrink(&source, Encoding::Jpeg, 2048).expect("shrunk");
    assert_eq!((shrunk.width, shrunk.height), (400, 300));
    let bytes = std::fs::read(&shrunk.file).expect("test data");
    let parts = inspect::jpeg_parts(&bytes).expect("test data");
    let found = inspect::jpeg_metadata(&bytes, &parts).expect("test data");
    // The camera's EXIF as it was, orientation included.
    assert_eq!(found.exif, Some(exif));
    assert_eq!(found.icc, Some(adobe_rgb()));

    // Downscaled to JPEG XL, the orientation goes to the codestream.
    let shrunk = space
        .shrink(&source, Encoding::JpegXl, 200)
        .expect("shrunk");
    assert_eq!((shrunk.width, shrunk.height), (200, 150));
    let upright =
        decode_in_sandbox(&shrunk.file, &gio::Cancellable::new(), None).expect("test data");
    assert_eq!((upright.width, upright.height), (150, 200));
}

#[test]
fn the_perceptual_gate_passes_a_faithful_copy_and_fails_a_damaged_one() {
    let (width, height) = (300, 200);
    let reference = Thumbnail {
        width,
        height,
        pixels: bytes(&samples(width, height, 3, 6), 8),
    };
    let same = lowest_score(&reference, &reference).expect("test data");
    assert!(same > 99.0, "{same}");
    // A faint offset: a faithful copy.
    let mut faithful = reference.clone();
    for (index, value) in faithful.pixels.iter_mut().enumerate() {
        *value = value.saturating_add((index % 2) as u8);
    }
    let score = lowest_score(&reference, &faithful).expect("test data");
    assert!(score >= MIN_SCORE_JPEG_XL, "{score}");
    // Posterised in one corner only: the tile minimum catches it.
    let mut damaged = reference.clone();
    for y in 0..height / 2 {
        for x in 0..width / 2 {
            let at = ((y * width + x) * 3) as usize;
            for value in &mut damaged.pixels[at..at + 3] {
                *value &= 0xC0;
            }
        }
    }
    let score = lowest_score(&reference, &damaged).expect("test data");
    assert!(score < MIN_SCORE_JPEG, "{score}");
    // Sizes must match.
    let smaller = Thumbnail {
        width: 10,
        height: 10,
        pixels: vec![0; 300],
    };
    assert!(matches!(
        lowest_score(&reference, &smaller),
        Err(Kept::Failed(_))
    ));
}

#[test]
fn too_small_a_saving_keeps_the_original() {
    let space = workspace();
    // Noise does not compress.
    let source = space.write("noise.tif", &scan(256, 256, 3, 8, 255));
    let kept = space
        .shrink(&source, Encoding::JpegXlLossless, 2048)
        .expect_err("kept");
    assert!(
        matches!(kept, Kept::TooSmall { original, result }
            if result as f64 > original as f64 * MAX_RESULT_RATIO),
        "{kept:?}"
    );
    space.assert_clean(None);
}

#[test]
fn what_cannot_be_carried_is_refused() {
    let space = workspace();
    let (width, height) = (64, 48);
    let page = || {
        (
            structure(width, height, 2, 3, 8),
            bytes(&samples(width, height, 3, 2), 8),
        )
    };
    let with = |extra: Field| {
        let (mut fields, pixels) = page();
        fields.push(extra);
        tiff(&[(fields, pixels)])
    };
    let four = || bytes(&samples(width, height, 4, 2), 8);
    let cmyk = tiff(&[(structure(width, height, 5, 4, 8), four())]);
    let mut alpha_fields = structure(width, height, 2, 4, 8);
    alpha_fields.push(field(Tag(Context::Tiff, 338), Value::Short(vec![2])));
    let alpha = tiff(&[(alpha_fields, four())]);
    let (jpeg, _) = camera_jpeg(64, 48);
    let cases: [(&str, Vec<u8>, &str); 6] = [
        (
            "two-pages.tif",
            tiff(&[page(), page()]),
            "more than one page",
        ),
        ("cmyk.tif", cmyk, "not greyscale or RGB"),
        ("alpha.tif", alpha, "alpha"),
        (
            "private.tif",
            with(field(Tag(Context::Tiff, 50_000), Value::Long(vec![1]))),
            "tag 50000",
        ),
        (
            "motion.jpg",
            [jpeg.as_slice(), b"ftypmp42 a video"].concat(),
            "Motion Photo video",
        ),
        ("text.txt", b"not a picture".to_vec(), "not a TIFF"),
    ];
    for (name, bytes, why) in cases {
        let source = space.write(name, &bytes);
        let result = space.shrink(&source, Encoding::JpegXl, 2048);
        assert!(
            matches!(&result, Err(Kept::Refused(reason)) if reason.contains(why)),
            "{name}: {result:?}"
        );
    }
    // A JPEG is never re-encoded losslessly: it would only grow.
    let source = space.write("camera.jpg", &jpeg);
    assert!(matches!(
        space.shrink(&source, Encoding::JpegXlLossless, 2048),
        Err(Kept::Refused(_))
    ));
    space.assert_clean(None);
}

#[test]
fn a_cancel_stops_before_anything_is_kept() {
    let space = workspace();
    let source = space.write("scan.tif", &scan(320, 240, 3, 8, 2));
    let cancel = AtomicBool::new(true);
    let kept = shrink(&Request {
        source: &source,
        encoding: Encoding::JpegXlLossless,
        long_edge: 2048,
        work_dir: &space.work,
        cancel: &cancel,
        threads: 1,
    })
    .expect_err("kept");
    assert_eq!(kept, Kept::Cancelled);
    space.assert_clean(None);
}

#[test]
fn a_grainy_scan_is_made_again_at_a_finer_setting() {
    let space = workspace();
    let (width, height) = (512, 384);
    // Strong grain at full size: more than the first setting keeps.
    let source = space.write("grainy.tif", &scan(width, height, 3, 8, 45));
    let cancel = AtomicBool::new(false);
    let request = Request {
        source: &source,
        encoding: Encoding::JpegXl,
        long_edge: 2048,
        work_dir: &space.work,
        cancel: &cancel,
        threads: 2,
    };
    let bytes = std::fs::read(&source).expect("test data");
    let format = Format::of(&bytes).expect("test data");
    let carried = inspect::inspect(&bytes, format, Encoding::JpegXl).expect("test data");
    let (image, _) = decode_native(&source).expect("test data");
    let size = (width, height);
    let exif = carried.exif_for(size, size).expect("test data");
    let first = encode_jpeg_xl(
        &request,
        &image,
        &carried,
        exif.as_deref(),
        JPEG_XL_DISTANCES[0],
    )
    .expect("test data");
    let score = perceptual_score(&request, &first).expect("test data");
    assert!(score < MIN_SCORE_JPEG_XL, "{score}");
    let first_size = std::fs::metadata(&first).expect("test data").len();
    drop(first);

    // Shrunk all the same: larger than at the first setting, and as
    // good as the gate asks.
    let shrunk = shrink(&request).expect("shrunk");
    assert!(shrunk.score.expect("a score") >= MIN_SCORE_JPEG_XL);
    assert!(shrunk.size > first_size);
    space.assert_clean(Some(&shrunk));
}
