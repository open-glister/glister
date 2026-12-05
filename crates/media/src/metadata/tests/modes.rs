// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Night Sight, Portrait and Screenshot, from the metadata and the name.

use std::ffi::OsStr;

use super::*;

fn special_types(values: &str) -> Xmp {
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:GCamera="{NS_GCAMERA}" xmlns:exif="{NS_EXIF}">{values}</rdf:Description>
        </rdf:RDF></x:xmpmeta>"#,
        NS_GCAMERA = xmp::NS_GCAMERA,
        NS_EXIF = xmp::NS_EXIF,
    );
    Xmp::parse(packet.as_bytes()).expect("parse")
}

fn bag(items: &[&str]) -> String {
    let items: String = items
        .iter()
        .map(|item| format!("<rdf:li>{item}</rdf:li>"))
        .collect();
    format!("<GCamera:SpecialTypeID><rdf:Bag>{items}</rdf:Bag></GCamera:SpecialTypeID>")
}

#[test]
fn google_camera_special_types_declare_night_sight_and_portrait() {
    let dir = tempfile::tempdir().expect("temp dir");
    for (night, portrait) in [(true, false), (false, true), (true, true)] {
        let mut expected = full_metadata();
        expected.capture_modes.night = night;
        expected.capture_modes.portrait = portrait;
        let jpeg = synthetic::jpeg(&pixels(), 64, 48, &expected, None).expect("encode");
        let read = read_photo_metadata(&write_fixture(&dir, "a.jpg", &jpeg)).expect("read");
        assert_round_trip(read, expected.clone());

        expected.format = ImageFormat::Png;
        let png = synthetic::png(&pixels(), 64, 48, &expected).expect("encode");
        let read = read_photo_metadata(&write_fixture(&dir, "a.png", &png)).expect("read");
        assert_round_trip(read, expected);
    }
}

#[test]
fn other_or_malformed_special_types_declare_nothing() {
    let prefix = xmp::SPECIAL_TYPE_PREFIX;
    let xmp = special_types(&bag(&[
        &format!("{prefix}PHOTOSPHERE"),
        &format!("{prefix}NIGHTLY"),
        &format!("{prefix}portrait"),
        "SpecialType-NIGHT",
        "com.example.camera.specialtype.SpecialType-PORTRAIT",
    ]));
    assert!(!xmp.has_special_type("NIGHT"));
    assert!(!xmp.has_special_type("PORTRAIT"));
    // The value read in another namespace is not Google Camera's.
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:GCamera="http://example.com/camera/">
        <GCamera:SpecialTypeID><rdf:Bag><rdf:li>{prefix}NIGHT</rdf:li></rdf:Bag></GCamera:SpecialTypeID>
        </rdf:Description></rdf:RDF></x:xmpmeta>"#
    );
    let xmp = Xmp::parse(packet.as_bytes()).expect("parse");
    assert!(!xmp.has_special_type("NIGHT"));
    // One mode among others, and the simple form, are read.
    let xmp = special_types(&bag(&[
        &format!("{prefix}MOTION_PHOTO"),
        &format!(" {prefix}NIGHT "),
    ]));
    assert!(xmp.has_special_type("NIGHT"));
    let xmp = special_types(&format!(
        "<GCamera:SpecialTypeID>{prefix}PORTRAIT</GCamera:SpecialTypeID>"
    ));
    assert!(xmp.has_special_type("PORTRAIT"));
}

#[test]
fn a_screenshot_comment_counts_only_without_a_camera() {
    let dir = tempfile::tempdir().expect("temp dir");
    // XMP `exif:UserComment`, as a language alternative.
    let mut expected = bare_metadata(ImageFormat::Png);
    expected.capture_modes.screenshot = true;
    let png = synthetic::png(&pixels(), 64, 48, &expected).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "a.png", &png)).expect("read");
    assert_eq!(read, expected);
    // EXIF `UserComment`.
    let mut expected = bare_metadata(ImageFormat::Png);
    expected.comment = Some("Screenshot".into());
    let png = synthetic::png(&pixels(), 64, 48, &expected).expect("encode");
    let read = read_photo_metadata(&write_fixture(&dir, "b.png", &png)).expect("read");
    expected.capture_modes.screenshot = true;
    assert_eq!(read, expected);
    // A camera's picture with the same comment, or with its make or model
    // alone, is no screenshot.
    for (make, model) in [
        (Some("Google"), Some("Pixel 9 Pro")),
        (Some("Google"), None),
        (None, Some("Pixel 9 Pro")),
    ] {
        let mut metadata = bare_metadata(ImageFormat::Png);
        metadata.camera_make = make.map(str::to_owned);
        metadata.camera_model = model.map(str::to_owned);
        metadata.comment = Some("Screenshot".into());
        metadata.capture_modes.screenshot = true;
        let png = synthetic::png(&pixels(), 64, 48, &metadata).expect("encode");
        let read = read_photo_metadata(&write_fixture(&dir, "c.png", &png)).expect("read");
        assert!(!read.capture_modes.screenshot, "{make:?} {model:?}");
    }
    // Another comment is not the screenshot's.
    for comment in ["Screenshots", "screenshot", "Screenshot of the menu"] {
        let mut metadata = bare_metadata(ImageFormat::Png);
        metadata.comment = Some(comment.into());
        let png = synthetic::png(&pixels(), 64, 48, &metadata).expect("encode");
        let read = read_photo_metadata(&write_fixture(&dir, "d.png", &png)).expect("read");
        assert!(!read.capture_modes.screenshot, "{comment}");
    }
}

