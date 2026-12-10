// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Reading the facts the library keeps from the files themselves: size,
//! type, capture time, pixel size, orientation, duration, camera, exposure,
//! location, title, comment and capture modes, and the capture time in the
//! file's XMP sidecar. Files are only read, never written.
//!
//! A video's container records when recording started as a UTC instant,
//! without the zone it was taken in. Its capture time is that instant on
//! this computer's clock, without an offset, as Shotwell shows it.

use std::{ffi::OsStr, fs, path::Path};

use glister_domain::{
    CaptureFacts, CaptureModes, CaptureTime, GeoPoint, LocalDateTime, MediaItemId, MediaKind,
    Orientation, PixelSize, UtcOffset,
};
use glister_library_store::{FileFacts, UnreadFile};
use glister_media::metadata::{self, ImageFormat, MetadataError, PhotoMetadata};
use jiff::{
    Timestamp, civil,
    tz::{Offset, TimeZone},
};

/// Read the files of `files`, under `root`, placing a video's capture time
/// on a clock in `zone`. A file that cannot be found now (an unmounted
/// disk) is left out, to be read another time.
pub fn read_files(
    root: &Path,
    files: &[UnreadFile],
    zone: &TimeZone,
) -> Vec<(MediaItemId, FileFacts)> {
    files
        .iter()
        .filter_map(|file| {
            Some((
                file.id,
                read_file(&file.path.resolve(root), file.kind, zone)?,
            ))
        })
        .collect()
}

/// What `path` says about itself, or `None` if it cannot be read now.
pub fn read_file(path: &Path, kind: MediaKind, zone: &TimeZone) -> Option<FileFacts> {
    let sidecar = glister_metadata_writer::sidecar_path(path);
    let name = path.file_name().unwrap_or_default();
    read_file_and_sidecar(path, name, Some(&sidecar), kind, zone)
}

/// What `path`, named `name` in the library, and its XMP sidecar at
/// `sidecar`, if any, say about the file, or `None` if it cannot be read
/// now: an import reads a copy that does not have its final name yet.
/// The name can state capture modes, such as a Pixel's Night Sight.
pub fn read_file_and_sidecar(
    path: &Path,
    name: &OsStr,
    sidecar: Option<&Path>,
    kind: MediaKind,
    zone: &TimeZone,
) -> Option<FileFacts> {
    let file = fs::metadata(path).ok()?;
    let sidecar = sidecar.and_then(metadata::read_sidecar);
    let mut image_description = None;
    let facts = match kind {
        MediaKind::Photo => match metadata::read_photo_metadata(path) {
            Ok(metadata) => {
                image_description = metadata.image_description.clone();
                photo_facts(path, name, &metadata)
            }
            Err(MetadataError::Io(_)) => return None,
            Err(MetadataError::UnsupportedFormat) => FileFacts::default(),
        },
        MediaKind::Video => match glister_media::read_video_metadata(path) {
            Ok(metadata) => FileFacts {
                pixel_size: PixelSize::new(metadata.width, metadata.height),
                orientation: Orientation::from_exif(metadata.orientation.exif_value()),
                video_duration: metadata.duration,
                captured: metadata
                    .created_unix
                    .and_then(|unix| wall_clock(unix, zone)),
                ..FileFacts::default()
            },
            Err(MetadataError::Io(_)) => return None,
            Err(MetadataError::UnsupportedFormat) => FileFacts::default(),
        },
    };
    Some(FileFacts {
        file_size: Some(file.len()),
        modified_unix: file.modified().ok().map(crate::folder_import::unix_seconds),
        sidecar_captured: sidecar
            .as_ref()
            .and_then(|sidecar| sidecar.captured)
            .and_then(capture_time),
        sidecar_title: sidecar.as_ref().and_then(|sidecar| sidecar.title.clone()),
        // Only photos are rotated in the library: a video plays as its
        // file says.
        sidecar_orientation: sidecar
            .as_ref()
            .filter(|_| kind == MediaKind::Photo)
            .and_then(|sidecar| sidecar.orientation)
            .and_then(|orientation| Orientation::from_exif(orientation.exif_value())),
        sidecar_edits: sidecar
            .as_ref()
            .filter(|_| kind == MediaKind::Photo)
            .and_then(|sidecar| sidecar.edits.clone()),
        sidecar_location: sidecar
            .as_ref()
            .and_then(|sidecar| sidecar.position)
            .and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
        // A description that only copies the file's EXIF ImageDescription,
        // as darktable's does, is the camera's text, such as "OLYMPUS
        // DIGITAL CAMERA", not the owner's comment.
        sidecar_comment: sidecar
            .and_then(|sidecar| sidecar.description)
            .filter(|description| image_description.as_deref() != Some(description.trim())),
        ..facts
    })
}

