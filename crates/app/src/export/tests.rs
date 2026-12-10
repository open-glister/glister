// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Exports from originals in a temporary folder into another: the copies'
//! size, orientation, names and metadata, what location data can never
//! reach them, and the originals left byte for byte as they were.

use std::{
    collections::BTreeMap,
    fs::File,
    io::Write,
    time::{Duration, SystemTime},
};

use glister_domain::{
    CaptureFacts, CaptureModes, GeoPoint, LocalDateTime, Orientation, PixelSize, RelativePath,
    UtcOffset,
};
use glister_media::{
    decode_photo,
    metadata::{self, ImageFormat, PhotoMetadata, read_photo_metadata},
    synthetic::{self, ifd0_tags, jpeg_segments},
};

use super::*;
use crate::folder_import::{Disk, set_library_folder};

/// The EXIF IFD0 entry pointing to the GPS IFD.
const GPS_IFD_POINTER: u16 = 0x8825;
const APP0: u8 = 0xE0;
const APP1: u8 = 0xE1;
const START_OF_SCAN: u8 = 0xDA;

/// What the originals' location metadata says, in every form: none of it
/// may reach a copy made without the location.
const PLACE_WORDS: [&str; 6] = [
    "Paris",
    "France",
    "Ile-de-France",
    "Champ-de-Mars",
    "Eiffel",
    "48,51.5022N",
];
/// The names of location fields in XMP and IPTC.
const LOCATION_FIELDS: [&str; 12] = [
    "GPS",
    "exif:GPS",
    "Iptc4xmpCore",
    "Location",
    "City",
    "State",
    "Country",
    "Sublocation",
    "photoshop:",
    "Photoshop 3.0",
    "8BIM",
    "iptc",
];

/// Where the originals were taken.
const PLACE: GeoPoint = GeoPoint {
    latitude: 48.858_37,
    longitude: 2.294_48,
};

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

/// An XMP packet locating the picture in every way XMP can, as editors
/// and phones write them, with a title.
fn location_xmp() -> Vec<u8> {
    let packet = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
        xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
        xmlns:exif=\"http://ns.adobe.com/exif/1.0/\" \
        xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\" \
        xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\" \
        xmlns:Iptc4xmpExt=\"http://iptc.org/std/Iptc4xmpExt/2008-02-29/\" \
        xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
        exif:GPSLatitude=\"48,51.5022N\" exif:GPSLongitude=\"2,17.6688E\" \
        exif:GPSAltitude=\"35/1\" photoshop:City=\"Paris\" photoshop:State=\"Ile-de-France\" \
        photoshop:Country=\"France\" Iptc4xmpCore:Location=\"Champ-de-Mars\" \
        Iptc4xmpCore:CountryCode=\"FR\">\
        <Iptc4xmpExt:LocationShown><rdf:Bag><rdf:li rdf:parseType=\"Resource\">\
        <Iptc4xmpExt:Sublocation>Eiffel Tower</Iptc4xmpExt:Sublocation>\
        </rdf:li></rdf:Bag></Iptc4xmpExt:LocationShown>\
        <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Holiday</rdf:li></rdf:Alt></dc:title>\
        </rdf:Description></rdf:RDF></x:xmpmeta>";
    [
        b"http://ns.adobe.com/xap/1.0/\0".as_slice(),
        packet.as_bytes(),
    ]
    .concat()
}

/// A Photoshop `APP13` segment holding IPTC-IIM City, Sub-location and
/// Country.
fn location_iptc() -> Vec<u8> {
    let mut iptc = Vec::new();
    for (dataset, text) in [(90, "Paris"), (92, "Champ-de-Mars"), (101, "France")] {
        iptc.extend_from_slice(&[0x1C, 2, dataset]);
        iptc.extend_from_slice(&(text.len() as u16).to_be_bytes());
        iptc.extend_from_slice(text.as_bytes());
    }
    if iptc.len() % 2 == 1 {
        iptc.push(0);
    }
    let mut segment = b"Photoshop 3.0\08BIM\x04\x04\0\0".to_vec();
    segment.extend_from_slice(&(iptc.len() as u32).to_be_bytes());
    segment.extend_from_slice(&iptc);
    segment
}

