// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos edited without re-encoding: a copy made in a working folder,
//! proven to differ from the original only as asked, before anyone
//! replaces the original with it. Nothing here touches the original: it
//! is only read.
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
//! A trim keeps what plays between two times, without re-encoding:
//! `ffmpeg` copies the packets (`-c copy`), so the copy can only start on
//! a keyframe, where decoding may start, and ends just before one. The
//! start moves back to the keyframe at or before it, and the end on to the
//! next keyframe decoded at or after it (phones put one every second or
//! so): the copy keeps at least what the user chose. Then the original's
//! movie metadata (dates, place, make and model, display matrix) is
//! carried into the copy box for box, as a re-encode does
//! ([`crate::reencode`]). A file with a box at its top that ffmpeg would
//! not write again, such as an XMP packet, is refused.
//!
//! The gates: the copy holds the original's streams, in order and in
//! their codecs, with the same orientation and container facts; each
//! stream's packets are a run of the original's, byte for byte, every one
//! shifted by the same time, so sound and picture stay in step; the video
//! is exactly the original's packets from the first keyframe to the last
//! one before the end; decoded whole, it reports no error and gives one
//! frame per packet; and GStreamer reads it.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use glister_domain::{Orientation, QuarterTurn};
use tempfile::{Builder, TempPath};

use crate::reencode::movie::{self, TrackMatrix};
use crate::reencode::probe::{self, Packet, Probe, Stream};
use crate::reencode::{LOCAL_FILES, Run, check_metadata};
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
    /// Keeps what plays between these times, from its start.
    Trim(Range<Duration>),
}

