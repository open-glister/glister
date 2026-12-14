// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos turned and trimmed, on clips GStreamer's
//! test sources make: each quarter turn from each orientation phones
//! record, trims at the start, in the middle and to the end, what is
//! refused, and the gates.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::synthetic::{Clip, video_clip};

use super::*;

/// `source` turned a quarter `way`, in `work`.
fn turn(source: &Path, way: QuarterTurn, work: &Path) -> Result<TempPath, Kept> {
    edit(source, &Edit::Turn(way), work, &AtomicBool::new(false))
}

/// The orientation of `path`'s display matrix.
fn orientation(path: &Path) -> Option<Orientation> {
    orientation_of(
        movie::video_track_matrix(&mut File::open(path).expect("open"))
            .expect("matrix")
            .matrix,
    )
}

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
        assert_eq!(orientation(&right), Some(Orientation::Rotate90));
        assert!(
            right
                .to_string_lossy()
                .ends_with(&format!(".{}", &name[5..]))
        );
        let read = crate::read_video_metadata(&right).expect("read");
        assert_eq!(read.orientation, crate::metadata::Orientation::Rotate90);
        assert_eq!(
            (read.width, read.height),
            (320, 240),
            "the frames as stored"
        );
        // The original is only read.
        assert_eq!(fs::read(&source).expect("read"), before, "{muxer}");

        // Turned back, it is the original again, byte for byte.
        let back = turn(&right, QuarterTurn::CounterClockwise, work.path()).expect("back");
        assert_eq!(orientation(&back), Some(Orientation::Normal));
        let matrix = |path: &Path| {
            movie::video_track_matrix(&mut File::open(path).expect("open")).expect("matrix")
        };
        assert_eq!(matrix(&back).matrix, matrix(&source).matrix);
        assert_eq!(fs::read(&back).expect("read"), before, "{muxer}");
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
            assert_eq!(
                self::orientation(&turned),
                Some(orientation.turned(way)),
                "{tag} {way:?}"
            );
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

/// A five-second clip, a keyframe each second, with the metadata a phone
/// writes.
fn long_clip(dir: &Path, name: &str, muxer: &str) -> PathBuf {
    let path = dir.join(name);
    video_clip(
        &path,
        &Clip {
            frames: 150,
            muxer,
            ..Clip::default()
        },
    )
    .expect("clip");
    movie::append_to_movie(
        &path,
        &crate::synthetic::phone_movie_metadata("+48.8584+002.2945/", "Glister", "Test Phone", &[]),
    )
    .expect("metadata");
    path
}

fn trim(source: &Path, seconds: Range<f64>, work: &Path) -> Result<TempPath, Kept> {
    let kept = Duration::from_secs_f64(seconds.start)..Duration::from_secs_f64(seconds.end);
    let rescaling = VideoRescaling {
        max_short_side: None,
        ..VideoRescaling::default()
    };
    edit(
        source,
        &Edit::Trim { kept, rescaling },
        work,
        &AtomicBool::new(false),
    )
}

/// What `ffprobe` and GStreamer read of `path`: its packets of `stream`
/// and how long it plays.
fn read(path: &Path, stream: u32) -> (Vec<Packet>, f64) {
    let cancel = AtomicBool::new(false);
    let packets = probe::packet_list(path, stream, &Run::new(&cancel)).expect("packets");
    let duration = crate::read_video_metadata(path).expect("read").duration;
    (packets, duration.unwrap_or_default().as_secs_f64())
}