/// `jpeg` with `segments` inserted right after its start.
fn with_segments(jpeg: &[u8], segments: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    for (marker, payload) in segments {
        out.extend_from_slice(&[0xFF, *marker]);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
    }
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// A `width × height` JPEG as a phone writes it, shown with
/// `orientation`, taken in Paris on 2024-07-14 at 12:00 (UTC+2): EXIF with
/// the camera and a GPS IFD, XMP with location fields and a title, and
/// IPTC with the place's names.
fn located_original(width: u16, height: u16, orientation: metadata::Orientation) -> Vec<u8> {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 0,
        height: 0,
        orientation,
        captured: Some(metadata::CaptureTime {
            year: 2024,
            month: 7,
            day: 14,
            hour: 12,
            minute: 0,
            second: 0,
            nanosecond: 0,
            utc_offset_minutes: Some(120),
        }),
        camera_make: Some("Google".into()),
        camera_model: Some("Pixel 9 Pro".into()),
        lens: None,
        f_number: Some(1.68),
        exposure_time: None,
        iso: Some(50),
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: Some(metadata::GpsPosition {
            latitude: PLACE.latitude,
            longitude: PLACE.longitude,
            altitude_m: Some(35.0),
        }),
        title: None,
        comment: None,
        image_description: None,
        capture_modes: metadata::CaptureModes::default(),
    };
    let jpeg =
        synthetic::jpeg(&halves(width, height), width, height, &metadata, None).expect("encode");
    with_segments(&jpeg, &[(APP1, location_xmp()), (0xED, location_iptc())])
}

/// What the library holds about a photo read from [`located_original`]
/// at `path`, `width × height` as stored, with its date changed in
/// Glister to 2001-02-03 04:05:06 (UTC−5).
fn library_item(path: &str, width: u32, height: u32, orientation: Orientation) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("path"),
        file_size: 50_000,
        mime_type: "image/jpeg".to_owned(),
        captured: Some(glister_domain::CaptureTime {
            local: LocalDateTime::from_seconds(981_173_106),
            utc_offset: UtcOffset::from_seconds(-5 * 3600),
        }),
        imported_at_unix: 1_000,
        import_batch: 1_000,
        pixel_size: PixelSize::new(width, height),
        orientation,
        video_duration: None,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: Some("Holiday".to_owned()),
        comment: Some("A sunny day".to_owned()),
        event: None,
        facts: CaptureFacts {
            camera_make: Some("Google".into()),
            camera_model: Some("Pixel 9 Pro".into()),
            lens: None,
            f_number: Some(1.68),
            exposure_time_seconds: Some(1.0 / 640.0),
            iso: Some(50),
            focal_length_mm: None,
            focal_length_35mm: Some(24),
            location: Some(PLACE),
            modes: CaptureModes::empty(),
        },
    }
}

/// Originals in one temporary folder, copies going to another.
struct Fixture {
    _dir: tempfile::TempDir,
    originals: PathBuf,
    copies: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let originals = dir.path().join("originals");
        let copies = dir.path().join("copies");
        fs::create_dir_all(&originals).expect("originals");
        fs::create_dir_all(&copies).expect("copies");
        Self {
            _dir: dir,
            originals,
            copies,
        }
    }

    /// Writes a [`located_original`] at `name` in the originals' folder,
    /// with a sidecar, and returns it with what the library holds.
    fn original(&self, name: &str, width: u16, height: u16) -> Original {
        let path = self.originals.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folders");
        fs::write(
            &path,
            located_original(width, height, metadata::Orientation::Normal),
        )
        .expect("write");
        fs::write(
            glister_metadata_writer::sidecar_path(&path),
            b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>",
        )
        .expect("sidecar");
        Original {
            item: library_item(
                name,
                u32::from(width),
                u32::from(height),
                Orientation::Normal,
            ),
            path,
            edited: None,
            tags: SidecarKeywords::default(),
        }
    }

    /// What the library holds of the video at `name` in the originals'
    /// folder.
    fn video(&self, name: &str) -> Original {
        let path = self.originals.join(name);
        Original {
            item: MediaItem {
                kind: MediaKind::Video,
                mime_type: "video/mp4".to_owned(),
                file_size: fs::metadata(&path).map_or(0, |file| file.len()),
                ..library_item(name, 320, 240, Orientation::Normal)
            },
            path,
            edited: None,
            tags: SidecarKeywords::default(),
        }
    }

    fn settings(&self, long_edge: Option<u32>, metadata: MetadataChoice) -> Settings {
        Settings {
            long_edge,
            video_short_side: None,
            quality: 90,
            metadata,
            folder: self.copies.clone(),
        }
    }

    /// The copy named `name`.
    fn copy(&self, name: &str) -> Vec<u8> {
        fs::read(self.copies.join(name)).expect("the copy")
    }
}

fn run(originals: &[Original], settings: &Settings) -> Report {
    export(originals, settings, &Disk, &AtomicBool::new(false), &|_| {}).expect("export")
}

