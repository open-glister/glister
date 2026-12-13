// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Video copies, on clips GStreamer's test sources make, with what a
//! phone writes: what each choice of size and metadata gives, read back
//! with `ffprobe` and by searching the copy's bytes. Needs `ffmpeg` and
//! `ffprobe` (Debian package ffmpeg).

use std::path::PathBuf;

use super::*;
use crate::reencode::movie::append_to_movie;
use crate::reencode::probe::packets;
use crate::synthetic::{Clip, phone_movie_metadata, set_mp4_creation_time, video_clip};

/// 2024-06-01 12:00 UTC.
const CREATED: i64 = 1_717_243_200;
const LOCATION: &str = "+48.8584+002.2945+035.000/";
/// What locates the clip, in any form its bytes may hold.
const PLACE: [&str; 3] = ["48.8584", "002.2945", "ISO6709"];

/// Writes `clip` in `dir` as `name`, with the creation time, location,
/// make and model a phone writes.
fn phone_clip(dir: &Path, name: &str, clip: &Clip) -> PathBuf {
    let path = dir.join(name);
    video_clip(&path, clip).expect("clip");
    let mut bytes = fs::read(&path).expect("read clip");
    set_mp4_creation_time(&mut bytes, CREATED).expect("dated");
    fs::write(&path, bytes).expect("write clip");
    append_to_movie(
        &path,
        &phone_movie_metadata(
            LOCATION,
            "Glister",
            "Test Phone",
            &[
                ("com.apple.quicktime.make", "Glister"),
                ("com.apple.quicktime.model", "Test Phone"),
                ("com.apple.quicktime.location.ISO6709", LOCATION),
            ],
        ),
    )
    .expect("metadata");
    path
}

/// The originals' folder and the folder copies go to.
struct Folders {
    originals: tempfile::TempDir,
    copies: tempfile::TempDir,
}

impl Folders {
    fn new() -> Self {
        Self {
            originals: tempfile::tempdir().expect("dir"),
            copies: tempfile::tempdir().expect("dir"),
        }
    }

    fn copy(
        &self,
        source: &Path,
        short_side: Option<u32>,
        metadata: Metadata,
    ) -> Result<VideoCopy, CopyError> {
        copy_video(&Request {
            source,
            short_side,
            metadata,
            folder: self.copies.path(),
            cancel: &AtomicBool::new(false),
            progress: &|_| {},
        })
    }
}

fn read(path: &Path) -> Probe {
    probe(path, &Run::new(&AtomicBool::new(false))).expect("probe")
}

/// The SHA-256 of each packet of `stream` in `path`.
fn hashes(path: &Path, stream: u32) -> Vec<String> {
    packets(path, stream, true, &Run::new(&AtomicBool::new(false)))
        .expect("packets")
        .hashes
}

fn holds(path: &Path, words: &[&str]) -> bool {
    let bytes = fs::read(path).expect("read");
    words.iter().any(|word| {
        bytes
            .windows(word.len())
            .any(|window| window == word.as_bytes())
    })
}

#[test]
fn with_everything_a_copy_as_it_is_is_the_file() {
    let folders = Folders::new();
    let source = phone_clip(folders.originals.path(), "phone.MP4", &Clip::default());
    let reached = std::cell::Cell::new(0.0_f64);
    let copy = copy_video(&Request {
        source: &source,
        short_side: None,
        metadata: Metadata::Everything,
        folder: folders.copies.path(),
        cancel: &AtomicBool::new(false),
        progress: &|done| reached.set(done),
    })
    .expect("copied");
    assert_eq!(copy.extension, "mp4");
    assert_eq!(copy.not_reduced, None);
    assert!((reached.get() - 1.0).abs() < f64::EPSILON);
    assert_eq!(
        fs::read(&copy.file).expect("copy"),
        fs::read(&source).expect("original")
    );
    assert!(
        copy.file
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(TEMPORARY_PREFIX))
    );
    // Small already for the size asked: the file all the same.
    let copy = folders
        .copy(&source, Some(480), Metadata::Everything)
        .expect("copied");
    assert_eq!(copy.not_reduced, None);
    assert_eq!(
        fs::read(&copy.file).expect("copy"),
        fs::read(&source).expect("original")
    );
}