fn photo_facts(path: &Path, name: &OsStr, metadata: &PhotoMetadata) -> FileFacts {
    // Camera raw files are TIFF inside, but their first image is often a
    // small preview: its size and the TIFF type are not the file's.
    let raw = metadata.format == ImageFormat::Tiff
        && !path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("tif") || extension.eq_ignore_ascii_case("tiff")
            });
    let modes = metadata
        .capture_modes
        .union(metadata::capture_modes_from_name(name, metadata));
    let mode = |present: bool, mode: CaptureModes| {
        if present { mode } else { CaptureModes::empty() }
    };
    FileFacts {
        file_size: None,
        modified_unix: None,
        mime_type: (!raw).then(|| mime_type(metadata.format).to_owned()),
        captured: metadata.captured.and_then(capture_time),
        pixel_size: if raw {
            None
        } else {
            PixelSize::new(metadata.width, metadata.height)
        },
        orientation: Orientation::from_exif(metadata.orientation.exif_value()),
        video_duration: None,
        title: metadata.title.clone(),
        comment: metadata.comment.clone(),
        sidecar_captured: None,
        sidecar_title: None,
        sidecar_comment: None,
        sidecar_orientation: None,
        sidecar_edits: None,
        sidecar_location: None,
        capture: Some(CaptureFacts {
            camera_make: metadata.camera_make.clone(),
            camera_model: metadata.camera_model.clone(),
            lens: metadata.lens.clone(),
            f_number: metadata.f_number.map(|value| value as f32),
            exposure_time_seconds: metadata.exposure_time.map(|time| time.seconds()),
            iso: metadata.iso,
            focal_length_mm: metadata.focal_length_mm.map(|value| value as f32),
            focal_length_35mm: metadata.focal_length_35mm.map(u32::from),
            location: metadata
                .gps
                .and_then(|gps| GeoPoint::new(gps.latitude, gps.longitude)),
            modes: mode(modes.ultra_hdr, CaptureModes::ULTRA_HDR)
                .union(mode(modes.motion_photo, CaptureModes::MOTION_PHOTO))
                .union(mode(modes.panorama, CaptureModes::PANORAMA))
                .union(mode(modes.night, CaptureModes::NIGHT))
                .union(mode(modes.portrait, CaptureModes::PORTRAIT))
                .union(mode(modes.screenshot, CaptureModes::SCREENSHOT)),
        }),
    }
}

/// The library's capture time from the file's calendar fields; `None` for
/// a date that does not exist.
fn capture_time(time: metadata::CaptureTime) -> Option<CaptureTime> {
    let wall_clock = civil::DateTime::new(
        i16::try_from(time.year).ok()?,
        time.month as i8,
        time.day as i8,
        time.hour as i8,
        time.minute as i8,
        // A leap second reads as the second before it.
        time.second.min(59) as i8,
        0,
    )
    .ok()?;
    // The wall-clock time read as if it were UTC: the library's encoding.
    let local = Offset::UTC.to_timestamp(wall_clock).ok()?.as_second();
    Some(CaptureTime {
        local: LocalDateTime::from_seconds(local),
        utc_offset: time
            .utc_offset_minutes
            .and_then(|minutes| UtcOffset::from_seconds(i32::from(minutes) * 60)),
    })
}

/// The wall-clock time a clock in `zone` showed at `unix`, without an
/// offset: the zone is this computer's, not necessarily the camera's.
pub(crate) fn wall_clock(unix: i64, zone: &TimeZone) -> Option<CaptureTime> {
    let offset = zone.to_offset(Timestamp::from_second(unix).ok()?);
    Some(CaptureTime {
        local: LocalDateTime::from_seconds(unix + i64::from(offset.seconds())),
        utc_offset: None,
    })
}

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

#[cfg(test)]
mod tests {
    use glister_media::{metadata::GpsPosition, synthetic};

    use super::*;

    fn written_metadata() -> PhotoMetadata {
        PhotoMetadata {
            format: ImageFormat::Jpeg,
            width: 64,
            height: 48,
            orientation: metadata::Orientation::Rotate90,
            captured: Some(metadata::CaptureTime {
                year: 2024,
                month: 7,
                day: 14,
                hour: 18,
                minute: 30,
                second: 5,
                nanosecond: 0,
                utc_offset_minutes: Some(120),
            }),
            camera_make: Some("Google".to_owned()),
            camera_model: Some("Pixel 8 Pro".to_owned()),
            lens: None,
            f_number: Some(1.68),
            exposure_time: Some(metadata::ExposureTime {
                numerator: 1,
                denominator: 640,
            }),
            iso: Some(50),
            focal_length_mm: Some(6.9),
            focal_length_35mm: Some(24),
            gps: Some(GpsPosition {
                latitude: 48.85,
                longitude: 2.35,
                altitude_m: None,
            }),
            title: Some("Bastille Day".to_owned()),
            comment: Some("Fireworks at 23:00".to_owned()),
            image_description: None,
            capture_modes: metadata::CaptureModes::default(),
        }
    }

