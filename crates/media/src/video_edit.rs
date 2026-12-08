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
//! picture there. [`turn`] copies the file and sets that matrix, 36
//! bytes, to the next quarter turn; nothing else changes, so the frames,
//! the sound and every box Glister does not know stay as they are, byte
//! for byte. Only a matrix that is a plain rotation or mirror is turned;
//! a video in another container, or with more than one video track, is
//! refused.
//!
//! The gates, before the copy is given back: it has the original's
//! length and bytes but for the matrix, which reads back as asked, and
//! GStreamer, which plays and reads videos in the library, reads the new
//! orientation from it.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use glister_domain::{Orientation, QuarterTurn};
use tempfile::{Builder, TempPath};

use crate::reencode::movie::{self, TrackMatrix};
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

/// A video edited and proven sound, in the working folder; removed when
/// dropped.
#[derive(Debug)]
pub struct EditedVideo {
    /// Its name ends with the original's extension.
    pub file: TempPath,
    /// How it shows its frames.
    pub orientation: Orientation,
}

/// Copies `source` into `work_dir` turned a quarter `turn`, as the module
/// says.
pub fn turn(source: &Path, turn: QuarterTurn, work_dir: &Path) -> Result<EditedVideo, Kept> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| ISO_MEDIA.contains(&extension.as_str()))
        .ok_or_else(|| Kept::Refused("Glister turns only MP4 and QuickTime videos".to_owned()))?;
    let track = File::open(source)
        .and_then(|mut file| movie::video_track_matrix(&mut file))
        .map_err(|error| Kept::Refused(format!("cannot read its movie header: {error}")))?;
    let orientation = orientation_of(track.matrix).ok_or_else(|| {
        Kept::Refused("its display matrix is not a plain rotation or mirror".to_owned())
    })?;
    let turned = orientation.turned(turn);
    let matrix = matrix_of(turned, track.width, track.height);
    let mut copy = Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(&format!(".{extension}"))
        .tempfile_in(work_dir)
        .map_err(|error| failed("cannot make a working file:", error))?;
    File::open(source)
        .and_then(|mut original| io::copy(&mut original, copy.as_file_mut()))
        .map_err(|error| failed("cannot copy it:", error))?;
    put_matrix(copy.as_file_mut(), track.at, matrix)
        .map_err(|error| failed("cannot turn it:", error))?;
    let file = copy.into_temp_path();
    check_turned(source, &file, track, matrix)?;
    check_read_as(&file, turned)?;
    Ok(EditedVideo {
        file,
        orientation: turned,
    })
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

#[cfg(test)]
mod tests;
