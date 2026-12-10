// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::path::PathBuf;

use glister_edits::{Adjustments, CropBox, Edits, RedEye};

use super::*;
use crate::synthetic;

mod formats;
mod modes;
mod motion;

/// Stands in for an MP4: detection only checks the `ftyp` box.
const FAKE_MP4: &[u8] = b"\0\0\0\x18ftypmp42\0\0\0\0isommp42 rest of the video";

fn full_metadata() -> PhotoMetadata {
    PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 64,
        height: 48,
        orientation: Orientation::Rotate90,
        captured: Some(CaptureTime {
            year: 2026,
            month: 11,
            day: 28,
            hour: 14,
            minute: 15,
            second: 22,
            nanosecond: 123_000_000,
            utc_offset_minutes: Some(60),
        }),
        camera_make: Some("Google".into()),
        camera_model: Some("Pixel 9 Pro".into()),
        lens: Some("Pixel 9 Pro back camera 6.9mm f/1.68".into()),
        f_number: Some(1.68),
        exposure_time: Some(ExposureTime {
            numerator: 1,
            denominator: 640,
        }),
        iso: Some(50),
        focal_length_mm: Some(6.9),
        focal_length_35mm: Some(24),
        gps: Some(GpsPosition {
            latitude: 48.858_37,
            longitude: -2.294_48,
            altitude_m: Some(-12.5),
        }),
        title: Some("Champ-de-Mars & <Tour>".into()),
        comment: Some("Ciel dégagé, 23 °C".into()),
        image_description: None,
        capture_modes: CaptureModes::default(),
    }
}

fn bare_metadata(format: ImageFormat) -> PhotoMetadata {
    PhotoMetadata {
        format,
        width: 64,
        height: 48,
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
    }
}

fn pixels() -> Vec<u8> {
    (0..64 * 48)
        .flat_map(|index| [(index % 64 * 4) as u8, (index / 64 * 5) as u8, 128])
        .collect()
}

fn write_fixture(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("write fixture");
    path
}

/// GPS goes through degrees/minutes/seconds rationals: compare within
/// 1/10,000 arc second.
fn assert_round_trip(read: PhotoMetadata, mut expected: PhotoMetadata) {
    let (read_gps, expected_gps) = (read.gps, expected.gps.take());
    assert_eq!(PhotoMetadata { gps: None, ..read }, expected);
    match (read_gps, expected_gps) {
        (Some(read), Some(expected)) => {
            assert!((read.latitude - expected.latitude).abs() < 1e-7, "{read:?}");
            assert!(
                (read.longitude - expected.longitude).abs() < 1e-7,
                "{read:?}"
            );
            assert_eq!(read.altitude_m, expected.altitude_m);
        }
        (read, expected) => assert_eq!(read, expected),
    }
}

#[test]
fn jpeg_exif_round_trip() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = full_metadata();
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &expected, None).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "a.jpg", &bytes)).expect("read");
    assert_eq!(read.display_size(), (48, 64));
    assert_round_trip(read, expected);
}

#[test]
fn png_and_tiff_round_trip_with_xmp_panorama() {
    let dir = tempfile::tempdir().expect("temp dir");
    for format in [ImageFormat::Png, ImageFormat::Tiff] {
        let mut expected = PhotoMetadata {
            format,
            ..full_metadata()
        };
        expected.capture_modes.panorama = true;
        let bytes = match format {
            ImageFormat::Png => synthetic::png(&pixels(), 64, 48, &expected),
            _ => synthetic::tiff(&pixels(), 64, 48, &expected),
        }
        .expect("encode");
        let read = read_photo_metadata(&write_fixture(&dir, "a.img", &bytes)).expect("read");
        assert_round_trip(read, expected);
    }
}

#[test]
fn missing_date_and_fields_stay_none() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = bare_metadata(ImageFormat::Jpeg);
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &expected, None).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "a.jpg", &bytes)).expect("read");
    assert_eq!(read, expected);
}

#[test]
fn ultra_hdr_and_motion_photo_are_detected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut expected = full_metadata();
    expected.capture_modes = CaptureModes {
        ultra_hdr: true,
        motion_photo: true,
        ..CaptureModes::default()
    };
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &expected, Some(FAKE_MP4)).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "a.jpg", &bytes)).expect("read");
    assert_round_trip(read, expected);
}