/// Every file under `folder` with its bytes and modification time.
fn tree(folder: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("list") {
            let path = entry.expect("entry").path();
            let metadata = fs::symlink_metadata(&path).expect("metadata");
            if metadata.is_dir() {
                folders.push(path);
            } else {
                let bytes = fs::read(&path).expect("read");
                files.insert(path, (bytes, metadata.modified().expect("time")));
            }
        }
    }
    files
}

/// The names in `folder`, hidden ones too, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn size_of(jpeg: &[u8]) -> (u32, u32) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let path = dir.path().join("copy.jpg");
    fs::write(&path, jpeg).expect("write");
    let read = read_photo_metadata(&path).expect("read");
    (read.width, read.height)
}

/// The bytes of a JPEG before its entropy-coded data: where any metadata
/// lies. Checks that nothing follows the image (a gain map, a video).
fn header(jpeg: &[u8]) -> &[u8] {
    let scan = jpeg
        .windows(2)
        .position(|pair| pair == [0xFF, START_OF_SCAN])
        .expect("a scan");
    // Entropy-coded data never holds FF D9: the first is the image's end.
    let end = scan
        + jpeg[scan..]
            .windows(2)
            .position(|pair| pair == [0xFF, 0xD9])
            .expect("an end");
    assert_eq!(end + 2, jpeg.len(), "nothing after the image");
    &jpeg[..scan]
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn copies_take_the_size_chosen_but_never_grow() {
    let fixture = Fixture::new();
    let original = fixture.original("IMG_1.jpg", 600, 400);
    let size = |long_edge| {
        let report = run(
            std::slice::from_ref(&original),
            &fixture.settings(long_edge, MetadataChoice::RemoveLocation),
        );
        assert_eq!(report.photos, 1);
        let copy = fixture.copy("IMG_1.jpg");
        fs::remove_file(fixture.copies.join("IMG_1.jpg")).expect("remove");
        size_of(&copy)
    };

    assert_eq!(size(None), (600, 400));
    assert_eq!(size(Some(300)), (300, 200));
    assert_eq!(size(Some(2048)), (600, 400), "never upscaled");
    assert_eq!(size(Some(3840)), (600, 400), "never upscaled");
}

#[test]
fn a_copy_is_upright_with_orientation_one() {
    let fixture = Fixture::new();
    // Stored 400 × 200 and shown turned 90° clockwise: red on top.
    let path = fixture.originals.join("turned.jpg");
    fs::write(
        &path,
        located_original(400, 200, metadata::Orientation::Rotate90),
    )
    .expect("write");
    let original = Original {
        path,
        item: library_item("turned.jpg", 400, 200, Orientation::Rotate90),
        edited: None,
        tags: SidecarKeywords::default(),
    };

    let report = run(
        &[original],
        &fixture.settings(Some(100), MetadataChoice::KeepLocation),
    );

    assert_eq!(report.photos, 1);
    let copy = fixture.copies.join("turned.jpg");
    let read = read_photo_metadata(&copy).expect("read");
    assert_eq!((read.width, read.height), (50, 100));
    assert_eq!(read.orientation, metadata::Orientation::Normal);
    let pixels = decode_photo(&copy, &gio::Cancellable::new()).expect("decode");
    let pixel = |x: u32, y: u32| {
        let at = ((y * pixels.width + x) * 3) as usize;
        (pixels.pixels[at], pixels.pixels[at + 2])
    };
    let ((top_red, top_blue), (bottom_red, bottom_blue)) = (pixel(25, 10), pixel(25, 90));
    assert!(top_red > 150 && top_blue < 80, "red on top");
    assert!(bottom_blue > 150 && bottom_red < 80, "blue below");
}

#[test]
fn a_copy_shows_the_photos_edits() {
    let fixture = Fixture::new();
    let path = fixture.originals.join("edited.jpg");
    fs::write(
        &path,
        located_original(400, 200, metadata::Orientation::Rotate90),
    )
    .expect("write");
    // Cropped to the stored pixels' red left half, made grey.
    let edited = glister_media::Edited::new(
        glister_edits::Edits {
            crop: Some(glister_edits::CropBox::new(0, 0, 199, 199)),
            adjustments: Some(glister_edits::Adjustments {
                saturation: -1.0,
                ..glister_edits::Adjustments::default()
            }),
            ..glister_edits::Edits::default()
        },
        metadata::Orientation::Rotate90,
    )
    .expect("edits");
    let original = Original {
        path,
        item: library_item("edited.jpg", 400, 200, Orientation::Rotate90),
        edited: Some(std::sync::Arc::new(edited)),
        tags: SidecarKeywords::default(),
    };

    let report = run(
        &[original],
        &fixture.settings(Some(100), MetadataChoice::KeepLocation),
    );

    assert_eq!(report.photos, 1);
    let copy = fixture.copies.join("edited.jpg");
    let pixels = decode_photo(&copy, &gio::Cancellable::new()).expect("decode");
    assert_eq!((pixels.width, pixels.height), (100, 100));
    let middle = (50 * 100 + 50) * 3;
    let pixel = &pixels.pixels[middle..middle + 3];
    assert!(
        pixel.iter().all(|channel| channel.abs_diff(pixel[0]) < 6) && pixel[0] > 60,
        "grey {pixel:?}"
    );
}

#[test]
fn a_copy_carries_the_librarys_values_its_edits_included() {
    let fixture = Fixture::new();
    let original = fixture.original("IMG_1.jpg", 64, 48);

    run(
        &[original],
        &fixture.settings(None, MetadataChoice::KeepLocation),
    );

    let read = read_photo_metadata(&fixture.copies.join("IMG_1.jpg")).expect("read");
    // The date set in Glister, not the file's.
    assert_eq!(
        read.captured,
        Some(metadata::CaptureTime {
            year: 2001,
            month: 2,
            day: 3,
            hour: 4,
            minute: 5,
            second: 6,
            nanosecond: 0,
            utc_offset_minutes: Some(-300),
        })
    );
    assert_eq!(read.camera_make.as_deref(), Some("Google"));
    assert_eq!(read.camera_model.as_deref(), Some("Pixel 9 Pro"));
    assert_eq!(read.f_number, Some(1.68));
    assert_eq!(read.iso, Some(50));
    assert_eq!(read.focal_length_35mm, Some(24));
    assert_eq!(read.title.as_deref(), Some("Holiday"));
    assert_eq!(read.comment.as_deref(), Some("A sunny day"));
    let gps = read.gps.expect("kept on request");
    assert!((gps.latitude - PLACE.latitude).abs() < 1e-6);
    assert!((gps.longitude - PLACE.longitude).abs() < 1e-6);
}

#[test]
fn without_location_no_field_locates_the_copy() {
    let fixture = Fixture::new();
    let original = fixture.original("IMG_1.jpg", 64, 48);
    let source = fs::read(&original.path).expect("read");
    // The original locates itself every way the test looks for.
    assert!(
        read_photo_metadata(&original.path)
            .expect("read")
            .gps
            .is_some()
    );
    for word in PLACE_WORDS.iter().chain(&LOCATION_FIELDS) {
        assert!(contains(header(&source), word), "the original has {word}");
    }

    run(
        std::slice::from_ref(&original),
        &fixture.settings(None, MetadataChoice::KeepLocation),
    );
    run(
        &[original],
        &fixture.settings(None, MetadataChoice::RemoveLocation),
    );

    // With the location kept, the GPS IFD is there: the checks below see it.
    let kept = fixture.copy("IMG_1.jpg");
    let exif = |jpeg: &[u8]| {
        jpeg_segments(jpeg)
            .into_iter()
            .find(|(marker, payload)| *marker == APP1 && payload.starts_with(b"Exif\0\0"))
            .map(|(_, payload)| payload[6..].to_vec())
            .expect("an EXIF block")
    };
    assert!(ifd0_tags(&exif(&kept)).contains(&GPS_IFD_POINTER));

    let removed = fixture.copy("IMG_1-1.jpg");
    let read = read_photo_metadata(&fixture.copies.join("IMG_1-1.jpg")).expect("read");
    assert_eq!(read.gps, None);
    assert!(
        read.captured.is_some() && read.title.is_some(),
        "the rest stays"
    );
    let tags = ifd0_tags(&exif(&removed));
    assert!(tags.contains(&0x0112), "orientation: {tags:x?}");
    assert!(!tags.contains(&GPS_IFD_POINTER), "{tags:x?}");
    let header = header(&removed);
    for word in PLACE_WORDS.iter().chain(&LOCATION_FIELDS) {
        assert!(!contains(header, word), "{word} in the copy");
    }
    // Only what the copy's metadata needs: JFIF, EXIF and the title's XMP.
    let apps: Vec<u8> = jpeg_segments(&removed)
        .iter()
        .map(|(marker, _)| *marker)
        .filter(|marker| (0xE0..=0xEF).contains(marker))
        .collect();
    assert_eq!(apps, [APP0, APP1, APP1]);
}

#[test]
fn a_place_set_by_hand_is_kept_or_removed_as_any_other() {
    let fixture = Fixture::new();
    // An old scan: its file states no position, the library holds the
    // town's, set by hand.
    let path = fixture.originals.join("scan.jpg");
    let jpeg = synthetic::jpeg(
        &halves(64, 48),
        64,
        48,
        &PhotoMetadata {
            gps: None,
            ..read_photo_metadata(&fixture.original("IMG_1.jpg", 64, 48).path).expect("read")
        },
        None,
    )
    .expect("encode");
    fs::write(&path, jpeg).expect("write");
    assert_eq!(read_photo_metadata(&path).expect("read").gps, None);
    let original = Original {
        path,
        item: library_item("scan.jpg", 64, 48, Orientation::Normal),
        edited: None,
        tags: SidecarKeywords::default(),
    };
    assert_eq!(original.item.facts.location, Some(PLACE));

    run(
        std::slice::from_ref(&original),
        &fixture.settings(None, MetadataChoice::KeepLocation),
    );
    run(
        &[original],
        &fixture.settings(None, MetadataChoice::RemoveLocation),
    );

    let kept = read_photo_metadata(&fixture.copies.join("scan.jpg")).expect("read");
    let gps = kept.gps.expect("kept on request");
    assert!((gps.latitude - PLACE.latitude).abs() < 1e-6);
    assert!((gps.longitude - PLACE.longitude).abs() < 1e-6);
    let removed = read_photo_metadata(&fixture.copies.join("scan-1.jpg")).expect("read");
    assert_eq!(removed.gps, None);
    assert!(removed.captured.is_some(), "the rest stays");
}

#[test]
fn without_any_metadata_only_the_pixels_remain() {
    let fixture = Fixture::new();
    let original = fixture.original("IMG_1.jpg", 64, 48);

    run(
        &[original],
        &fixture.settings(Some(32), MetadataChoice::RemoveAll),
    );

    let copy = fixture.copy("IMG_1.jpg");
    let apps: Vec<u8> = jpeg_segments(&copy)
        .iter()
        .map(|(marker, _)| *marker)
        .filter(|marker| (0xE0..=0xEF).contains(marker) || *marker == 0xFE)
        .collect();
    assert_eq!(apps, [APP0], "JFIF alone: no EXIF, XMP, IPTC or comment");
    let header = header(&copy);
    for word in ["Exif", "xmp", "8BIM", "Google", "Holiday", "A sunny day"] {
        assert!(!contains(header, word), "{word} in the copy");
    }
    let read = read_photo_metadata(&fixture.copies.join("IMG_1.jpg")).expect("read");
    assert_eq!((read.width, read.height), (32, 24));
    assert_eq!(
        (read.captured, read.camera_make, read.gps, read.title),
        (None, None, None, None)
    );
}

#[test]
fn a_name_taken_gets_the_next_free_one_and_is_never_replaced() {
    let fixture = Fixture::new();
    let first = fixture.original("2024/07/14/IMG_1.jpg", 64, 48);
    let second = fixture.original("2024/07/15/IMG_1.jpg", 64, 48);
    let scan = fixture.original("scans/IMG_1.png", 64, 48);
    fs::write(fixture.copies.join("IMG_1.jpg"), b"keep me").expect("write");
    fs::write(fixture.copies.join("IMG_1-2.jpg"), b"keep me too").expect("write");

    let report = run(
        &[first, second, scan],
        &fixture.settings(None, MetadataChoice::RemoveLocation),
    );

    assert_eq!(report.photos, 3);
    assert_eq!(
        names(&fixture.copies),
        [
            "IMG_1-1.jpg",
            "IMG_1-2.jpg",
            "IMG_1-3.jpg",
            "IMG_1-4.jpg",
            "IMG_1.jpg"
        ]
    );
    assert_eq!(fixture.copy("IMG_1.jpg"), b"keep me");
    assert_eq!(fixture.copy("IMG_1-2.jpg"), b"keep me too");
}

#[test]
fn originals_and_their_sidecars_stay_byte_for_byte() {
    let fixture = Fixture::new();
    let originals = [
        fixture.original("IMG_1.jpg", 64, 48),
        fixture.original("IMG_2.jpg", 80, 40),
    ];
    let before = tree(&fixture.originals);
    assert_eq!(before.len(), 4, "two photos and their sidecars");
    // Modification times have a coarse clock on some file systems.
    std::thread::sleep(Duration::from_millis(20));

    for choice in [
        MetadataChoice::KeepLocation,
        MetadataChoice::RemoveLocation,
        MetadataChoice::RemoveAll,
    ] {
        run(&originals, &fixture.settings(Some(32), choice));
    }

    assert_eq!(tree(&fixture.originals), before);
    assert_eq!(names(&fixture.copies).len(), 6);
}

#[test]
fn cancelling_stops_after_the_current_photo_and_keeps_the_copies() {
    let fixture = Fixture::new();
    let originals: Vec<Original> = (1..=3)
        .map(|number| fixture.original(&format!("IMG_{number}.jpg"), 64, 48))
        .collect();
    let cancel = AtomicBool::new(false);
    let seen = std::cell::RefCell::new(Vec::new());

    let report = export(
        &originals,
        &fixture.settings(None, MetadataChoice::RemoveLocation),
        &Disk,
        &cancel,
        &|progress| {
            seen.borrow_mut().push(progress);
            if progress.done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )
    .expect("export");

    assert!(report.cancelled);
    assert_eq!(report.photos, 1);
    assert_eq!(
        names(&fixture.copies),
        ["IMG_1.jpg"],
        "no temporary file left"
    );
    assert_eq!(
        seen.into_inner(),
        [
            Progress {
                done: 0,
                total: 3,
                part: 0.0
            },
            Progress {
                done: 1,
                total: 3,
                part: 0.0
            }
        ]
    );
}

/// A disk with only so many bytes free.
struct Small(u64);

impl Storage for Small {
    fn available(&self, _folder: &Path) -> io::Result<u64> {
        Ok(self.0)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }
}

/// A disk whose writes fail with `kind`.
struct Failing(io::ErrorKind);

impl Storage for Failing {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        Disk.available(folder)
    }

    fn write(&self, _file: &mut File, _bytes: &[u8]) -> io::Result<()> {
        Err(io::Error::from(self.0))
    }
}

#[test]
fn free_space_is_checked_before_anything_is_written() {
    let fixture = Fixture::new();
    let original = fixture.original("IMG_1.jpg", 600, 400);
    let settings = fixture.settings(Some(300), MetadataChoice::RemoveLocation);
    let cancel = AtomicBool::new(false);

    let refused = export(
        std::slice::from_ref(&original),
        &settings,
        &Small(FREE_SPACE_MARGIN),
        &cancel,
        &|_| {},
    );

    assert_eq!(
        refused,
        Err(ExportError::NotEnoughSpace {
            needed: 300 * 200,
            available: FREE_SPACE_MARGIN
        })
    );
    assert!(names(&fixture.copies).is_empty());
    let room = Small(FREE_SPACE_MARGIN + 300 * 200);
    let report = export(&[original], &settings, &room, &cancel, &|_| {}).expect("export");
    assert_eq!(report.photos, 1);
}

#[test]
fn failures_are_reported_and_leave_nothing_behind() {
    let fixture = Fixture::new();
    let good = fixture.original("IMG_1.jpg", 64, 48);
    let missing = Original {
        path: fixture.originals.join("gone.jpg"),
        item: library_item("gone.jpg", 64, 48, Orientation::Normal),
        edited: None,
        tags: SidecarKeywords::default(),
    };
    // Not a video, whatever its name says.
    fs::write(fixture.originals.join("clip.mp4"), b"not a video").expect("write");
    let video = fixture.video("clip.mp4");
    let settings = fixture.settings(None, MetadataChoice::RemoveLocation);
    let cancel = AtomicBool::new(false);
    let originals = [missing, video, good];

    let report = export(
        &originals,
        &settings,
        &Failing(io::ErrorKind::PermissionDenied),
        &cancel,
        &|_| {},
    )
    .expect("export");

    assert_eq!((report.photos, report.videos), (0, 0));
    assert_eq!(report.failed(Failure::Video), 1);
    assert_eq!(report.failed(Failure::Read), 1);
    assert_eq!(report.failed(Failure::Write), 1);
    assert_eq!(report.stopped, None);
    assert!(names(&fixture.copies).is_empty(), "no temporary file left");

    let full = export(
        &originals[2..],
        &settings,
        &Failing(io::ErrorKind::StorageFull),
        &cancel,
        &|_| {},
    )
    .expect("export");
    assert!(full.stopped.is_some() && full.failed.is_empty());
    assert!(names(&fixture.copies).is_empty());

    let gone = fixture.copies.join("gone");
    assert_eq!(
        export(
            &originals,
            &Settings {
                folder: gone.clone(),
                ..settings
            },
            &Disk,
            &cancel,
            &|_| {}
        ),
        Err(ExportError::FolderMissing(gone))
    );
}

#[test]
fn copies_to_share_keep_the_full_size_and_lose_the_location() {
    // As "Remove location" in a Share menu asks for them.
    let fixture = Fixture::new();
    let originals = [
        fixture.original("IMG_1.jpg", 64, 48),
        fixture.original("2024/IMG_2.jpg", 80, 40),
    ];
    let before = tree(&fixture.originals);
    let settings = Settings {
        quality: 95,
        ..fixture.settings(None, MetadataChoice::RemoveLocation)
    };

    let report = run(&originals, &settings);

    assert_eq!(
        report.copies,
        [
            fixture.copies.join("IMG_1.jpg"),
            fixture.copies.join("IMG_2.jpg")
        ]
    );
    for (copy, size) in report.copies.iter().zip([(64, 48), (80, 40)]) {
        let read = read_photo_metadata(copy).expect("read");
        assert_eq!(read.gps, None, "{}", copy.display());
        assert_eq!((read.width, read.height), size);
        assert!(read.captured.is_some(), "the rest stays");
    }
    assert_eq!(tree(&fixture.originals), before);
}

#[test]
fn the_originals_come_from_the_library_in_the_order_asked() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().join("library");
    fs::create_dir_all(&root).expect("library folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");
    set_library_folder(&library, root.clone()).expect("library folder");
    let items = vec![
        library_item("a.jpg", 64, 48, Orientation::Normal),
        library_item("b/c.jpg", 64, 48, Orientation::Normal),
    ];
    let ids = library
        .run(move |opened| opened.store.insert_items(&items))
        .recv_blocking()
        .expect("ran")
        .expect("insert");

    let originals = originals(&library, vec![ids[1], ids[0]]).expect("originals");

    let paths: Vec<PathBuf> = originals
        .into_iter()
        .map(|original| original.path)
        .collect();
    assert_eq!(paths, [root.join("b/c.jpg"), root.join("a.jpg")]);
}