fn pixel() -> PhotoMetadata {
    full_metadata()
}

fn from_name(name: &str, metadata: &PhotoMetadata) -> CaptureModes {
    capture_modes_from_name(OsStr::new(name), metadata)
}

#[test]
fn pixel_names_state_night_sight_and_portrait() {
    let night = CaptureModes {
        night: true,
        ..CaptureModes::default()
    };
    let portrait = CaptureModes {
        portrait: true,
        ..CaptureModes::default()
    };
    for (name, modes) in [
        ("PXL_20200820_143015285.NIGHT.jpg", night),
        ("PXL_20200820_143015285.NIGHT.RAW-01.MP.COVER.jpg", night),
        ("PXL_20200820_143015285.NIGHT.JPEG", night),
        ("PXL_20200820_143019420.PORTRAIT.jpg", portrait),
        ("PXL_20200820_143019420.PORTRAIT-01.COVER.jpg", portrait),
        ("PXL_20200820_143019420.PORTRAIT-02.ORIGINAL.jpg", portrait),
    ] {
        assert_eq!(from_name(name, &pixel()), modes, "{name}");
    }
}

#[test]
fn near_miss_pixel_names_state_nothing() {
    for name in [
        "PXL_20200820_141005222.jpg",
        "PXL_20200820_141005222.MP.jpg",
        "PXL_20200820_143015285.NIGHTLY.jpg",
        "PXL_20200820_143015285.night.jpg",
        "PXL_20200820_143015285_NIGHT.jpg",
        "PXL_20200820_143015285.NIGHT~2.jpg",
        "PXL_20200820_143015285.NIGHT.png",
        "PXL_20200820_143015285.NIGHT.dng",
        "PXL_20200820_143015285..NIGHT.jpg",
        "PXL_20200820_143015285.NIGHT",
        "PXL_2020082_1430152850.NIGHT.jpg",
        "PXL_20200820_14301528.NIGHT.jpg",
        "PXL_2020O820_143015285.NIGHT.jpg",
        "IMG_20200820_143015285.NIGHT.jpg",
        "xPXL_20200820_143015285.NIGHT.jpg",
        "PXL_20200820_143019420.PORTRAITS.jpg",
        "PXL_20200820_143019420.PORTRAIT-1.jpg",
        "PXL_20200820_143019420.PORTRAIT-001.jpg",
        "PXL_20200820_143019420.PORTRAIT-0A.jpg",
        "00100lrPORTRAIT_00100_BURST20200418222652648_COVER.jpg",
        "Night.jpg",
        "PORTRAIT.jpg",
    ] {
        assert_eq!(from_name(name, &pixel()), CaptureModes::default(), "{name}");
    }
    // A Pixel name on a picture that is not a Pixel's.
    let mut other = pixel();
    other.camera_make = Some("samsung".into());
    assert_eq!(
        from_name("PXL_20200820_143015285.NIGHT.jpg", &other),
        CaptureModes::default()
    );
    other.camera_make = None;
    assert_eq!(
        from_name("PXL_20200820_143019420.PORTRAIT.jpg", &other),
        CaptureModes::default()
    );
}

#[test]
fn screenshot_names_count_only_without_a_camera() {
    let screenshot = CaptureModes {
        screenshot: true,
        ..CaptureModes::default()
    };
    let no_camera = bare_metadata(ImageFormat::Png);
    for name in [
        "Screenshot_20201215-090626.png",
        "Screenshot_20201215-090626.jpg",
        "Screenshot_20201215-090626.webp",
        "Screenshot_20201215-090626-display-1.png",
        "Screenshot from 2022-02-02 10-11-59.png",
        "Screenshot From 2017-05-21 12-24-03.png",
        "Screenshot From 2017-05-21 12-24-03-2.png",
        "Capture d\u{2019}écran du 2024-03-09 08-15-00.png",
    ] {
        assert_eq!(from_name(name, &no_camera), screenshot, "{name}");
        // A camera's photo named like a screenshot is none.
        assert_eq!(from_name(name, &pixel()), CaptureModes::default(), "{name}");
        let mut model_only = bare_metadata(ImageFormat::Png);
        model_only.camera_model = Some("Pixel 9 Pro".into());
        assert_eq!(
            from_name(name, &model_only),
            CaptureModes::default(),
            "{name}"
        );
    }
    for name in [
        "Screenshot.png",
        "Screenshot_2020121-090626.png",
        "Screenshot_20201215_090626.png",
        "Screenshot_20201215-090626_Chrome.jpg",
        "Screenshot_20201215-090626-display-.png",
        "Screenshot_20201215-090626.gif",
        "screenshot_20201215-090626.png",
        "Screenshot_20201215-090626.png.jpg",
        "Screenshot from 2022-02-02 10:11:59.png",
        "Screenshot from 2022-02-02 10-11-59.jpg",
        "Screenshot from 2022-02-02 10-11-59 (1).png",
        "Screenshot from 2022-02-02 10-11-59-.png",
        "Screenshot from 2022-02-02.png",
        "Screenshot  from 2022-02-02 10-11-59.png",
        "My Screenshot from 2022-02-02 10-11-59.png",
        "Capture d'écran du 2024-03-09 08-15-00.png",
        "Capture d\u{2019}écran du 2024-03-09 08-15.png",
        "Screenshot 2024-03-09 at 08.15.00.png",
    ] {
        assert_eq!(
            from_name(name, &no_camera),
            CaptureModes::default(),
            "{name}"
        );
    }
}