#[test]
fn declared_modes_without_payload_get_no_badge() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut metadata = bare_metadata(ImageFormat::Jpeg);
    metadata.capture_modes.motion_photo = true;
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &metadata, Some(FAKE_MP4)).expect("encode");
    // A naive rewrite keeps the XMP but drops the appended video.
    let stripped = &bytes[..bytes.len() - FAKE_MP4.len()];
    let read = read_photo_metadata(&write_fixture(&dir, "a.jpg", stripped)).expect("read");
    assert!(!read.capture_modes.motion_photo);

    let mut metadata = bare_metadata(ImageFormat::Jpeg);
    metadata.capture_modes.ultra_hdr = true;
    let mut bytes = synthetic::jpeg(&pixels(), 64, 48, &metadata, None).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "b.jpg", &bytes)).expect("read");
    assert!(read.capture_modes.ultra_hdr);
    // Truncate the gain map: neither the directory nor MPF locate a JPEG.
    bytes.truncate(bytes.len() - 10);
    let read = read_photo_metadata(&write_fixture(&dir, "c.jpg", &bytes)).expect("read");
    assert!(!read.capture_modes.ultra_hdr);
}

#[test]
fn mpf_alone_locates_the_gain_map() {
    let mut metadata = bare_metadata(ImageFormat::Jpeg);
    metadata.capture_modes.ultra_hdr = true;
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &metadata, None).expect("encode");
    let mut reader = std::io::Cursor::new(&bytes);
    let facts = container::scan_jpeg(&mut reader).expect("scan");
    assert_eq!(facts.mpf_secondary_images.len(), 1, "{facts:?}");
    let image = facts.mpf_secondary_images[0];
    assert_eq!(image.offset + image.length, bytes.len() as u64);
    assert!(container::is_jpeg_at(&mut reader, image.offset, image.length).expect("read"));
}

/// Rewrites the header segments before the scan data: drops the XMP
/// `APP1`, and puts `extra` (a whole segment) right after SOI. MPF offsets
/// are relative to the MPF segment, so they stay valid.
fn without_xmp(jpeg: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut out = [&jpeg[..2], extra].concat();
    let mut at = 2;
    while jpeg[at + 1] != 0xDA {
        let end = at + 2 + usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        if !(jpeg[at + 1] == 0xE1
            && jpeg[at + 4..end].starts_with(b"http://ns.adobe.com/xap/1.0/\0"))
        {
            out.extend_from_slice(&jpeg[at..end]);
        }
        at = end;
    }
    out.extend_from_slice(&jpeg[at..]);
    out
}

#[test]
fn iso_gain_map_needs_no_xmp() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut metadata = bare_metadata(ImageFormat::Jpeg);
    metadata.capture_modes.ultra_hdr = true;
    let bytes = synthetic::jpeg(&pixels(), 64, 48, &metadata, None).expect("encode");
    let signature = b"urn:iso:std:iso:ts:21496:-1\0";
    let mut iso = vec![0xFF, 0xE2];
    iso.extend_from_slice(
        &u16::try_from(2 + signature.len() + 4)
            .expect("short")
            .to_be_bytes(),
    );
    iso.extend_from_slice(signature);
    iso.extend_from_slice(&[0, 0, 0, 0]);

    // ISO 21496-1 marker and an MPF-indexed gain map, no XMP at all.
    let iso_only = without_xmp(&bytes, &iso);
    let read = read_photo_metadata(&write_fixture(&dir, "iso.jpg", &iso_only)).expect("read");
    assert!(read.capture_modes.ultra_hdr);
    // MPF alone (also used for stereo or depth images) proves nothing.
    let mpf_only = without_xmp(&bytes, &[]);
    let read = read_photo_metadata(&write_fixture(&dir, "mpf.jpg", &mpf_only)).expect("read");
    assert!(!read.capture_modes.ultra_hdr);
}