#[test]
fn without_location_the_streams_are_copied_and_nothing_locates_the_copy() {
    let folders = Folders::new();
    let source = phone_clip(
        folders.originals.path(),
        "phone.mp4",
        &Clip {
            orientation: Some("rotate-90"),
            ..Clip::default()
        },
    );
    let before_bytes = fs::read(&source).expect("original");
    assert!(holds(&source, &PLACE), "the original is located");
    let copy = folders
        .copy(&source, None, Metadata::WithoutLocation)
        .expect("copied");
    assert_eq!(copy.extension, "mp4");
    let (before, after) = (read(&source), read(&copy.file));
    assert!(before.tags.contains_key("location"));
    assert!(
        after.tags.keys().all(|key| !key.contains("location")),
        "{:?}",
        after.tags
    );
    assert!(!holds(&copy.file, &PLACE));
    // The date stays, and the camera.
    assert_eq!(
        after.tags.get("creation_time"),
        before.tags.get("creation_time")
    );
    assert!(before.tags.contains_key("creation_time"));
    // Picture and sound packet for packet, turned as the original is.
    assert_eq!(after.streams.len(), 2);
    for (original, made) in before.streams.iter().zip(&after.streams) {
        assert_eq!((&original.kind, &original.codec), (&made.kind, &made.codec));
        assert_eq!(
            hashes(&source, original.index),
            hashes(&copy.file, made.index)
        );
    }
    assert!(before.streams[0].rotation.is_some());
    assert_eq!(after.streams[0].rotation, before.streams[0].rotation);
    assert_eq!(
        (after.streams[0].width, after.streams[0].height),
        (320, 240)
    );
    assert_eq!(fs::read(&source).expect("original"), before_bytes);
}

#[test]
fn a_quicktime_file_named_qt_is_copied_as_quicktime() {
    let folders = Folders::new();
    let source = phone_clip(
        folders.originals.path(),
        "old.qt",
        &Clip {
            muxer: "qtmux",
            ..Clip::default()
        },
    );
    let copy = folders
        .copy(&source, None, Metadata::WithoutLocation)
        .expect("copied");
    assert_eq!(copy.extension, "qt");
    assert!(read(&copy.file).is_iso_media());
    assert_eq!(hashes(&source, 0), hashes(&copy.file, 0));
    assert!(!holds(&copy.file, &PLACE));
}

#[test]
fn with_nothing_no_tag_is_left() {
    let folders = Folders::new();
    let source = phone_clip(folders.originals.path(), "phone.mp4", &Clip::default());
    let copy = folders
        .copy(&source, None, Metadata::Nothing)
        .expect("copied");
    let after = read(&copy.file);
    // What `ffprobe` calls tags there says the kind of file, no more.
    let tags: Vec<&str> = after.tags.keys().map(String::as_str).collect();
    assert_eq!(tags, ["compatible_brands", "major_brand", "minor_version"]);
    assert!(!holds(&copy.file, &PLACE));
    assert!(!holds(&copy.file, &["Test Phone", "Glister", "Lavf"]));
    assert_eq!(after.streams.len(), 2);
    assert_eq!(hashes(&source, 0), hashes(&copy.file, 0));
}

#[test]
fn a_smaller_copy_is_h264_in_mp4_upright_with_the_sound_copied() {
    let folders = Folders::new();
    let source = phone_clip(
        folders.originals.path(),
        "phone.mov",
        &Clip {
            width: 640,
            height: 480,
            orientation: Some("rotate-90"),
            muxer: "qtmux",
            ..Clip::default()
        },
    );
    let before = read(&source);
    let audio = before
        .streams
        .iter()
        .find(|stream| stream.kind == "audio")
        .expect("sound")
        .index;
    let reached = std::cell::Cell::new(0.0_f64);
    let copy = copy_video(&Request {
        source: &source,
        short_side: Some(240),
        metadata: Metadata::WithoutLocation,
        folder: folders.copies.path(),
        cancel: &AtomicBool::new(false),
        progress: &|done| {
            assert!(done >= reached.get(), "progress goes forward");
            reached.set(done);
        },
    })
    .expect("copied");
    assert!((reached.get() - 1.0).abs() < f64::EPSILON);
    assert_eq!(copy.extension, "mp4");
    assert_eq!(copy.not_reduced, None);
    assert!(copy.file.to_string_lossy().ends_with(".mp4"));
    let after = read(&copy.file);
    assert!(after.is_iso_media());
    let video = after
        .streams
        .iter()
        .find(|stream| stream.kind == "video")
        .expect("picture");
    // Shown 480 × 640 by its matrix, the original is 240 × 320 upright.
    assert_eq!(video.codec, "h264");
    assert_eq!(video.pixel_format, "yuv420p");
    assert_eq!((video.width, video.height), (240, 320));
    assert_eq!(video.rotation, None);
    let sound = after
        .streams
        .iter()
        .find(|stream| stream.kind == "audio")
        .expect("sound");
    assert_eq!(hashes(&source, audio), hashes(&copy.file, sound.index));
    assert!(!holds(&copy.file, &PLACE));
    assert!(after.tags.contains_key("creation_time"));
    assert!(
        fs::metadata(&copy.file).expect("copy").len()
            < fs::metadata(&source).expect("original").len()
    );

    // With everything, the location is carried into the smaller copy.
    let located = folders
        .copy(&source, Some(240), Metadata::Everything)
        .expect("copied");
    assert!(read(&located.file).tags.contains_key("location"));
    // With nothing, nothing.
    let bare = folders
        .copy(&source, Some(240), Metadata::Nothing)
        .expect("copied");
    assert!(!holds(&bare.file, &PLACE));
    assert!(!read(&bare.file).tags.contains_key("creation_time"));
}