#[test]
fn tags_reach_the_originals_only_once_turned_on() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().join("library");
    fs::create_dir_all(&root).expect("library folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");
    set_library_folder(&library, root).expect("library folder");
    let items = vec![
        library_item("a.jpg", 64, 48, Orientation::Normal),
        library_item("b.jpg", 64, 48, Orientation::Normal),
    ];
    let ids = library
        .run(move |opened| {
            let ids = opened.store.insert_items(&items)?;
            let places = opened.store.create_tag(
                &glister_domain::Tag {
                    name: "Places".to_owned(),
                    parent: None,
                },
                &[],
            )?;
            opened.store.create_tag(
                &glister_domain::Tag {
                    name: "Paris".to_owned(),
                    parent: Some(places),
                },
                &ids[..1],
            )?;
            Ok::<_, glister_library_store::StoreError>(ids)
        })
        .recv_blocking()
        .expect("ran")
        .expect("insert");
    let tags = |library: &Library| {
        originals(library, ids.clone())
            .expect("originals")
            .into_iter()
            .map(|original| original.tags)
            .collect::<Vec<_>>()
    };

    // Off in a new library: no copy lists tags.
    assert_eq!(
        tags(&library),
        [SidecarKeywords::default(), SidecarKeywords::default()]
    );

    library
        .run(|opened| opened.store.set_export_tags(true))
        .recv_blocking()
        .expect("ran")
        .expect("stored");
    assert_eq!(
        tags(&library),
        [
            SidecarKeywords {
                names: vec!["Paris".to_owned()],
                paths: vec!["Places|Paris".to_owned()],
            },
            SidecarKeywords::default(),
        ]
    );
}