#[test]
fn xmp_element_form_and_legacy_micro_video() {
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:Camera="{NS_GCAMERA}" xmlns:pano="{NS_GPANO}" xmlns:exif="{NS_EXIF}">
          <Camera:MicroVideo>1</Camera:MicroVideo>
          <Camera:MicroVideoOffset>4242</Camera:MicroVideoOffset>
          <pano:ProjectionType>cylindrical</pano:ProjectionType>
          <exif:DateTimeOriginal>2019-07-14T22:05:09.5-04:00</exif:DateTimeOriginal>
        </rdf:Description></rdf:RDF></x:xmpmeta>"#,
        NS_GCAMERA = xmp::NS_GCAMERA,
        NS_GPANO = xmp::NS_GPANO,
        NS_EXIF = xmp::NS_EXIF,
    );
    let xmp = Xmp::parse(packet.as_bytes()).expect("parse");
    assert_eq!(xmp.micro_video_offset(), Some(4242));
    assert_eq!(xmp.panorama_projection(), Some("cylindrical"));
    assert_eq!(
        xmp.capture_time(),
        Some(CaptureTime {
            year: 2019,
            month: 7,
            day: 14,
            hour: 22,
            minute: 5,
            second: 9,
            nanosecond: 500_000_000,
            utc_offset_minutes: Some(-240),
        })
    );
}

#[test]
fn container_items_in_element_form_are_located_from_the_end() {
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description xmlns:Container="{NS_CONTAINER}" xmlns:Item="{NS_ITEM}">
          <Container:Directory><rdf:Seq>
            <rdf:li rdf:parseType="Resource"><Container:Item rdf:parseType="Resource">
              <Item:Semantic>Primary</Item:Semantic><Item:Mime>image/jpeg</Item:Mime>
            </Container:Item></rdf:li>
            <rdf:li rdf:parseType="Resource"><Container:Item rdf:parseType="Resource">
              <Item:Semantic>GainMap</Item:Semantic><Item:Length>100</Item:Length>
            </Container:Item></rdf:li>
            <rdf:li rdf:parseType="Resource"><Container:Item rdf:parseType="Resource">
              <Item:Semantic>MotionPhoto</Item:Semantic><Item:Length>300</Item:Length>
              <Item:Padding>4</Item:Padding>
            </Container:Item></rdf:li>
          </rdf:Seq></Container:Directory>
        </rdf:Description></rdf:RDF></x:xmpmeta>"#,
        NS_CONTAINER = xmp::NS_CONTAINER,
        NS_ITEM = xmp::NS_ITEM,
    );
    let xmp = Xmp::parse(packet.as_bytes()).expect("parse");
    let located = container::locate_items(xmp.container_items(), 1000);
    assert_eq!(
        located,
        [
            container::TrailingItem {
                semantic: "GainMap",
                offset: 596,
                length: 100
            },
            container::TrailingItem {
                semantic: "MotionPhoto",
                offset: 696,
                length: 300
            },
        ]
    );
}

#[test]
fn xmp_dates_without_time_or_with_junk_are_rejected() {
    for text in [
        "2019-07-14",
        "2019-07-14T25:00",
        "2019-07-14T10:00+5",
        "0000-00-00T00:00",
    ] {
        assert_eq!(xmp::parse_date_time(text), None, "{text}");
    }
    assert_eq!(
        xmp::parse_date_time("2019-07-14T10:00Z").map(|time| time.utc_offset_minutes),
        Some(Some(0))
    );
}