#[test]
fn a_trim_keeps_whole_seconds_around_what_was_chosen() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    for (muxer, name) in [("mp4mux", "clip.mp4"), ("qtmux", "clip.mov")] {
        let source = long_clip(dir.path(), name, muxer);
        let before = fs::read(&source).expect("read");
        let (all, _) = read(&source, 0);
        // In the middle, at the start, to the end: from the keyframe
        // before, to the one after.
        for (chosen, frames, seconds) in [
            (1.5..3.2, 30..120, 3.0),
            (0.0..0.4, 0..30, 1.0),
            (2.0..5.0, 60..150, 3.0),
        ] {
            let trimmed = trim(&source, chosen.clone(), work.path()).expect("trimmed");
            assert!(trimmed.to_string_lossy().ends_with(&name[4..]));
            let (packets, duration) = read(&trimmed, 0);
            let hashes =
                |packets: &[Packet]| packets.iter().map(|p| p.hash.clone()).collect::<Vec<_>>();
            assert_eq!(hashes(&packets), hashes(&all[frames]), "{muxer} {chosen:?}");
            assert!(
                (duration - seconds).abs() < 0.1,
                "{muxer} {chosen:?}: {duration}"
            );
            // The phone's metadata stays.
            let result = probe::probe(&trimmed, &Run::new(&AtomicBool::new(false))).expect("probe");
            assert_eq!(result.tags.get("make").map(String::as_str), Some("Glister"));
        }
        // The original is only read.
        assert_eq!(fs::read(&source).expect("read"), before, "{muxer}");
    }
}

#[test]
fn what_cannot_be_trimmed_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let source = long_clip(dir.path(), "clip.mp4", "mp4mux");
    // All of it.
    assert!(matches!(
        trim(&source, 0.0..5.0, work.path()),
        Err(Kept::Refused(_))
    ));
    // An end before the start.
    assert!(matches!(
        trim(&source, 3.0..2.0, work.path()),
        Err(Kept::Refused(_))
    ));
    // Another container.
    let other = dir.path().join("clip.mkv");
    fs::copy(&source, &other).expect("copy");
    assert!(matches!(
        trim(&other, 1.0..2.0, work.path()),
        Err(Kept::Refused(_))
    ));
    // A box it would lose: XMP, at the top of the file.
    let xmp = dir.path().join("xmp.mp4");
    let mut bytes = fs::read(&source).expect("read");
    bytes.extend_from_slice(&[0, 0, 0, 24]);
    bytes.extend_from_slice(b"uuid");
    bytes.extend_from_slice(&[0xBE; 16]);
    fs::write(&xmp, bytes).expect("write");
    let kept = trim(&xmp, 1.0..2.0, work.path()).expect_err("kept");
    assert!(kept.to_string().contains("uuid"), "{kept}");
    // Nothing is left behind.
    assert_eq!(fs::read_dir(work.path()).expect("work").count(), 0);
}

#[test]
fn the_trim_gate_catches_sound_out_of_step() {
    let dir = tempfile::tempdir().expect("dir");
    let source = long_clip(dir.path(), "clip.mp4", "mp4mux");
    let cancel = AtomicBool::new(false);
    let run = Run::new(&cancel);
    let original = probe::probe(&source, &run).expect("probe");
    let packets = probe::packet_list(&source, 0, &run).expect("packets");
    let cut = Cut {
        first: 30,
        end: Some(90),
    };
    let copy = |name: &str, audio_delay: &str| {
        let path = dir.path().join(name);
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-ss", "1", "-i"])
            .arg(&source)
            .args(["-itsoffset", audio_delay, "-ss", "1", "-i"])
            .arg(&source)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-c",
                "copy",
                "-map_metadata",
                "0",
            ])
            .args(["-t", "1.999"])
            .arg(&path)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success());
        movie::carry(&source, &path, 1.0).expect("carried");
        path
    };
    let in_step = copy("in-step.mp4", "0");
    check_trimmed(&source, &in_step, &original, &packets, cut, &run).expect("in step");
    let late = copy("late.mp4", "0.2");
    assert!(matches!(
        check_trimmed(&source, &late, &original, &packets, cut, &run),
        Err(Kept::Failed(_))
    ));
}