#[test]
fn a_copy_lists_its_tags_unless_all_metadata_is_removed() {
    let fixture = Fixture::new();
    let untagged = fixture.original("IMG_1.jpg", 64, 48);
    let tagged = Original {
        tags: SidecarKeywords {
            names: vec!["Paris".to_owned()],
            paths: vec!["Places|Paris".to_owned()],
        },
        ..fixture.original("IMG_2.jpg", 64, 48)
    };

    run(
        &[untagged, tagged.clone()],
        &fixture.settings(None, MetadataChoice::RemoveLocation),
    );
    run(
        &[tagged],
        &fixture.settings(None, MetadataChoice::RemoveAll),
    );

    let untagged = fixture.copy("IMG_1.jpg");
    assert!(contains(header(&untagged), "Holiday"), "the title is there");
    assert!(!contains(header(&untagged), "subject"), "no keywords");
    let tagged = fixture.copy("IMG_2.jpg");
    assert!(contains(
        header(&tagged),
        "<dc:subject><rdf:Bag><rdf:li>Paris</rdf:li></rdf:Bag></dc:subject>"
    ));
    assert!(contains(
        header(&tagged),
        "<lr:hierarchicalSubject><rdf:Bag><rdf:li>Places|Paris</rdf:li></rdf:Bag>\
         </lr:hierarchicalSubject>"
    ));
    let bare = fixture.copy("IMG_2-1.jpg");
    for word in ["xmp", "subject", "Paris"] {
        assert!(!contains(header(&bare), word), "{word} in the copy");
    }
}