/// The JPEG XL sample stores its `Exif` box Brotli-compressed, as `cjxl`
/// does; a box stored as it is reads too, and the codestream's orientation
/// wins over the EXIF one.
#[test]
fn a_jpeg_xl_exif_box_reads_stored_as_well_as_compressed() {
    let sample = synthetic::format_samples()
        .expect("samples")
        .into_iter()
        .find(|sample| sample.format == ImageFormat::Jxl)
        .expect("JPEG XL sample");
    let jpeg = synthetic::jpeg(&pixels(), 64, 48, &full_metadata(), None).expect("encode");
    let exif = synthetic::jpeg_segments(&jpeg)
        .into_iter()
        .find_map(|(marker, payload)| {
            let exif = payload.strip_prefix(b"Exif\0\0")?;
            (marker == 0xE1).then(|| exif.to_vec())
        })
        .expect("EXIF segment");
    // The same boxes, with a stored `Exif` box (its TIFF header at offset
    // 0) for the compressed one.
    let mut jxl = sample.bytes[..12].to_vec();
    let mut at = 12;
    while let Some(header) = sample.bytes.get(at..at + 8) {
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if &header[4..] == b"brob" {
            jxl.extend_from_slice(&(12 + exif.len() as u32).to_be_bytes());
            jxl.extend_from_slice(b"Exif\0\0\0\0");
            jxl.extend_from_slice(&exif);
        } else {
            jxl.extend_from_slice(&sample.bytes[at..at + size]);
        }
        at += size;
    }
    assert!(jxl.len() > sample.bytes.len(), "the box was replaced");

    let dir = tempfile::tempdir().expect("temp dir");
    let read = read_photo_metadata(&write_fixture(&dir, "a.jxl", &jxl)).expect("read");
    assert_round_trip(
        read,
        PhotoMetadata {
            format: ImageFormat::Jxl,
            width: 64,
            height: 128,
            orientation: Orientation::Normal,
            // The sample has no XMP.
            title: None,
            ..full_metadata()
        },
    );
}

#[test]
fn non_images_are_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = write_fixture(&dir, "a.txt", b"definitely not an image");
    assert!(matches!(
        read_photo_metadata(&path),
        Err(MetadataError::UnsupportedFormat)
    ));
}

#[test]
fn the_title_is_the_default_language_then_the_headline_on_one_line() {
    let packet = |title: &str| {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:dc="{NS_DC}" xmlns:photoshop="{NS_PHOTOSHOP}">{title}
              <photoshop:Headline>Headline</photoshop:Headline>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#,
            NS_DC = xmp::NS_DC,
            NS_PHOTOSHOP = xmp::NS_PHOTOSHOP,
        )
    };
    let title = |dc_title: &str| {
        Xmp::parse(packet(dc_title).as_bytes())
            .expect("parse")
            .title()
            .map(str::to_owned)
    };
    let alternatives = r#"<dc:title><rdf:Alt><rdf:li xml:lang="fr-FR">Plage</rdf:li>
        <rdf:li xml:lang="x-default">Beach</rdf:li></rdf:Alt></dc:title>"#;
    assert_eq!(title(alternatives).as_deref(), Some("Beach"));
    let one = r#"<dc:title><rdf:Alt><rdf:li xml:lang="fr-FR">Plage</rdf:li></rdf:Alt></dc:title>"#;
    assert_eq!(title(one).as_deref(), Some("Plage"));
    let blank =
        r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default"> </rdf:li></rdf:Alt></dc:title>"#;
    assert_eq!(title(blank).as_deref(), Some("Headline"));
    assert_eq!(title("").as_deref(), Some("Headline"));
    assert_eq!(one_line(" Beach\n"), Some("Beach".to_owned()));
    assert_eq!(one_line("Two\nlines"), None);
}

#[test]
fn a_user_comment_is_read_in_its_character_code() {
    let comment = |code: &[u8], text: &[u8], little_endian: bool| {
        user_comment(&Value::Undefined([code, text].concat(), 0), little_endian)
    };
    assert_eq!(
        comment(b"ASCII\0\0\0", b"Hello ", false).as_deref(),
        Some("Hello")
    );
    let utf16 = |text: &str, little: bool| -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|unit| {
                if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                }
            })
            .collect()
    };
    for little_endian in [false, true] {
        assert_eq!(
            comment(b"UNICODE\0", &utf16("Été", little_endian), little_endian).as_deref(),
            Some("Été")
        );
    }
    assert_eq!(
        comment(&[0; 8], "Café".as_bytes(), false).as_deref(),
        Some("Café")
    );
    // Cameras pad an empty comment.
    assert_eq!(comment(b"ASCII\0\0\0", &[b' '; 32], false), None);
    assert_eq!(comment(&[0; 8], &[0; 32], false), None);
    assert_eq!(
        comment(b"ASCII\0\0\0", b"Kept\0left-over", false).as_deref(),
        Some("Kept")
    );
    assert_eq!(comment(b"JIS\0\0\0\0\0", b"\x1b$B", false), None);
    assert_eq!(comment(b"ASCII", b"", false), None);
}

