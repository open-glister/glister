// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos edited: a copy made in a working folder, proven to differ from
//! the original only as asked, before anyone replaces the original with
//! it. Nothing here touches the original: it is only read.
//!
//! # Turning
//!
//! An MP4 or QuickTime video says how to show its frames in its video
//! track's display matrix (`tkhd`): phones record upright and turn the
//! picture there. A turn ([`Edit::Turn`]) copies the file and sets that
//! matrix, 36 bytes, to the next quarter turn; nothing else changes, so
//! the frames, the sound and every box Glister does not know stay as they
//! are, byte for byte. Only a matrix that is a plain rotation or mirror is turned;
//! a video in another container, or with more than one video track, is
//! refused.
//!
//! The gates, before the copy is given back: it has the original's
//! length and bytes but for the matrix, which reads back as asked, and
//! GStreamer, which plays and reads videos in the library, reads the new
//! orientation from it.
//!
//! # Trimming
//!
//! A trim ([`Edit::Trim`]) keeps what plays between two times. A file
//! with a box at its top that ffmpeg would not write again, such as an
//! XMP packet, is refused. Apple's timed metadata tracks, which ffmpeg
//! writes again broken, are left out of the copy (`Probe::rewritten`).
//!
//! Without re-encoding first: `ffmpeg` copies the packets (`-c copy`), so
//! the copy can only start on a keyframe, where decoding may start, and
//! ends just before one. The start moves back to the keyframe at or before
//! it, and the end on to the next keyframe decoded at or after it: the
//! copy keeps at least what the user chose. Phones put a keyframe every
//! second or so; when that keeps more than a second beyond the
//! choice at either end, the copy is not made. Then the original's movie
//! metadata (dates, place, make and model, display matrix) is carried
//! into the copy box for box, as a re-encode does ([`crate::reencode`]).
//!
//! Its gates: the copy holds the original's streams, in order and in
//! their codecs, with the same orientation and container facts; each
//! stream's packets are a run of the original's, byte for byte, every one
//! shifted by the same time, so sound and picture stay in step
//! (uncompressed sound, whose packets a muxer groups as it likes, by its
//! samples: a run of the original's, each shown shifted so); the video
//! is exactly the original's packets from the first keyframe to the last
//! one before the end; and decoded, it reports no error and gives the
//! frames the original shows there, decoded from the keyframe before (a
//! group of frames that needs the one before it would lose some).
//!
//! When the copy is not made or fails a gate, the part chosen is
//! re-encoded instead, exactly, by [`crate::reencode`]'s encoder, as the
//! trim's [`VideoRescaling`] says (the Heavy files settings, at the
//! video's own size); the other streams are copied.
//! Its gates are the re-encode's (streams, metadata, a side-by-side decode
//! of the part, frame for frame) and the other streams' runs in step.
//!
//! Either way, GStreamer, which plays the library, reads the copy last,
//! in the original's orientation.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use glister_domain::{Orientation, QuarterTurn, VideoRescaling};
use tempfile::{Builder, TempPath};

use crate::reencode::movie::{self, TrackMatrix};
use crate::reencode::probe::{self, Packet, Probe, Stream};
use crate::reencode::{self, LOCAL_FILES, Part, Request, Run, SizeGate, check_metadata};
use crate::shrink::Kept;

/// The start of every working file's name: what a crash left can be told
/// and removed.
pub const TEMPORARY_PREFIX: &str = ".glister-video-edit-";
/// The extensions of the containers [`turn`] writes in, lowercase.
const ISO_MEDIA: [&str; 6] = ["mp4", "m4v", "mov", "qt", "3gp", "3g2"];
/// 1.0 in the matrix's 16.16 fixed point.
const ONE: i32 = 1 << 16;
/// The matrix's last column: 0, 0 and 1.0 in 2.30 fixed point.
const LAST_COLUMN: [i32; 3] = [0, 0, 1 << 30];
/// The bytes compared at a time.
const CHUNK: usize = 1 << 20;

/// The rotation and mirror part of a display matrix (`a b c d`, in units
/// of [`ONE`]) for each orientation: a point (x, y) of the frame shows at
/// (a·x + c·y, b·x + d·y), y pointing down.
const MATRICES: [(Orientation, [i32; 4]); 8] = [
    (Orientation::Normal, [1, 0, 0, 1]),
    (Orientation::MirrorHorizontal, [-1, 0, 0, 1]),
    (Orientation::Rotate180, [-1, 0, 0, -1]),
    (Orientation::MirrorVertical, [1, 0, 0, -1]),
    (Orientation::Transpose, [0, 1, 1, 0]),
    (Orientation::Rotate90, [0, 1, -1, 0]),
    (Orientation::Transverse, [0, -1, -1, 0]),
    (Orientation::Rotate270, [0, -1, 1, 0]),
];