#[test]
fn videos_are_copied_among_the_photos_and_never_replace_a_file() {
    let fixture = Fixture::new();
    for name in ["VID_1.MP4", "VID_2.mp4"] {
        synthetic::video_clip(&fixture.originals.join(name), &synthetic::Clip::default())
            .expect("clip");
    }
    let originals = [
        fixture.video("VID_1.MP4"),
        fixture.original("IMG_1.jpg", 64, 48),
        fixture.video("VID_2.mp4"),
    ];
    let before = tree(&fixture.originals);
    // A file of the first video's name is there already.
    fs::write(fixture.copies.join("VID_1.MP4"), b"mine").expect("write");
    let seen = std::cell::RefCell::new(Vec::new());

    // As they are, with everything: the files themselves.
    let report = export(
        &originals,
        &fixture.settings(None, MetadataChoice::KeepLocation),
        &Disk,
        &AtomicBool::new(false),
        &|progress| seen.borrow_mut().push(progress),
    )
    .expect("export");

    assert_eq!((report.photos, report.videos), (1, 2));
    assert_eq!(report.not_reduced, 0);
    assert!(report.failed.is_empty());
    assert_eq!(
        report.copies,
        ["VID_1-1.MP4", "IMG_1.jpg", "VID_2.mp4"].map(|name| fixture.copies.join(name))
    );
    assert_eq!(
        names(&fixture.copies),
        ["IMG_1.jpg", "VID_1-1.MP4", "VID_1.MP4", "VID_2.mp4"],
        "no temporary file left"
    );
    assert_eq!(fixture.copy("VID_1.MP4"), b"mine");
    assert_eq!(
        fixture.copy("VID_1-1.MP4"),
        fs::read(fixture.originals.join("VID_1.MP4")).expect("original")
    );
    // Each item counts, and a video says how far it is.
    let seen = seen.into_inner();
    assert_eq!(
        seen.first().map(|first| (first.done, first.total)),
        Some((0, 3))
    );
    assert_eq!(
        seen.last().map(|last| (last.done, last.total)),
        Some((3, 3))
    );
    assert!(seen.iter().any(|step| step.done == 0 && step.part >= 1.0));
    assert!(seen.windows(2).all(|pair| {
        (pair[0].done as f64 + pair[0].part) <= (pair[1].done as f64 + pair[1].part)
    }));

    // Smaller, without location: H.264 in MP4, the originals' container,
    // under their names, next to the copies made before.
    let report = run(
        &originals,
        &Settings {
            video_short_side: Some(120),
            ..fixture.settings(None, MetadataChoice::RemoveLocation)
        },
    );
    assert_eq!((report.photos, report.videos), (1, 2));
    assert_eq!(report.not_reduced, 0);
    assert_eq!(
        report.copies,
        ["VID_1-2.MP4", "IMG_1-1.jpg", "VID_2-1.mp4"].map(|name| fixture.copies.join(name))
    );
    let smaller = fs::metadata(&report.copies[0]).expect("copy").len();
    assert!(
        smaller
            < fs::metadata(fixture.originals.join("VID_1.MP4"))
                .expect("original")
                .len()
    );
    assert_eq!(
        tree(&fixture.originals),
        before,
        "the originals are only read"
    );
}