/// A five-second clip ffmpeg encodes with `video` (codec and options): a
/// keyframe each second, and AAC sound.
fn ffmpeg_clip(dir: &Path, name: &str, video: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=320x240:r=30:d=5")
        .args(["-f", "lavfi", "-i", "sine=f=440:r=48000:d=5"])
        .args(video)
        .args(["-c:a", "aac", "-shortest"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    path
}

#[test]
fn frames_shown_out_of_order_are_trimmed_whole() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    // B-frames in closed groups, as phones record.
    let source = ffmpeg_clip(
        dir.path(),
        "b-frames.mp4",
        &[
            "-c:v",
            "libx264",
            "-g",
            "30",
            "-sc_threshold",
            "0",
            "-bf",
            "2",
        ],
    );
    let (all, _) = read(&source, 0);
    let trimmed = trim(&source, 1.5..3.2, work.path()).expect("trimmed");
    let (packets, duration) = read(&trimmed, 0);
    assert_eq!(packets.len(), 90);
    assert_eq!(packets[0].hash, all[30].hash);
    assert!((duration - 3.0).abs() < 0.1, "{duration}");
    // Open groups: frames after a keyframe that need the group before.
    // Copied, they would not decode: the frame gate turns the trim into
    // a re-encode of exactly the part chosen.
    let source = ffmpeg_clip(
        dir.path(),
        "open.mp4",
        &[
            "-c:v",
            "libx265",
            "-x265-params",
            "keyint=30:min-keyint=30:open-gop=1:bframes=3:log-level=error",
        ],
    );
    assert_reencoded(&source, 1.5..3.2, work.path());
}

/// Asserts that `source` trimmed to `chosen` is re-encoded, to the frame:
/// HEVC, as long as chosen, the sound kept, the metadata carried.
fn assert_reencoded(source: &Path, chosen: Range<f64>, work: &Path) {
    let trimmed = trim(source, chosen.clone(), work).expect("trimmed");
    let cancel = AtomicBool::new(false);
    let result = probe::probe(&trimmed, &Run::new(&cancel)).expect("probe");
    let kinds: Vec<_> = result
        .streams
        .iter()
        .map(|stream| (stream.kind.as_str(), stream.codec.as_str()))
        .collect();
    assert_eq!(kinds, [("video", "hevc"), ("audio", "aac")]);
    let (_, duration) = read(&trimmed, 0);
    let length = chosen.end - chosen.start;
    assert!((duration - length).abs() < 0.07, "{chosen:?}: {duration}");
}

#[test]
fn a_trim_between_distant_keyframes_is_reencoded_exactly() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    // One keyframe only, as screen recordings and some cameras write.
    let source = ffmpeg_clip(
        dir.path(),
        "sparse.mp4",
        &["-c:v", "libx264", "-g", "300", "-sc_threshold", "0"],
    );
    let before = fs::read(&source).expect("read");
    for chosen in [1.5..3.2, 0.0..2.1, 3.3..5.0] {
        assert_reencoded(&source, chosen, work.path());
    }
    assert_eq!(fs::read(&source).expect("read"), before);
    // From QuickTime, it is written as a re-encode writes it: MP4, which
    // holds its sound as it is.
    let mov = ffmpeg_clip(
        dir.path(),
        "sparse.mov",
        &["-c:v", "libx264", "-g", "300", "-sc_threshold", "0"],
    );
    let trimmed = trim(&mov, 1.0..2.0, work.path()).expect("trimmed");
    assert!(trimmed.to_string_lossy().ends_with(".mp4"));
}

#[test]
fn apples_timed_metadata_tracks_are_left_out_of_a_trim() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let cancel = AtomicBool::new(false);
    let tags = |file: &Path| -> Vec<String> {
        probe::probe(file, &Run::new(&cancel))
            .expect("probe")
            .streams
            .into_iter()
            .map(|stream| stream.tag)
            .collect()
    };
    // As an iPhone records: a keyframe each second, copied. Its place,
    // make and model are the movie's: the metadata gate holds them.
    let source = dir.path().join("iphone.mov");
    crate::synthetic::with_timed_metadata(&long_clip(dir.path(), "clip.mov", "qtmux"), &source);
    assert_eq!(tags(&source), ["avc1", "mp4a", "mebx"]);
    let before = fs::read(&source).expect("read");
    let trimmed = trim(&source, 1.0..3.0, work.path()).expect("trimmed");
    assert_eq!(tags(&trimmed), ["avc1", "mp4a"]);
    let (_, duration) = read(&trimmed, 0);
    assert!((duration - 2.0).abs() < 0.07, "{duration}");
    assert_eq!(fs::read(&source).expect("read"), before);
    // One keyframe only: re-encoded.
    let sparse = dir.path().join("sparse.mov");
    crate::synthetic::with_timed_metadata(
        &ffmpeg_clip(
            dir.path(),
            "sparse.mp4",
            &["-c:v", "libx264", "-g", "300", "-sc_threshold", "0"],
        ),
        &sparse,
    );
    assert_eq!(tags(&sparse), ["avc1", "mp4a", "mebx"]);
    assert_reencoded(&sparse, 1.5..3.2, work.path());
}