/// The orientation `matrix` shows its frame in, if it is a plain rotation
/// or mirror.
fn orientation_of(matrix: [i32; 9]) -> Option<Orientation> {
    if matrix[2..9].iter().step_by(3).copied().collect::<Vec<_>>() != LAST_COLUMN {
        return None;
    }
    let part = [matrix[0], matrix[1], matrix[3], matrix[4]];
    MATRICES
        .iter()
        .find(|(_, units)| units.map(|unit| unit * ONE) == part)
        .map(|(orientation, _)| *orientation)
}

/// The display matrix showing a `width` × `height` frame (16.16 fixed
/// point) in `orientation`, moved back to start at the origin.
fn matrix_of(orientation: Orientation, width: i32, height: i32) -> [i32; 9] {
    let [a, b, c, d] = MATRICES
        .iter()
        .find(|(each, _)| *each == orientation)
        .map(|(_, units)| *units)
        .unwrap_or([1, 0, 0, 1]);
    let corners = [(0, 0), (width, 0), (0, height), (width, height)];
    let lowest = |shown: &dyn Fn(i32, i32) -> i32| {
        corners.iter().map(|&(x, y)| shown(x, y)).min().unwrap_or(0)
    };
    let x = -lowest(&|x, y| a * x + c * y);
    let y = -lowest(&|x, y| b * x + d * y);
    [
        a * ONE,
        b * ONE,
        LAST_COLUMN[0],
        c * ONE,
        d * ONE,
        LAST_COLUMN[1],
        x,
        y,
        LAST_COLUMN[2],
    ]
}

/// What is done to a video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// A quarter turn.
    Turn(QuarterTurn),
    /// Keeps what plays between these times, from its start; a part
    /// that must be re-encoded is made as `rescaling` says.
    Trim {
        kept: Range<Duration>,
        rescaling: VideoRescaling,
    },
}

/// Copies `source` into `work_dir` with `edit` made, as the module says,
/// unless `cancel` is set first. The copy, proven sound, is removed when
/// dropped; its name ends with the original's extension, or a
/// re-encode's ([`crate::reencode`] chooses the container).
pub fn edit(
    source: &Path,
    edit: &Edit,
    work_dir: &Path,
    cancel: &AtomicBool,
) -> Result<TempPath, Kept> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| ISO_MEDIA.contains(&extension.as_str()))
        .ok_or_else(|| Kept::Refused("Glister edits only MP4 and QuickTime videos".to_owned()))?;
    match edit {
        Edit::Turn(quarter) => turn(source, *quarter, working_file(work_dir, &extension)?),
        Edit::Trim { kept, rescaling } => {
            trim(source, kept, *rescaling, &extension, work_dir, cancel)
        }
    }
}

/// Copies `source` into `copy` turned a quarter `turn`, as the module
/// says.
fn turn(
    source: &Path,
    turn: QuarterTurn,
    mut copy: tempfile::NamedTempFile,
) -> Result<TempPath, Kept> {
    let track = File::open(source)
        .and_then(|mut file| movie::video_track_matrix(&mut file))
        .map_err(|error| Kept::Refused(format!("cannot read its movie header: {error}")))?;
    let orientation = orientation_of(track.matrix).ok_or_else(|| {
        Kept::Refused("its display matrix is not a plain rotation or mirror".to_owned())
    })?;
    let turned = orientation.turned(turn);
    let matrix = matrix_of(turned, track.width, track.height);
    File::open(source)
        .and_then(|mut original| io::copy(&mut original, copy.as_file_mut()))
        .map_err(|error| failed("cannot copy it:", error))?;
    put_matrix(copy.as_file_mut(), track.at, matrix)
        .map_err(|error| failed("cannot turn it:", error))?;
    let file = copy.into_temp_path();
    check_turned(source, &file, track, matrix)?;
    check_read_as(&file, turned)?;
    Ok(file)
}

fn failed(what: &str, error: impl std::fmt::Display) -> Kept {
    Kept::Failed(format!("{what} {error}"))
}

