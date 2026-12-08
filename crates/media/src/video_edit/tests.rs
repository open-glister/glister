// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos turned without re-encoding, on clips GStreamer's test sources
//! make: each quarter turn from each orientation phones record, what is
//! refused, and the gates.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::synthetic::{Clip, video_clip};

use super::*;

fn clip(dir: &Path, name: &str, orientation: Option<&str>, muxer: &str) -> PathBuf {
    let path = dir.join(name);
    video_clip(
        &path,
        &Clip {
            frames: 30,
            orientation,
            muxer,
            ..Clip::default()
        },
    )
    .expect("clip");
    path
}

#[test]
fn each_matrix_reads_back_as_its_orientation() {
    for (orientation, _) in MATRICES {
        let matrix = matrix_of(orientation, 320 * ONE, 240 * ONE);
        assert_eq!(orientation_of(matrix), Some(orientation), "{orientation:?}");
        // The frame shows from the origin on.
        assert!(matrix[6] >= 0 && matrix[7] >= 0, "{orientation:?}");
    }
    // Upright: no move.
    assert_eq!(
        matrix_of(Orientation::Normal, 320 * ONE, 240 * ONE),
        [ONE, 0, 0, 0, ONE, 0, 0, 0, 1 << 30]
    );
    // A quarter turn to the right moves the frame right by its height.
    assert_eq!(
        matrix_of(Orientation::Rotate90, 320 * ONE, 240 * ONE),
        [0, ONE, 0, -ONE, 0, 0, 240 * ONE, 0, 1 << 30]
    );
    // A scale, or a skewed last column, is not a plain rotation.
    assert_eq!(
        orientation_of([2 * ONE, 0, 0, 0, ONE, 0, 0, 0, 1 << 30]),
        None
    );
    assert_eq!(orientation_of([ONE, 0, 0, 0, ONE, 0, 0, 0, 1]), None);
}

#[test]
fn a_video_turns_with_only_its_matrix_changed() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    for (muxer, name) in [("mp4mux", "clip.mp4"), ("qtmux", "clip.mov")] {
        let source = clip(dir.path(), name, None, muxer);
        // A camera's clip may be read-only: its copy is still written.
        fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).expect("read-only");
        let before = fs::read(&source).expect("read");
        let right = turn(&source, QuarterTurn::Clockwise, work.path()).expect("turned right");
        assert_eq!(right.orientation, Orientation::Rotate90);
        assert!(
            right
                .file
                .to_string_lossy()
                .ends_with(&format!(".{}", &name[5..]))
        );
        let read = crate::read_video_metadata(&right.file).expect("read");
        assert_eq!(read.orientation, crate::metadata::Orientation::Rotate90);
        assert_eq!(
            (read.width, read.height),
            (320, 240),
            "the frames as stored"
        );
        // The original is only read.
        assert_eq!(fs::read(&source).expect("read"), before, "{muxer}");

        // Turned back, it is the original again, byte for byte.
        let back = turn(&right.file, QuarterTurn::CounterClockwise, work.path()).expect("back");
        assert_eq!(back.orientation, Orientation::Normal);
        let matrix = |path: &Path| {
            movie::video_track_matrix(&mut File::open(path).expect("open")).expect("matrix")
        };
        assert_eq!(matrix(&back.file).matrix, matrix(&source).matrix);
        assert_eq!(fs::read(&back.file).expect("read"), before, "{muxer}");
    }
}

#[test]
fn each_orientation_a_phone_records_turns_both_ways() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    for (tag, orientation) in [
        ("rotate-90", Orientation::Rotate90),
        ("rotate-180", Orientation::Rotate180),
        ("rotate-270", Orientation::Rotate270),
    ] {
        let source = clip(dir.path(), &format!("{tag}.mp4"), Some(tag), "mp4mux");
        for way in [QuarterTurn::Clockwise, QuarterTurn::CounterClockwise] {
            let turned = turn(&source, way, work.path()).expect("turned");
            assert_eq!(turned.orientation, orientation.turned(way), "{tag} {way:?}");
        }
    }
}

#[test]
fn what_cannot_be_turned_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let source = clip(dir.path(), "clip.mp4", None, "mp4mux");

    // Another container.
    let other = dir.path().join("clip.mkv");
    fs::copy(&source, &other).expect("copy");
    assert!(matches!(
        turn(&other, QuarterTurn::Clockwise, work.path()),
        Err(Kept::Refused(_))
    ));
    // A file with no movie box.
    let broken = dir.path().join("broken.mp4");
    fs::write(&broken, b"not a video at all").expect("write");
    assert!(matches!(
        turn(&broken, QuarterTurn::Clockwise, work.path()),
        Err(Kept::Refused(_))
    ));
    // A matrix that scales.
    let scaled = dir.path().join("scaled.mp4");
    fs::copy(&source, &scaled).expect("copy");
    let track = movie::video_track_matrix(&mut File::open(&scaled).expect("open")).expect("matrix");
    put_matrix(
        &mut OpenOptions::new().write(true).open(&scaled).expect("open"),
        track.at,
        [2 * ONE, 0, 0, 0, 2 * ONE, 0, 0, 0, 1 << 30],
    )
    .expect("write");
    assert!(matches!(
        turn(&scaled, QuarterTurn::Clockwise, work.path()),
        Err(Kept::Refused(_))
    ));
    // Nothing is left behind.
    assert_eq!(fs::read_dir(work.path()).expect("work").count(), 0);
}

#[test]
fn the_byte_gate_catches_any_other_change() {
    let dir = tempfile::tempdir().expect("dir");
    let source = clip(dir.path(), "clip.mp4", None, "mp4mux");
    let track = movie::video_track_matrix(&mut File::open(&source).expect("open")).expect("matrix");
    let matrix = matrix_of(Orientation::Rotate90, track.width, track.height);
    let copy = dir.path().join("copy.mp4");
    fs::copy(&source, &copy).expect("copy");
    put_matrix(
        &mut OpenOptions::new().write(true).open(&copy).expect("open"),
        track.at,
        matrix,
    )
    .expect("write");
    assert!(check_turned(&source, &copy, track, matrix).is_ok());

    // One byte of the media data.
    let mut bytes = fs::read(&copy).expect("read");
    let last = bytes.len() / 2;
    bytes[last] ^= 1;
    fs::write(&copy, &bytes).expect("write");
    assert!(matches!(
        check_turned(&source, &copy, track, matrix),
        Err(Kept::Failed(_))
    ));
    // A shorter file.
    bytes[last] ^= 1;
    bytes.pop();
    fs::write(&copy, &bytes).expect("write");
    assert!(check_turned(&source, &copy, track, matrix).is_err());
}