/// A five-second QuickTime clip as a camera records: motion JPEG, every
/// frame a keyframe, at 29.97 frames a second, and uncompressed sound
/// (`lpcm`, which ffmpeg writes above 65,535 Hz) stored half a second at
/// a time. A copy groups its samples otherwise: its packets are not the
/// original's.
fn camera_clip(dir: &Path) -> PathBuf {
    let path = dir.join("camera.mov");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=320x240:r=30000/1001:d=5")
        .args(["-f", "lavfi", "-i"])
        .arg("sine=f=440:r=96000:d=5:samples_per_frame=48000")
        .args(["-c:v", "mjpeg", "-c:a", "pcm_s16le", "-shortest"])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    path
}

#[test]
fn uncompressed_sound_is_trimmed_sample_for_sample() {
    let dir = tempfile::tempdir().expect("dir");
    let work = tempfile::tempdir().expect("work");
    let source = camera_clip(dir.path());
    let cancel = AtomicBool::new(false);
    let tags = |file: &Path| -> Vec<String> {
        probe::probe(file, &Run::new(&cancel))
            .expect("probe")
            .streams
            .into_iter()
            .map(|stream| stream.tag)
            .collect()
    };
    assert_eq!(tags(&source), ["jpeg", "lpcm"]);
    let before = fs::read(&source).expect("read");
    let (all, _) = read(&source, 0);
    let trimmed = trim(&source, 1.5..3.2, work.path()).expect("trimmed");
    // Copied, not re-encoded: from the frame at or before 1.5 s to the
    // one at or after 3.2 s.
    let (packets, _) = read(&trimmed, 0);
    let hashes = |packets: &[Packet]| packets.iter().map(|p| p.hash.clone()).collect::<Vec<_>>();
    assert_eq!(hashes(&packets), hashes(&all[44..96]));
    assert_eq!(fs::read(&source).expect("read"), before);
}

#[test]
fn the_trim_gate_compares_uncompressed_sound_by_its_samples() {
    let dir = tempfile::tempdir().expect("dir");
    let source = camera_clip(dir.path());
    let cancel = AtomicBool::new(false);
    let run = Run::new(&cancel);
    let original = probe::probe(&source, &run).expect("probe");
    let packets = probe::packet_list(&source, 0, &run).expect("packets");
    // Frames 30 to 90: from 1.001 s to 3.003 s.
    let cut = Cut {
        first: 30,
        end: Some(90),
    };
    let copy = |name: &str, audio_delay: &str| {
        let path = dir.path().join(name);
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-ss", "1.001", "-i"])
            .arg(&source)
            .args(["-itsoffset", audio_delay, "-ss", "1.001", "-i"])
            .arg(&source)
            .args(["-map", "0:v", "-map", "1:a", "-c", "copy"])
            .args(["-t", "2.001"])
            .arg(&path)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success());
        path
    };
    let in_step = copy("in-step.mov", "0");
    let sound = |file: &Path| probe::packet_list(file, 1, &run).expect("packets");
    // Its sound is grouped otherwise: a packet-for-packet gate would
    // refuse it.
    let (all, made) = (sound(&source), sound(&in_step));
    assert!(
        !made
            .iter()
            .all(|packet| all.iter().any(|other| other.hash == packet.hash))
    );
    check_trimmed(&source, &in_step, &original, &packets, cut, &run).expect("in step");
    // Late by a fifth of a second.
    let late = copy("late.mov", "0.2");
    assert!(matches!(
        check_trimmed(&source, &late, &original, &packets, cut, &run),
        Err(Kept::Failed(_))
    ));
    // One sample changed.
    let changed = dir.path().join("changed.mov");
    let mut bytes = fs::read(&in_step).expect("read");
    let middle = &made[made.len() / 2];
    bytes[middle.position.expect("position") as usize + 1] ^= 1;
    fs::write(&changed, bytes).expect("write");
    assert!(matches!(
        check_trimmed(&source, &changed, &original, &packets, cut, &run),
        Err(Kept::Failed(_))
    ));
}