/// The 36 bytes of `matrix`, as a `tkhd` stores them.
fn matrix_bytes(matrix: [i32; 9]) -> Vec<u8> {
    matrix
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// Writes `matrix` at `at` in `file`, and syncs it.
fn put_matrix(file: &mut File, at: u64, matrix: [i32; 9]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.write_all(&matrix_bytes(matrix))?;
    file.sync_all()
}

/// The gate on the bytes: `copy` is `source` but for its video track's
/// matrix, at `track.at`, which reads back as `matrix`.
fn check_turned(
    source: &Path,
    copy: &Path,
    track: TrackMatrix,
    matrix: [i32; 9],
) -> Result<(), Kept> {
    let read_back = File::open(copy)
        .and_then(|mut file| movie::video_track_matrix(&mut file))
        .map_err(|error| failed("cannot read the copy's movie header:", error))?;
    if read_back.at != track.at || read_back.matrix != matrix {
        return Err(Kept::Failed(
            "the copy's display matrix is not the one written".to_owned(),
        ));
    }
    let changed = track.at..track.at + 36;
    let differs = differs_outside(source, copy, &changed)
        .map_err(|error| failed("cannot compare the copy with the original:", error))?;
    if differs {
        return Err(Kept::Failed(
            "the copy differs from the original beyond its display matrix".to_owned(),
        ));
    }
    Ok(())
}

/// Whether `a` and `b` differ in length, or in any byte outside `range`.
fn differs_outside(a: &Path, b: &Path, range: &std::ops::Range<u64>) -> io::Result<bool> {
    let (a, b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(true);
    }
    let (mut a, mut b) = (
        BufReader::with_capacity(CHUNK, a),
        BufReader::with_capacity(CHUNK, b),
    );
    let (mut left, mut right) = (vec![0; CHUNK], vec![0; CHUNK]);
    let mut at = 0u64;
    loop {
        let read = a.read(&mut left)?;
        if read == 0 {
            return Ok(false);
        }
        b.read_exact(&mut right[..read])?;
        for (index, (x, y)) in left[..read].iter().zip(&right[..read]).enumerate() {
            if x != y && !range.contains(&(at + index as u64)) {
                return Ok(true);
            }
        }
        at += read as u64;
    }
}

/// The gate on the reading: GStreamer, which the library reads videos
/// with, shows `file` in `orientation`.
fn check_read_as(file: &Path, orientation: Orientation) -> Result<(), Kept> {
    let video = crate::read_video_metadata(file)
        .map_err(|error| failed("GStreamer cannot read the copy:", error))?;
    let read = Orientation::from_exif(video.orientation.exif_value());
    if read != Some(orientation) {
        return Err(Kept::Failed(format!(
            "GStreamer reads the copy as {read:?}, not {orientation:?}"
        )));
    }
    Ok(())
}

/// How far the times the user chose, from GStreamer's position, may be
/// from `ffprobe`'s, in seconds.
const CHOSEN_SLACK: f64 = 1e-3;

/// How much more than the user chose a trim without re-encoding may keep
/// at either end, in seconds: phones put a keyframe every second or so.
const LOSSLESS_SLACK: f64 = 1.0;

/// How far before a frame's time a decode window starts or ends, in
/// seconds, so that rounding never moves a frame across it: frames are a
/// millisecond apart or more.
const WINDOW_MARGIN: f64 = 1e-4;

/// How early a re-encoded part's video may start, in seconds. When it
/// starts after the audio, MP4 stores the wait in the movie's time scale,
/// which ffmpeg writes in milliseconds, and ffmpeg rounds it down to that
/// for a video whose own time scale is very fine (1/300,000,000, from some
/// phones). A millisecond is a few hundredths of a frame.
const MOVIE_TICK: f64 = 1e-3;

/// Where a trim cuts the video, by the index of its packets: from the
/// keyframe `first` up to, but without, the keyframe `end`, or to the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cut {
    first: usize,
    end: Option<usize>,
}

/// A packet's time when it shows, in seconds of `stream`.
fn shown(stream: &Stream, packet: &Packet) -> Option<f64> {
    packet.time.map(|time| stream.seconds(time))
}

/// A packet's time when it is decoded, in seconds of `stream`.
fn decoded(stream: &Stream, packet: &Packet) -> Option<f64> {
    packet
        .decoded
        .or(packet.time)
        .map(|time| stream.seconds(time))
}