#[test]
fn a_sidecar_states_its_original_date_but_not_the_digitised_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sidecar = |name: &str, attributes: &str| {
        let text = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:exif="{NS_EXIF}" xmlns:photoshop="{NS_PHOTOSHOP}"
                xmlns:xmp="{NS_XMP}" {attributes}/></rdf:RDF></x:xmpmeta>"#,
            NS_EXIF = xmp::NS_EXIF,
            NS_PHOTOSHOP = xmp::NS_PHOTOSHOP,
            NS_XMP = xmp::NS_XMP,
        );
        write_fixture(&dir, name, text.as_bytes())
    };
    let date = |text| xmp::parse_date_time(text).expect("date");
    let read_sidecar_capture_time =
        |path: &Path| read_sidecar(path).and_then(|sidecar| sidecar.captured);

    let both = sidecar(
        "both.jpg.xmp",
        r#"exif:DateTimeOriginal="1990-06-15T12:00:00+02:00" photoshop:DateCreated="1991-01-01T00:00:00""#,
    );
    assert_eq!(
        read_sidecar_capture_time(&both),
        Some(date("1990-06-15T12:00:00+02:00"))
    );
    // Darktable's own form is not an XMP date: the next one is read.
    let darktable = sidecar(
        "darktable.jpg.xmp",
        r#"exif:DateTimeOriginal="2019:08:01 18:28:42.000" photoshop:DateCreated="1990-06-15T12:00:00""#,
    );
    assert_eq!(
        read_sidecar_capture_time(&darktable),
        Some(date("1990-06-15T12:00:00"))
    );
    let digitised = sidecar("scan.jpg.xmp", r#"xmp:CreateDate="2016-05-21T14:03:27""#);
    assert_eq!(read_sidecar_capture_time(&digitised), None);

    let link = dir.path().join("link.jpg.xmp");
    std::os::unix::fs::symlink(&both, &link).expect("link");
    assert_eq!(read_sidecar_capture_time(&link), None);
    assert_eq!(
        read_sidecar_capture_time(&dir.path().join("none.jpg.xmp")),
        None
    );
    let malformed = write_fixture(&dir, "malformed.jpg.xmp", b"<x:xmpmeta");
    assert_eq!(read_sidecar_capture_time(&malformed), None);
}

#[test]
fn a_sidecar_states_the_orientation_a_photo_is_shown_in() {
    let dir = tempfile::tempdir().expect("temp dir");
    let orientation = |name: &str, value: &str| {
        let text = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:tiff="{NS_TIFF}" tiff:Orientation="{value}"/></rdf:RDF></x:xmpmeta>"#,
            NS_TIFF = xmp::NS_TIFF,
        );
        read_sidecar(&write_fixture(&dir, name, text.as_bytes()))
            .expect("sidecar")
            .orientation
    };
    assert_eq!(
        orientation("right.jpg.xmp", "6"),
        Some(Orientation::Rotate90)
    );
    assert_eq!(
        orientation("upright.jpg.xmp", "1"),
        Some(Orientation::Normal)
    );
    // Not an Exif orientation: none is read.
    assert_eq!(orientation("nine.jpg.xmp", "9"), None);
    assert_eq!(orientation("word.jpg.xmp", "right"), None);
}

#[test]
fn a_sidecar_states_the_position_set_by_hand() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut count = 0;
    let mut position = |latitude: &str, longitude: &str| {
        count += 1;
        let text = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:exif="{NS_EXIF}" exif:GPSLatitude="{latitude}" exif:GPSLongitude="{longitude}"/></rdf:RDF></x:xmpmeta>"#,
            NS_EXIF = xmp::NS_EXIF,
        );
        read_sidecar(&write_fixture(
            &dir,
            &format!("{count}.jpg.xmp"),
            text.as_bytes(),
        ))
        .expect("sidecar")
        .position
    };
    let close = |position: Option<(f64, f64)>, latitude: f64, longitude: f64| {
        position.is_some_and(|(a, b)| (a - latitude).abs() < 1e-9 && (b - longitude).abs() < 1e-9)
    };
    // Degrees and decimal minutes, as Glister writes them.
    assert!(close(
        position("48,51.396000N", "2,21.132000E"),
        48.8566,
        2.3522
    ));
    assert!(close(
        position("33,52.200000S", "151,12.600000W"),
        -33.87,
        -151.21
    ));
    // Degrees, minutes and seconds.
    assert!(close(position("48,51,36N", "2,21,0E"), 48.86, 2.35));
    // Neither without the other, nor what is not a coordinate.
    assert_eq!(position("48,51.396000N", ""), None);
    assert_eq!(position("48.8566", "2.3522"), None);
    assert_eq!(position("48,61.0N", "2,21.0E"), None);
    assert_eq!(position("91,0.0N", "2,21.0E"), None);
    assert_eq!(position("48,51.0E", "2,21.0E"), None);
    assert_eq!(position("-48,51.0N", "2,21.0E"), None);
}