/// Copies `source` into `work_dir` with `edit` made, as the module says,
/// unless `cancel` is set first. The copy, proven sound, is removed when
/// dropped; its name ends with the original's extension.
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
    let file = Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(&format!(".{extension}"))
        .tempfile_in(work_dir)
        .map_err(|error| failed("cannot make a working file:", error))?;
    match edit {
        Edit::Turn(quarter) => turn(source, *quarter, file),
        Edit::Trim(kept) => trim(source, kept, file.into_temp_path(), &Run::new(cancel)),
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
/// at least `kept`, in seconds of its own timeline, as the module says.
fn cut(packets: &[Packet], video: &Stream, kept: &Range<f64>) -> Result<Cut, Kept> {
    if kept.start >= kept.end {
        return Err(Kept::Refused("its start is not before its end".to_owned()));
    }
    let keys: Vec<usize> = (0..packets.len())
        .filter(|&index| packets[index].key && packets[index].time.is_some())
        .collect();
    let &earliest = keys
        .first()
        .ok_or_else(|| Kept::Refused("its video has no keyframe".to_owned()))?;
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
    if first == earliest && end.is_none() {
        return Err(Kept::Refused(
            "it would keep the whole video: its keyframes are too far apart".to_owned(),
        ));
    }
    Ok(Cut { first, end })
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

/// The boxes a trim may find at the top of a file: what ffmpeg writes
/// again, or empty space. Any other one, such as an XMP packet, would be
/// lost.
const TRIMMED_BOXES: [&[u8; 4]; 6] = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide"];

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
fn threads() -> String {
    (std::thread::available_parallelism().map_or(2, usize::from) / 2)
        .max(1)
        .to_string()
}

/// Copies what plays of `source` in `kept` into `copy`, as the module
/// says.
fn trim(
    source: &Path,
    kept: &Range<Duration>,
    copy: TempPath,
    run: &Run,
) -> Result<TempPath, Kept> {
    let kinds = File::open(source)
        .and_then(|mut file| movie::top_level_kinds(&mut file))
        .map_err(|error| Kept::Refused(format!("cannot read its boxes: {error}")))?;
    if let Some(other) = kinds.iter().find(|kind| !TRIMMED_BOXES.contains(kind)) {
        return Err(Kept::Refused(format!(
            "its file holds a {} box a trim would lose",
            String::from_utf8_lossy(other)
        )));
    }
    let original = probe::probe(source, run)?;
    let video = only_video(&original)?;
    let packets = probe::packet_list(source, video.index, run)?;
    // The user's times count from the start of what plays.
    let origin = original.start.unwrap_or(0.0);
    let chosen = origin + kept.start.as_secs_f64()..origin + kept.end.as_secs_f64();
    let cut = cut(&packets, video, &chosen)?;
    let from = shown(video, &packets[cut.first]).unwrap_or(origin);
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-nostats", "-v", "error", "-y"]);
    command.args(LOCAL_FILES);
    command
        .arg("-ss")
        .arg(format!("{:.6}", (from - origin).max(0.0)));
    command.arg("-i").arg(source);
    command.args(["-map", "0", "-c", "copy", "-map_metadata", "0"]);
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
    check_trimmed(source, &copy, &original, &packets, cut, run)?;
    let video_packets = cut.end.unwrap_or(packets.len()) - cut.first;
    check_decodes(&copy, video_packets, run)?;
    let read = |file: &Path| crate::read_video_metadata(file).map(|video| video.orientation);
    match (read(source), read(&copy)) {
        (_, Err(error)) => Err(failed("GStreamer cannot read the copy:", error)),
        (Ok(before), Ok(after)) if before != after => Err(Kept::Failed(format!(
            "GStreamer reads the copy as {after:?}, the original as {before:?}"
        ))),
        _ => Ok(copy),
    }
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
                (&before.kind, &before.codec, before.index, before.rotation)
                    == (&after.kind, &after.codec, after.index, after.rotation)
            });
    if !same {
        return Err(Kept::Failed(
            "the copy does not hold the original's streams as they were".to_owned(),
        ));
    }
    check_metadata(original, &result)?;
    let video = only_video(original)?;
    let kept = &packets[cut.first..cut.end.unwrap_or(packets.len())];
    let made = probe::packet_list(copy, video.index, run)?;
    let made_video = only_video(&result)?;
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
    let to = cut
        .end
        .and_then(|end| decoded(video, &packets[end]))
        .unwrap_or(f64::INFINITY);
    for (before, after) in original.streams.iter().zip(&result.streams) {
        let (all, made) = if before.index == video.index {
            (packets.to_vec(), made.clone())
        } else {
            (
                probe::packet_list(source, before.index, run)?,
                probe::packet_list(copy, after.index, run)?,
            )
        };
        if made.is_empty() {
            let lost = all
                .iter()
                .any(|packet| shown(before, packet).is_some_and(|time| time >= from && time < to));
            if lost {
                return Err(Kept::Failed(format!("its {} stream was lost", before.kind)));
            }
            continue;
        }
        let start = run_start(before, &all, after, &made, shift).ok_or_else(|| {
            Kept::Failed(format!(
                "its {} stream is not the original's, in step with the video",
                before.kind
            ))
        })?;
        if before.index == video.index && start != cut.first {
            return Err(Kept::Failed(
                "its video does not start where it was cut".to_owned(),
            ));
        }
    }
    Ok(())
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
    // A tick of either time base, and the microsecond ffmpeg's start is
    // rounded to.
    let tick = |stream: &Stream| stream.seconds(1).abs();
    let slack = 1.5 * tick(stream).max(tick(copied)) + 1e-6;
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

/// The gate on the decoding: `copy`'s video decodes whole, without an
/// error, into `frames` frames.
fn check_decodes(copy: &Path, frames: usize, run: &Run) -> Result<(), Kept> {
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
    command.args(["-threads", &threads(), "-i"]).arg(copy);
    command.args([
        "-map",
        "0:v:0",
        "-fps_mode",
        "passthrough",
        "-f",
        "null",
        "-",
    ]);
    command.args(["-progress", "pipe:1"]);
    let mut decoded = None;
    let errors = run.lines(command, "ffmpeg", &mut |line| {
        if let Some(count) = line.strip_prefix("frame=") {
            decoded = count.trim().parse::<usize>().ok();
        }
    })?;
    if let Some(error) = errors.lines().find(|line| !line.trim().is_empty()) {
        return Err(Kept::Failed(format!("decoding it reported: {error}")));
    }
    if decoded != Some(frames) {
        return Err(Kept::Failed(format!(
            "it decodes to {} frames, not {frames}",
            decoded.unwrap_or(0)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