/// The cut of the `video` stream, whose packets are `packets`, keeping
/// at least `kept`, in seconds of its own timeline, as the module says;
/// `None` without a keyframe.
fn cut(packets: &[Packet], video: &Stream, kept: &Range<f64>) -> Option<Cut> {
    let keys: Vec<usize> = (0..packets.len())
        .filter(|&index| packets[index].key && packets[index].time.is_some())
        .collect();
    let &earliest = keys.first()?;
    let first = keys
        .iter()
        .rev()
        .copied()
        .find(|&index| {
            shown(video, &packets[index]).is_some_and(|time| time <= kept.start + CHOSEN_SLACK)
        })
        .unwrap_or(earliest);
    let end = keys.iter().copied().find(|&index| {
        index > first
            && decoded(video, &packets[index]).is_some_and(|time| time >= kept.end - CHOSEN_SLACK)
    });
    Some(Cut { first, end })
}

/// Whether `cut` removes something from the video, which stops at `ends`,
/// and keeps no more than [`LOSSLESS_SLACK`] beyond `kept` at either end.
fn close_enough(
    cut: Cut,
    packets: &[Packet],
    video: &Stream,
    kept: &Range<f64>,
    ends: f64,
) -> bool {
    let Some(start) = shown(video, &packets[cut.first]) else {
        return false;
    };
    let end = cut
        .end
        .and_then(|end| shown(video, &packets[end]))
        .unwrap_or(ends);
    let earliest = packets
        .iter()
        .filter_map(|packet| shown(video, packet))
        .fold(f64::INFINITY, f64::min);
    let removes = cut.end.is_some() || start > earliest + CHOSEN_SLACK;
    removes && kept.start - start <= LOSSLESS_SLACK && end - kept.end <= LOSSLESS_SLACK
}

/// The video stream of `probe`, if it has one, and only one.
fn only_video(probe: &Probe) -> Result<&Stream, Kept> {
    let videos: Vec<&Stream> = probe
        .streams
        .iter()
        .filter(|stream| stream.kind == "video")
        .collect();
    match videos[..] {
        [video] if !video.attached_picture => Ok(video),
        _ => Err(Kept::Refused(
            "it does not hold exactly one video track".to_owned(),
        )),
    }
}

/// ffmpeg's muxer for the container `file`'s extension names.
fn muxer(file: &Path) -> &'static str {
    match file
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mov" | "qt") => "mov",
        Some("3gp") => "3gp",
        Some("3g2") => "3g2",
        _ => "mp4",
    }
}

/// The threads a full decode takes: half the computer's.
fn threads() -> usize {
    (std::thread::available_parallelism().map_or(2, usize::from) / 2).max(1)
}

/// A working file in `work_dir` named with `extension`.
fn working_file(work_dir: &Path, extension: &str) -> Result<tempfile::NamedTempFile, Kept> {
    Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(&format!(".{extension}"))
        .tempfile_in(work_dir)
        .map_err(|error| failed("cannot make a working file:", error))
}

/// Copies what plays of `source` in `kept` into a file in `work_dir`, as
/// the module says: without re-encoding when its keyframes allow, else
/// re-encoding exactly that part. `extension` is the original's.
fn trim(
    source: &Path,
    kept: &Range<Duration>,
    rescaling: VideoRescaling,
    extension: &str,
    work_dir: &Path,
    cancel: &AtomicBool,
) -> Result<TempPath, Kept> {
    let run = Run::new(cancel);
    let lost = movie::lost_box(source)
        .map_err(|error| Kept::Refused(format!("cannot read its boxes: {error}")))?;
    if let Some(lost) = lost {
        return Err(Kept::Refused(format!(
            "its file holds a {lost} box a trim would lose"
        )));
    }
    let original = probe::probe(source, &run)?.rewritten();
    let video = only_video(&original)?;
    let packets = probe::packet_list(source, video.index, &run)?;
    // The user's times count from the start of what plays.
    let origin = original.start.unwrap_or(0.0);
    let chosen = origin + kept.start.as_secs_f64()..origin + kept.end.as_secs_f64();
    if chosen.start >= chosen.end {
        return Err(Kept::Refused("its start is not before its end".to_owned()));
    }
    let ends = origin + original.duration.unwrap_or(f64::INFINITY);
    let keeps = |packet: &Packet| {
        shown(video, packet)
            .is_some_and(|time| time >= chosen.start - CHOSEN_SLACK && time < chosen.end)
    };
    if packets.iter().all(keeps) {
        return Err(Kept::Refused("it keeps every frame".to_owned()));
    }
    let copied = match cut(&packets, video, &chosen) {
        Some(cut) if close_enough(cut, &packets, video, &chosen, ends) => {
            let copy = working_file(work_dir, extension)?.into_temp_path();
            match copy_cut(source, &original, &packets, cut, copy, &run) {
                Ok(copy) => Some(copy),
                Err(Kept::Cancelled) => return Err(Kept::Cancelled),
                // Not proven sound: the part is re-encoded instead.
                Err(_) => None,
            }
        }
        _ => None,
    };
    let file = match copied {
        Some(copy) => copy,
        None => reencode_part(
            source, &original, &packets, &chosen, ends, rescaling, work_dir, cancel,
        )?,
    };
    let read = |file: &Path| crate::read_video_metadata(file).map(|video| video.orientation);
    match (read(source), read(&file)) {
        (_, Err(error)) => Err(failed("GStreamer cannot read the copy:", error)),
        (Ok(before), Ok(after)) if before != after => Err(Kept::Failed(format!(
            "GStreamer reads the copy as {after:?}, the original as {before:?}"
        ))),
        _ => Ok(file),
    }
}