#[test]
fn a_sidecar_states_its_title_and_description_as_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    let title = "<b> & \"quoted\" 'too' \u{1F305}\nsecond line\r\nthird ";
    let sidecar = write_fixture(
        &dir,
        "photo.jpg.xmp",
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
             <rdf:Description rdf:about=\"\" xmlns:dc=\"{NS_DC}\">\
             <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">&lt;b&gt; &amp; &quot;quoted&quot; \
             &apos;too&apos; \u{1F305}\nsecond line&#xD;\nthird </rdf:li></rdf:Alt></dc:title>\
             <dc:description><rdf:Alt><rdf:li xml:lang=\"fr-FR\">Plage</rdf:li>\
             <rdf:li xml:lang=\"x-default\">Beach</rdf:li></rdf:Alt></dc:description>\
             </rdf:Description></rdf:RDF></x:xmpmeta>",
            NS_DC = xmp::NS_DC,
        )
        .as_bytes(),
    );

    assert_eq!(
        read_sidecar(&sidecar),
        Some(SidecarMetadata {
            captured: None,
            title: Some(title.to_owned()),
            description: Some("Beach".to_owned()),
            orientation: None,
            edits: None,
            position: None,
        })
    );

    let blank = write_fixture(
        &dir,
        "blank.jpg.xmp",
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
             xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
             <rdf:Description rdf:about=\"\" xmlns:dc=\"{NS_DC}\">\
             <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\"> </rdf:li></rdf:Alt></dc:title>\
             </rdf:Description></rdf:RDF></x:xmpmeta>",
            NS_DC = xmp::NS_DC,
        )
        .as_bytes(),
    );
    assert_eq!(read_sidecar(&blank), Some(SidecarMetadata::default()));
}