    #[test]
    fn a_photo_reads_as_the_library_stores_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("photo.jpg");
        let written = written_metadata();
        let jpeg = synthetic::jpeg(&vec![128; 64 * 48 * 3], 64, 48, &written, None).expect("jpeg");
        fs::write(&path, &jpeg).expect("write");

        let facts = read_file(&path, MediaKind::Photo, &TimeZone::UTC).expect("facts");

        assert_eq!(facts.file_size, Some(jpeg.len() as u64));
        assert_eq!(facts.mime_type.as_deref(), Some("image/jpeg"));
        assert_eq!(facts.pixel_size, PixelSize::new(64, 48));
        assert_eq!(facts.orientation, Some(Orientation::Rotate90));
        // 2024-07-14 18:30:05 on the wall clock, two hours east of UTC.
        assert_eq!(
            facts.captured,
            Some(CaptureTime {
                local: LocalDateTime::from_seconds(1_720_981_805),
                utc_offset: UtcOffset::from_seconds(7200),
            })
        );
        let capture = facts.capture.expect("capture facts");
        assert_eq!(capture.camera_model.as_deref(), Some("Pixel 8 Pro"));
        assert_eq!(capture.iso, Some(50));
        assert_eq!(capture.focal_length_35mm, Some(24));
        assert_eq!(capture.location, GeoPoint::new(48.85, 2.35));
        assert!(capture.modes.is_empty());
        assert_eq!(facts.title.as_deref(), Some("Bastille Day"));
        assert_eq!(facts.comment.as_deref(), Some("Fireworks at 23:00"));
    }

    #[test]
    fn a_sidecar_date_is_read_beside_the_files_own() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("photo.jpg");
        let jpeg = synthetic::jpeg(&vec![128; 64 * 48 * 3], 64, 48, &written_metadata(), None)
            .expect("jpeg");
        fs::write(&path, &jpeg).expect("write");
        fs::write(
            dir.path().join("photo.jpg.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
                xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
                    photoshop:DateCreated="1990-06-15T12:00:00"/></rdf:RDF></x:xmpmeta>"#,
        )
        .expect("sidecar");

        let facts = read_file(&path, MediaKind::Photo, &TimeZone::UTC).expect("facts");

        // 2024-07-14 18:30:05 in the file, 1990-06-15 12:00:00 beside it.
        assert_eq!(
            facts.captured.map(|time| time.local),
            Some(LocalDateTime::from_seconds(1_720_981_805))
        );
        assert_eq!(
            facts.sidecar_captured,
            Some(CaptureTime {
                local: LocalDateTime::from_seconds(645_451_200),
                utc_offset: None,
            })
        );
        assert_eq!(fs::read(&path).expect("photo"), jpeg);
    }

    #[test]
    fn a_sidecar_description_copying_the_cameras_text_is_no_comment() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("photo.jpg");
        let camera = PhotoMetadata {
            image_description: Some("OLYMPUS DIGITAL CAMERA".to_owned()),
            ..written_metadata()
        };
        let jpeg = synthetic::jpeg(&vec![128; 64 * 48 * 3], 64, 48, &camera, None).expect("jpeg");
        fs::write(&path, &jpeg).expect("write");
        let comment_beside = |description: &str| {
            fs::write(
                dir.path().join("photo.jpg.xmp"),
                format!(
                    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
                    xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
                    <dc:description><rdf:Alt><rdf:li xml:lang="x-default">{description}</rdf:li>
                    </rdf:Alt></dc:description></rdf:Description></rdf:RDF></x:xmpmeta>"#
                ),
            )
            .expect("sidecar");
            read_file(&path, MediaKind::Photo, &TimeZone::UTC)
                .expect("facts")
                .sidecar_comment
        };

        // darktable copies the camera's text, padded, into the sidecar.
        assert_eq!(comment_beside("OLYMPUS DIGITAL CAMERA         "), None);
        assert_eq!(
            comment_beside("Harbour at dawn").as_deref(),
            Some("Harbour at dawn")
        );
    }

    #[test]
    fn capture_modes_come_from_the_file_and_the_name_it_takes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let modes = |name: &str, metadata: &PhotoMetadata, png: bool| {
            let pixels = vec![128; 64 * 48 * 3];
            let bytes = if png {
                synthetic::png(&pixels, 64, 48, metadata)
            } else {
                synthetic::jpeg(&pixels, 64, 48, metadata, None)
            }
            .expect("encode");
            // An import reads a copy that does not have its name yet.
            let copy = dir.path().join(".glister-copy");
            fs::write(&copy, bytes).expect("write");
            read_file_and_sidecar(
                &copy,
                OsStr::new(name),
                None,
                MediaKind::Photo,
                &TimeZone::UTC,
            )
            .and_then(|facts| facts.capture)
            .map(|capture| capture.modes)
            .expect("modes")
        };
        let pixel = written_metadata();
        let mut declared = written_metadata();
        declared.capture_modes.portrait = true;
        let screen = PhotoMetadata {
            format: ImageFormat::Png,
            camera_make: None,
            camera_model: None,
            ..written_metadata()
        };

        assert_eq!(
            modes("PXL_20200820_143015285.NIGHT.jpg", &pixel, false),
            CaptureModes::NIGHT
        );
        assert_eq!(
            modes(
                "PXL_20200820_143019420.PORTRAIT-01.COVER.jpg",
                &pixel,
                false
            ),
            CaptureModes::PORTRAIT
        );
        assert_eq!(modes("photo.jpg", &declared, false), CaptureModes::PORTRAIT);
        assert_eq!(
            modes("PXL_20200820_143015285.NIGHT.jpg", &declared, false),
            CaptureModes::NIGHT.union(CaptureModes::PORTRAIT)
        );
        assert_eq!(
            modes("Screenshot_20201215-090626.png", &screen, true),
            CaptureModes::SCREENSHOT
        );
        assert!(modes("PXL_20200820_143015285.jpg", &pixel, false).is_empty());
        // A camera's photo named like a screenshot is none.
        assert!(modes("Screenshot_20201215-090626.jpg", &pixel, false).is_empty());
        assert!(modes("Screenshot From 2017-05-21 12-24-03.png", &pixel, true).is_empty());
    }

    #[test]
    fn a_video_is_dated_on_this_computers_clock() {
        let paris = TimeZone::get("Europe/Paris").expect("Paris");
        // 2024-07-14 09:30:05 UTC is 11:30:05 in Paris, summer time.
        assert_eq!(
            wall_clock(1_720_949_405, &paris),
            Some(CaptureTime {
                local: LocalDateTime::from_seconds(1_720_949_405 + 7200),
                utc_offset: None,
            })
        );
        // Either side of the end of summer time, 2024-10-27 01:00 UTC.
        let change = 1_729_990_800;
        assert_eq!(
            wall_clock(change - 1, &paris).map(|time| time.local),
            Some(LocalDateTime::from_seconds(change - 1 + 7200))
        );
        assert_eq!(
            wall_clock(change, &paris).map(|time| time.local),
            Some(LocalDateTime::from_seconds(change + 3600))
        );
    }

    #[test]
    fn a_missing_file_is_left_for_later_and_a_foreign_one_is_read_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(
            read_file(
                &dir.path().join("gone.jpg"),
                MediaKind::Photo,
                &TimeZone::UTC
            ),
            None
        );

        let text = dir.path().join("notes.jpg");
        fs::write(&text, b"not a picture").expect("write");
        let modified = fs::metadata(&text)
            .and_then(|metadata| metadata.modified())
            .map(crate::folder_import::unix_seconds)
            .expect("modified");
        assert_eq!(
            read_file(&text, MediaKind::Photo, &TimeZone::UTC),
            Some(FileFacts {
                file_size: Some(13),
                modified_unix: Some(modified),
                ..FileFacts::default()
            })
        );
    }

    #[test]
    fn a_raw_file_keeps_its_size_and_type() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("shot.nef");
        let written = PhotoMetadata {
            format: ImageFormat::Tiff,
            ..written_metadata()
        };
        let tiff = synthetic::tiff(&vec![128; 64 * 48 * 3], 64, 48, &written).expect("tiff");
        fs::write(&path, &tiff).expect("write");

        let facts = read_file(&path, MediaKind::Photo, &TimeZone::UTC).expect("facts");

        assert_eq!(facts.mime_type, None);
        assert_eq!(facts.pixel_size, None);
        assert!(facts.captured.is_some());
        assert_eq!(
            facts.capture.and_then(|capture| capture.camera_make),
            Some("Google".to_owned())
        );
    }
}