/// Copies the packets of `source`, as `original` reads, that `cut`
/// keeps, `packets` being its video's, into `copy`; then the gates.
fn copy_cut(
    source: &Path,
    original: &Probe,
    packets: &[Packet],
    cut: Cut,
    copy: TempPath,
    run: &Run,
) -> Result<TempPath, Kept> {
    let video = only_video(original)?;
    let origin = original.start.unwrap_or(0.0);
    let from = shown(video, &packets[cut.first]).unwrap_or(origin);
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-nostats", "-v", "error", "-y"]);
    command.args(LOCAL_FILES);
    command
        .arg("-ss")
        .arg(format!("{:.6}", (from - origin).max(0.0)));
    command.arg("-i").arg(source);
    original.map_streams(&mut command);
    command.args(["-c", "copy", "-map_metadata", "0"]);
    if let Some(to) = cut.end.and_then(|end| decoded(video, &packets[end])) {
        // ffmpeg stops before the first packet decoded this long after
        // the start: the end keyframe.
        let length = ((to - from) * 1e6).floor() / 1e6;
        command.arg("-t").arg(format!("{length:.6}"));
    }
    command.args(["-f", muxer(&copy)]).arg(&*copy);
    run.lines(command, "ffmpeg", &mut |_| {})?;
    movie::carry(source, &copy, 1.0)
        .map_err(|error| failed("cannot carry its metadata:", error))?;
    check_trimmed(source, &copy, original, packets, cut, run)?;
    // The frames the original shows there, decoded from the keyframe
    // before: a picture that needs the group before the cut is counted
    // there, and missing from the copy.
    let before = packets[..cut.first]
        .iter()
        .filter(|packet| packet.key)
        .filter_map(|packet| shown(video, packet))
        .filter(|time| *time < from)
        .fold(origin, f64::max);
    // The window starts and ends just before frames' times.
    let to = cut.end.and_then(|end| shown(video, &packets[end]));
    let shown_there = Part {
        from: before - origin,
        length: to.map(|to| to - before - WINDOW_MARGIN),
    };
    let shows = decoded_frames(source, shown_there, from - before, run)?;
    let whole = Part {
        from: 0.0,
        length: None,
    };
    let made = decoded_frames(&copy, whole, 0.0, run)?;
    if made != shows {
        return Err(Kept::Failed(format!(
            "it decodes to {made} frames, the original shows {shows} there"
        )));
    }
    Ok(copy)
}