/// A WebP file of `chunks` (four-character code, payload), each padded to
/// an even size, after a `VP8X` header for a 64 × 48 image.
fn webp(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let vp8x: &[u8] = &[0, 0, 0, 0, 63, 0, 0, 47, 0, 0];
    let mut body = b"WEBP".to_vec();
    for (kind, payload) in std::iter::once((b"VP8X", vp8x)).chain(chunks.iter().copied()) {
        body.extend_from_slice(kind);
        body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        body.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut file = b"RIFF".to_vec();
    file.extend_from_slice(&(body.len() as u32).to_le_bytes());
    file.extend_from_slice(&body);
    file
}

/// The EXIF block (TIFF structure) a JPEG of `metadata` carries.
fn exif_block(metadata: &PhotoMetadata) -> Vec<u8> {
    let jpeg = synthetic::jpeg(&pixels(), 64, 48, metadata, None).expect("encode");
    synthetic::jpeg_segments(&jpeg)
        .into_iter()
        .find_map(|(marker, payload)| {
            let exif = payload.strip_prefix(b"Exif\0\0")?;
            (marker == 0xE1).then(|| exif.to_vec())
        })
        .expect("EXIF segment")
}

/// The `EXIF` chunk is found past other chunks, odd-sized ones padded; one
/// that claims more than the file holds, or more than 4 MiB, is not read.
#[test]
fn a_webp_exif_chunk_is_found_and_bounded() {
    let dir = tempfile::tempdir().expect("temp dir");
    let exif = exif_block(&full_metadata());
    let found = webp(&[(b"ICCP", &b"odd"[..]), (b"EXIF", &exif)]);
    let read = read_photo_metadata(&write_fixture(&dir, "a.webp", &found)).expect("read");
    assert_eq!(read.format, ImageFormat::Webp);
    assert_eq!(read.display_size(), (48, 64));
    assert_eq!(read.captured, full_metadata().captured);

    // A header claiming 1 GiB over 16 bytes of data.
    let mut claimed = webp(&[(b"EXIF", &[0; 16])]);
    let at = claimed.len() - 16 - 4;
    claimed[at..at + 4].copy_from_slice(&(1u32 << 30).to_le_bytes());
    let oversized = webp(&[(b"EXIF", &vec![0; 4 * 1024 * 1024 + 2])]);
    for (name, bytes) in [("claimed.webp", claimed), ("oversized.webp", oversized)] {
        let read = read_photo_metadata(&write_fixture(&dir, name, &bytes)).expect(name);
        assert_eq!(
            (read.format, read.display_size(), read.captured),
            (ImageFormat::Webp, (64, 48), None),
            "{name}"
        );
    }
}

/// RFC 7932 streams decode; large-window ones, which the decoder accepts
/// unless told otherwise, are refused.
#[test]
fn brotli_large_window_streams_are_refused() {
    use std::io::Read as _;

    // An empty stream, 64 KiB window: WBITS 0, then ISLAST and ISLASTEMPTY.
    assert_eq!(container::decompress_brotli(&[0x06]), Some(Vec::new()));
    // The same with the large-window marker (WBITS 0x11) and a 1 GiB window.
    let large = [0x11, 0b1101_1110];
    let mut default = Vec::new();
    brotli_decompressor::Decompressor::new(&large[..], 4096)
        .read_to_end(&mut default)
        .expect("the decoder's default accepts large windows");
    assert!(default.is_empty());
    assert_eq!(container::decompress_brotli(&large), None);
}

#[test]
fn a_sidecar_states_the_edits_glister_wrote_there() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sidecar = |name: &str, properties: &str| {
        write_fixture(
            &dir,
            name,
            format!(
                "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
                 xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
                 <rdf:Description rdf:about=\"\" \
                 xmlns:glister=\"https://open-glister.github.io/glister/ns/edits/2.0/\" \
                 {properties}/></rdf:RDF></x:xmpmeta>"
            )
            .as_bytes(),
        )
    };
    let edits = |path: PathBuf| read_sidecar(&path).expect("a sidecar").edits;

    let all = sidecar(
        "all.jpg.xmp",
        "glister:Straighten=\"-2.5\" glister:Crop=\"100 30 299 269\" \
         glister:RedEyes=\"120,80,9 40,41,5\" glister:BlackPoint=\"12\" \
         glister:WhitePoint=\"255\" glister:Exposure=\"0.5\" glister:Contrast=\"0\" \
         glister:Highlights=\"0\" glister:Shadows=\"0\" glister:Temperature=\"0\" \
         glister:Tint=\"0\" glister:Saturation=\"0\"",
    );
    let wanted = Edits {
        red_eyes: vec![
            RedEye {
                center_x: 120,
                center_y: 80,
                radius: 9,
            },
            RedEye {
                center_x: 40,
                center_y: 41,
                radius: 5,
            },
        ],
        straighten_degrees: Some(-2.5),
        crop: Some(CropBox::new(100, 30, 299, 269)),
        adjustments: Some(Adjustments {
            black_point: 12,
            exposure: 0.5,
            ..Adjustments::default()
        }),
    };
    assert_eq!(edits(all), Some(wanted.to_text()));

    // A value that does not read is left out, and one out of its range
    // brought back in.
    let odd = sidecar(
        "odd.jpg.xmp",
        "glister:Straighten=\"200\" glister:Crop=\"1 2 3\" glister:RedEyes=\"5,6,7 x,1,2\"",
    );
    let eye = Edits {
        red_eyes: vec![RedEye {
            center_x: 5,
            center_y: 6,
            radius: 7,
        }],
        straighten_degrees: Some(glister_edits::MAX_STRAIGHTEN),
        ..Edits::default()
    };
    assert_eq!(edits(odd), Some(eye.to_text()));
    let none = sidecar(
        "none.jpg.xmp",
        "glister:Straighten=\"0\" glister:Exposure=\"0\"",
    );
    assert_eq!(edits(none), None);
}