#[test]
fn cancelling_within_a_video_removes_its_unfinished_copy() {
    let fixture = Fixture::new();
    synthetic::video_clip(
        &fixture.originals.join("VID_1.mp4"),
        &synthetic::Clip::default(),
    )
    .expect("clip");
    let originals = [
        fixture.original("IMG_1.jpg", 64, 48),
        fixture.video("VID_1.mp4"),
        fixture.original("IMG_2.jpg", 64, 48),
    ];
    let cancel = AtomicBool::new(false);

    let report = export(
        &originals,
        &Settings {
            video_short_side: Some(120),
            ..fixture.settings(None, MetadataChoice::RemoveLocation)
        },
        &Disk,
        &cancel,
        &|progress| {
            // Once the video starts.
            if progress.done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )
    .expect("export");

    assert!(report.cancelled);
    assert_eq!((report.photos, report.videos), (1, 0));
    assert_eq!(names(&fixture.copies), ["IMG_1.jpg"]);
}

#[test]
fn a_videos_copy_is_named_after_it_in_the_container_made() {
    let name = |original: &str, extension: &str| video_name(Path::new(original), extension);
    assert_eq!(name("/a/VID_1.MOV", "mov"), "VID_1.MOV");
    assert_eq!(name("/a/VID_1.MOV", "mp4"), "VID_1.mp4");
    assert_eq!(name("/a/clip.2024.mkv", "mp4"), "clip.2024.mp4");
    assert_eq!(name("/a/clip", ""), "clip");
}