/// Re-encodes what plays of `source`, as `original` reads, in `chosen`,
/// in seconds of its own timeline, which stops at `ends`, into a file in
/// `work_dir`, as `rescaling` says; `packets` are its video's.
#[allow(clippy::too_many_arguments)]
fn reencode_part(
    source: &Path,
    original: &Probe,
    packets: &[Packet],
    chosen: &Range<f64>,
    ends: f64,
    rescaling: VideoRescaling,
    work_dir: &Path,
    cancel: &AtomicBool,
) -> Result<TempPath, Kept> {
    let run = Run::new(cancel);
    let video = reencode::allowed_video(original)?;
    let size = rescaling.target_size(video.width, video.height);
    // 4:2:0 frames have an even size: an odd one would lose a line.
    if size.0 % 2 == 1 || size.1 % 2 == 1 {
        return Err(Kept::Refused(format!(
            "it needs re-encoding there, and its odd frame size, {}×{}, cannot be kept",
            size.0, size.1
        )));
    }
    let origin = original.start.unwrap_or(0.0);
    let part = Part {
        from: chosen.start - origin,
        length: (chosen.end < ends - CHOSEN_SLACK).then_some(chosen.end - chosen.start),
    };
    let encoder = reencode::encoder_for(rescaling.codec);
    let container = reencode::container(source, original, encoder)?;
    let request = Request {
        source,
        rescaling,
        encoder,
        size_gate: SizeGate::PLAN,
        work_dir,
        cancel,
        threads: threads(),
        progress: &|_| {},
    };
    let file = working_file(work_dir, container.extension())?.into_temp_path();
    reencode::encode(
        &request,
        &run,
        original,
        video,
        size,
        container,
        Some(part),
        &file,
    )?;
    movie::carry(source, &file, f64::from(size.0) / f64::from(video.width))
        .map_err(|error| failed("cannot carry its metadata:", error))?;
    let result = probe::probe(&file, &run)?;
    reencode::check_streams(original, &result, encoder, size)?;
    check_metadata(original, &result)?;
    // ffmpeg moves every stream back by the start of the part: the
    // frames keep their times so, but the first, which it may move up to
    // the start; and the other streams are runs of the original's.
    let shift = chosen.start;
    let made_video = only_video(&result)?;
    let made = probe::packet_list(&file, made_video.index, &run)?;
    let times = |stream: &Stream, packets: &[Packet]| {
        let mut times: Vec<f64> = packets
            .iter()
            .filter_map(|packet| shown(stream, packet))
            .collect();
        times.sort_by(f64::total_cmp);
        times
    };
    let originals = times(video, packets);
    let tick = |stream: &Stream| stream.seconds(1).abs();
    let slack = 1.5 * tick(video).max(tick(made_video)) + MOVIE_TICK;
    let kept_time = |time: &f64| {
        let wanted = time + shift;
        let next = originals.partition_point(|original| *original < wanted - slack);
        originals
            .get(next)
            .is_some_and(|original| (original - wanted).abs() <= slack)
    };
    if !times(made_video, &made).iter().skip(1).all(kept_time) {
        return Err(Kept::Failed(
            "its video is not in step with the original's".to_owned(),
        ));
    }
    let to = part.length.map_or(f64::INFINITY, |_| chosen.end);
    check_others_in_step(
        source,
        &file,
        original,
        &result,
        shift,
        chosen.start..to,
        &run,
    )?;
    let frames = decoded_frames(source, part, 0.0, &run)?;
    reencode::check_decode(&request, &run, &file, video, frames as u64, Some(part))?;
    Ok(file)
}

/// The gate on the packets, as the module says: `copy` holds `source`'s
/// streams, as `original` reads, and each is a run of the original's
/// packets shifted by one time; the video's, whose packets are `packets`,
/// is the run `cut` chose.
fn check_trimmed(
    source: &Path,
    copy: &Path,
    original: &Probe,
    packets: &[Packet],
    cut: Cut,
    run: &Run,
) -> Result<(), Kept> {
    let result = probe::probe(copy, run)?;
    let same = original.streams.len() == result.streams.len()
        && original
            .streams
            .iter()
            .zip(&result.streams)
            .all(|(before, after)| {
                (&before.kind, &before.codec, before.rotation)
                    == (&after.kind, &after.codec, after.rotation)
            });
    if !same {
        return Err(Kept::Failed(
            "the copy does not hold the original's streams as they were".to_owned(),
        ));
    }
    check_metadata(original, &result)?;
    let video = only_video(original)?;
    let kept = &packets[cut.first..cut.end.unwrap_or(packets.len())];
    let made_video = only_video(&result)?;
    let made = probe::packet_list(copy, made_video.index, run)?;
    let same_packets = made.len() == kept.len()
        && made
            .iter()
            .zip(kept)
            .all(|(made, kept)| made.hash == kept.hash);
    if !same_packets || !made.first().is_some_and(|packet| packet.key) {
        return Err(Kept::Failed(
            "its video is not the original's, from keyframe to keyframe".to_owned(),
        ));
    }
    let (Some(from), Some(start)) = (shown(video, &kept[0]), shown(made_video, &made[0])) else {
        return Err(Kept::Failed("its video has no times".to_owned()));
    };
    let shift = from - start;
    if run_start(video, packets, made_video, &made, shift) != Some(cut.first) {
        return Err(Kept::Failed(
            "its video does not start where it was cut".to_owned(),
        ));
    }
    let to = cut
        .end
        .and_then(|end| decoded(video, &packets[end]))
        .unwrap_or(f64::INFINITY);
    check_others_in_step(source, copy, original, &result, shift, from..to, run)
}