#[test]
fn an_avchd_video_is_not_copied_as_it_is_without_its_location() {
    let folders = Folders::new();
    // A camcorder's file: H.264 in a transport stream.
    let source = folders.originals.path().join("camcorder.mts");
    video_clip(
        &source,
        &Clip {
            muxer: "mpegtsmux",
            ..Clip::default()
        },
    )
    .expect("clip");
    for metadata in [Metadata::WithoutLocation, Metadata::Nothing] {
        let refused = folders.copy(&source, None, metadata).expect_err("refused");
        assert!(
            refused.to_string().contains("inside the picture"),
            "{refused}"
        );
    }
    assert_eq!(
        fs::read_dir(folders.copies.path()).expect("folder").count(),
        0
    );
    // Smaller, it is re-encoded; with everything, it is the file.
    let smaller = folders
        .copy(&source, Some(120), Metadata::WithoutLocation)
        .expect("copied");
    assert_eq!(smaller.extension, "mp4");
    let whole = folders
        .copy(&source, None, Metadata::Everything)
        .expect("copied");
    assert_eq!(
        fs::read(&whole.file).expect("copy"),
        fs::read(&source).expect("original")
    );
}

#[test]
fn a_video_that_cannot_be_made_smaller_safely_goes_as_it_is() {
    let folders = Folders::new();
    // Uncompressed sound, which MP4 does not hold.
    let source = phone_clip(
        folders.originals.path(),
        "camera.mov",
        &Clip {
            pcm: true,
            muxer: "qtmux",
            ..Clip::default()
        },
    );
    let copy = folders
        .copy(&source, Some(120), Metadata::WithoutLocation)
        .expect("copied");
    assert_eq!(copy.extension, "mov");
    let why = copy.not_reduced.clone().expect("why");
    assert!(why.contains("pcm_s16le"), "{why}");
    let after = read(&copy.file);
    assert_eq!(
        (after.streams[0].width, after.streams[0].height),
        (320, 240)
    );
    assert_eq!(hashes(&source, 0), hashes(&copy.file, 0));
    assert!(!holds(&copy.file, &PLACE));
    // With everything, it is the file.
    let copy = folders
        .copy(&source, Some(120), Metadata::Everything)
        .expect("copied");
    assert!(copy.not_reduced.is_some());
    assert_eq!(
        fs::read(&copy.file).expect("copy"),
        fs::read(&source).expect("original")
    );

    // HDR, by the allowlist heavy videos share.
    let mut hdr = read(&source);
    hdr.streams[0].transfer = "smpte2084".to_owned();
    assert_eq!(reducible(&hdr, 120), Err("it is HDR".to_owned()));
    assert_eq!(reducible(&hdr, 240), Ok(false));
}

#[test]
fn cancelling_or_failing_leaves_nothing_in_the_folder() {
    let folders = Folders::new();
    let source = phone_clip(
        folders.originals.path(),
        "phone.mp4",
        &Clip {
            frames: 240,
            ..Clip::default()
        },
    );
    let empty = |folder: &Path| fs::read_dir(folder).expect("listed").next().is_none();
    for (short_side, metadata) in [
        (None, Metadata::Everything),
        (None, Metadata::WithoutLocation),
        (Some(120), Metadata::WithoutLocation),
    ] {
        let cancel = AtomicBool::new(false);
        let cancelled = copy_video(&Request {
            source: &source,
            short_side,
            metadata,
            folder: folders.copies.path(),
            cancel: &cancel,
            // As soon as it starts.
            progress: &|_| cancel.store(true, Ordering::Relaxed),
        });
        assert_eq!(
            cancelled.err(),
            Some(CopyError::Cancelled),
            "{short_side:?} {metadata:?}"
        );
        assert!(empty(folders.copies.path()), "{short_side:?} {metadata:?}");
    }

    // Not a video at all.
    let text = folders.originals.path().join("notes.mp4");
    fs::write(&text, b"not a video").expect("written");
    let failed = folders.copy(&text, None, Metadata::WithoutLocation);
    assert!(matches!(failed, Err(CopyError::Failed(_))), "{failed:?}");
    assert!(empty(folders.copies.path()));
}