/// Every stream of `copy`, as `result` reads, but the video is a run of
/// `source`'s, as `original` reads, byte for byte, each packet `shift`
/// seconds earlier; none that had packets in `kept`, in seconds of the
/// original, is lost.
fn check_others_in_step(
    source: &Path,
    copy: &Path,
    original: &Probe,
    result: &Probe,
    shift: f64,
    kept: Range<f64>,
    run: &Run,
) -> Result<(), Kept> {
    for (before, after) in original
        .streams
        .iter()
        .zip(&result.streams)
        .filter(|(before, _)| before.kind != "video")
    {
        let all = probe::packet_list(source, before.index, run)?;
        let made = probe::packet_list(copy, after.index, run)?;
        if made.is_empty() {
            let lost = all
                .iter()
                .any(|packet| shown(before, packet).is_some_and(|time| kept.contains(&time)));
            if lost {
                return Err(Kept::Failed(format!("its {} stream was lost", before.kind)));
            }
            continue;
        }
        let in_step = if before.codec.starts_with("pcm_") {
            samples_in_step(source, copy, before, &all, after, &made, shift)
                .map_err(|error| failed("cannot compare its sound with the original's:", error))?
        } else {
            run_start(before, &all, after, &made, shift).is_some()
        };
        if !in_step {
            return Err(Kept::Failed(format!(
                "its {} stream is not the original's, in step with the video",
                before.kind
            )));
        }
    }
    Ok(())
}

/// How far apart two times of `stream` and `copied` may be and still be
/// the same: a tick of either time base, and the microsecond ffmpeg's
/// start is rounded to.
fn time_slack(stream: &Stream, copied: &Stream) -> f64 {
    let tick = |stream: &Stream| stream.seconds(1).abs();
    1.5 * tick(stream).max(tick(copied)) + 1e-6
}

/// Where in `all`, the packets of `stream`, the packets `made` of the
/// copy's `copied` stream start, if they are a run of them, byte for byte,
/// each `shift` seconds earlier.
fn run_start(
    stream: &Stream,
    all: &[Packet],
    copied: &Stream,
    made: &[Packet],
    shift: f64,
) -> Option<usize> {
    let first = made.first()?;
    let slack = time_slack(stream, copied);
    let in_step = |before: &Packet, after: &Packet| {
        before.hash == after.hash
            && match (shown(stream, before), shown(copied, after)) {
                (Some(before), Some(after)) => (before - shift - after).abs() <= slack,
                (None, None) => true,
                _ => false,
            }
    };
    let start = (0..all.len()).find(|&index| in_step(&all[index], first))?;
    let run = all.get(start..start + made.len())?;
    run.iter()
        .zip(made)
        .all(|(before, after)| in_step(before, after))
        .then_some(start)
}

/// Whether the packets `made` of the copy's `copied` stream, uncompressed
/// (PCM) sound, hold the samples of `all`, the packets of `stream` in
/// `source`, from one packet's start on, byte for byte, each shown
/// `shift` seconds earlier. A PCM packet is only a run of samples, which
/// each muxer groups as it likes: the copy's need not be the original's.
/// So each copied packet must start `shift` seconds before the original
/// shows its first sample, found by counting bytes; and where it holds
/// the samples of several of the original's packets, these must follow
/// each other without a gap, as the copy's play.
fn samples_in_step(
    source: &Path,
    copy: &Path,
    stream: &Stream,
    all: &[Packet],
    copied: &Stream,
    made: &[Packet],
    shift: f64,
) -> io::Result<bool> {
    let slack = time_slack(stream, copied);
    let close = |before: f64, after: f64| (before - shift - after).abs() <= slack;
    let Some(first) = made.first().and_then(|packet| shown(copied, packet)) else {
        return Ok(false);
    };
    let Some(start) = all
        .iter()
        .position(|packet| shown(stream, packet).is_some_and(|time| close(time, first)))
    else {
        return Ok(false);
    };
    let run = &all[start..];
    // The bytes of the run before each copied packet, and the run's packet
    // that holds the next one, from its own first byte.
    let (mut at, mut index, mut from) = (0, 0, 0);
    for packet in made {
        while run.get(index).is_some_and(|held| from + held.size <= at) {
            from += run[index].size;
            index += 1;
        }
        let Some(held) = run.get(index) else {
            return Ok(false);
        };
        let (Some(time), Some(length), Some(after)) =
            (shown(stream, held), held.duration, shown(copied, packet))
        else {
            return Ok(false);
        };
        // A sample's time grows with its bytes.
        let into = stream.seconds(length) * (at - from) as f64 / held.size as f64;
        if !close(time + into, after) {
            return Ok(false);
        }
        at += packet.size;
        // The original's packets this one runs into start where the one
        // before ends.
        let (mut next, mut next_from) = (index, from);
        while let Some(held) = run.get(next).filter(|held| next_from + held.size < at) {
            let ends = shown(stream, held)
                .zip(held.duration)
                .map(|(time, length)| time + stream.seconds(length));
            let starts = run.get(next + 1).and_then(|after| shown(stream, after));
            let (Some(ends), Some(starts)) = (ends, starts) else {
                return Ok(false);
            };
            if (ends - starts).abs() > slack {
                return Ok(false);
            }
            next_from += held.size;
            next += 1;
        }
    }
    starts_with(
        Payloads::new(File::open(source)?, run),
        Payloads::new(File::open(copy)?, made),
    )
}

/// The payloads of packets, one after the other, read from the file that
/// holds them.
struct Payloads<'a> {
    file: File,
    packets: std::slice::Iter<'a, Packet>,
    /// Where the rest of the current packet's payload is, and its length.
    at: u64,
    left: u64,
}

impl<'a> Payloads<'a> {
    fn new(file: File, packets: &'a [Packet]) -> Self {
        Self {
            file,
            packets: packets.iter(),
            at: 0,
            left: 0,
        }
    }
}

impl Read for Payloads<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.left == 0 {
            let Some(packet) = self.packets.next() else {
                return Ok(0);
            };
            self.at = packet
                .position
                .ok_or_else(|| io::Error::other("a packet has no position"))?;
            self.left = packet.size;
        }
        let wanted = buffer
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        let read = self.file.read_at(&mut buffer[..wanted], self.at)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.at += read as u64;
        self.left -= read as u64;
        Ok(read)
    }
}

/// Whether all of `copy` reads as `original` starts.
fn starts_with(mut original: impl Read, mut copy: impl Read) -> io::Result<bool> {
    let (mut left, mut right) = (vec![0; CHUNK], vec![0; CHUNK]);
    loop {
        let read = copy.read(&mut right)?;
        if read == 0 {
            return Ok(true);
        }
        match original.read_exact(&mut left[..read]) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            result => result?,
        }
        if left[..read] != right[..read] {
            return Ok(false);
        }
    }
}

/// How many frames ffmpeg decodes of `file`'s video: its `part`, read as
/// the re-encoder reads it, decoding from the keyframe before, the first
/// `skip` seconds left out. An error it reports fails the gate.
fn decoded_frames(file: &Path, part: Part, skip: f64, run: &Run) -> Result<usize, Kept> {
    let mut command = Command::new("ffmpeg");
    command.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-v",
        "error",
        "-xerror",
    ]);
    command.args(LOCAL_FILES);
    command.args(["-threads", &threads().to_string()]);
    part.input_args(&mut command);
    command.arg("-i").arg(file);
    command.args(["-map", "0:v:0"]);
    if skip > 0.0 {
        command
            .arg("-ss")
            .arg(format!("{:.6}", skip - WINDOW_MARGIN));
    }
    // Each frame as it is, in the file's own time base: a variable rate
    // never puts two on one tick.
    command.args([
        "-fps_mode",
        "passthrough",
        "-enc_time_base:v",
        "demux",
        "-f",
        "null",
        "-",
    ]);
    command.args(["-progress", "pipe:1"]);
    let mut decoded = 0;
    let errors = run.lines(command, "ffmpeg", &mut |line| {
        if let Some(count) = line.strip_prefix("frame=") {
            decoded = count.trim().parse::<usize>().unwrap_or(decoded);
        }
    })?;
    if let Some(error) = errors.lines().find(|line| !line.trim().is_empty()) {
        return Err(Kept::Failed(format!("decoding it reported: {error}")));
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests;
