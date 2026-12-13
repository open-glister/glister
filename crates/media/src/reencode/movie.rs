// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Carrying an MP4 or QuickTime original's movie metadata into its
//! re-encoded copy, box for box. ffmpeg's muxer rewrites what it
//! understands and drops the rest: Apple's `mdta` keys (make, model,
//! location, creation date) and the QuickTime `©xyz`, `©mak` and `©mod`
//! of an MP4 do not survive it.
//!
//! [`carry`] gives the copy's movie box (`moov`, which ffmpeg writes last,
//! after the media data) the original's:
//!
//! - `mvhd` creation and modification times;
//! - `udta` and `meta` boxes, byte for byte, in place of ffmpeg's;
//! - video track display matrix (`tkhd`): rotation and flip as they are,
//!   the translation scaled with the frame, so a cap keeps it pointing at
//!   the frame's edge.
//!
//! Nothing else moves: the media data stays where it is, so no chunk
//! offset changes. The gates then read both files back to check.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The largest movie box read, in bytes: a sample table of hours of video
/// stays far below it.
const MAX_MOVIE_BOX: u64 = 256 << 20;

/// A box's place in a buffer: its type, and where it and its content
/// start and end.
#[derive(Clone, Copy, Debug)]
struct Child {
    kind: [u8; 4],
    start: usize,
    content: usize,
    end: usize,
}

/// The boxes directly in `data`.
fn children(data: &[u8]) -> io::Result<Vec<Child>> {
    let mut boxes = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let size = u32::from_be_bytes(data[at..at + 4].try_into().map_err(invalid)?) as u64;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().map_err(invalid)?;
        let (size, header) = match size {
            0 => ((data.len() - at) as u64, 8),
            1 => {
                let large = data
                    .get(at + 8..at + 16)
                    .ok_or_else(|| invalid("truncated box"))?;
                (u64::from_be_bytes(large.try_into().map_err(invalid)?), 16)
            }
            size => (size, 8),
        };
        let end = at
            .checked_add(usize::try_from(size).map_err(invalid)?)
            .filter(|end| *end <= data.len() && size >= header as u64)
            .ok_or_else(|| invalid("a box runs past its parent"))?;
        boxes.push(Child {
            kind,
            start: at,
            content: at + header,
            end,
        });
        at = end;
    }
    if at != data.len() {
        return Err(invalid("trailing bytes after the last box"));
    }
    Ok(boxes)
}

/// The length of the header of `whole`, a box: 16 with a 64-bit size.
fn header_len(whole: &[u8]) -> usize {
    if whole.get(..4) == Some(&[0, 0, 0, 1][..]) {
        16
    } else {
        8
    }
}

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

/// The boxes at the top of `file`: each one's type, where it starts and
/// its size.
fn top_level(file: &mut File) -> io::Result<Vec<([u8; 4], u64, u64)>> {
    let length = file.metadata()?.len();
    let mut boxes = Vec::new();
    let mut at = 0;
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at))?;
        let mut header = [0; 16];
        file.read_exact(&mut header[..8])?;
        let mut size = u64::from(u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]));
        let mut header_len = 8;
        if size == 1 {
            file.read_exact(&mut header[8..])?;
            size = u64::from_be_bytes(header[8..].try_into().map_err(invalid)?);
            header_len = 16;
        } else if size == 0 {
            size = length - at;
        }
        if size < header_len {
            return Err(invalid("a box smaller than its header"));
        }
        boxes.push((header[4..8].try_into().map_err(invalid)?, at, size));
        at = at
            .checked_add(size)
            .ok_or_else(|| invalid("a box past the end of the file"))?;
    }
    Ok(boxes)
}

/// The boxes ffmpeg writes again at the top of a file (a fragmented
/// movie's fragments and indexes too, which a whole movie no longer
/// needs), or empty space. Any other one, such as an XMP packet, is lost
/// when the file is written again.
const WRITTEN_AGAIN: [&[u8; 4]; 10] = [
    b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"moof", b"mfra", b"sidx", b"styp",
];

/// The type of the first box at the top of `file` that writing the file
/// again would lose, if it holds one.
pub(crate) fn lost_box(file: &Path) -> io::Result<Option<String>> {
    Ok(top_level(&mut File::open(file)?)?
        .into_iter()
        .map(|(kind, ..)| kind)
        .find(|kind| !WRITTEN_AGAIN.contains(&kind))
        .map(|kind| String::from_utf8_lossy(&kind).into_owned()))
}

/// The top-level `moov` of `file`: where it starts, and its bytes.
fn movie_box(file: &mut File) -> io::Result<(u64, Vec<u8>)> {
    let length = file.metadata()?.len();
    let (_, at, size) = top_level(file)?
        .into_iter()
        .find(|(kind, ..)| kind == b"moov")
        .ok_or_else(|| invalid("no movie box"))?;
    if size > MAX_MOVIE_BOX || at + size > length {
        return Err(invalid("the movie box is too large or truncated"));
    }
    file.seek(SeekFrom::Start(at))?;
    let mut data = vec![0; size as usize];
    file.read_exact(&mut data)?;
    Ok((at, data))
}

/// The handler type of a `trak`'s media (`vide`, `soun`…).
fn handler(trak: &[u8]) -> io::Result<Option<[u8; 4]>> {
    for child in children(trak)? {
        if &child.kind != b"mdia" {
            continue;
        }
        let media = &trak[child.content..child.end];
        for inner in children(media)? {
            if &inner.kind == b"hdlr" {
                // Version and flags, pre-defined, then the handler type.
                let handler = media
                    .get(inner.content + 8..inner.content + 12)
                    .ok_or_else(|| invalid("short hdlr"))?;
                return Ok(Some(handler.try_into().map_err(invalid)?));
            }
        }
    }
    Ok(None)
}

/// What [`carry`] takes from the original.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Original {
    /// `mvhd`'s creation and modification times.
    times: Option<(u64, u64)>,
    /// The video track's display matrix.
    matrix: Option<[i32; 9]>,
    /// Its `udta` and `meta` boxes, whole, in their order.
    metadata: Vec<Vec<u8>>,
}

/// Where a `tkhd`'s matrix starts in its content, by version.
fn matrix_offset(version: u8) -> usize {
    if version == 1 { 52 } else { 40 }
}

fn read_original(moov: &[u8]) -> io::Result<Original> {
    let content = &moov[header_len(moov)..];
    let mut original = Original::default();
    for child in children(content)? {
        let data = &content[child.content..child.end];
        match &child.kind {
            b"mvhd" => original.times = Some(movie_times(data)?),
            b"udta" | b"meta" => original
                .metadata
                .push(content[child.start..child.end].to_vec()),
            b"trak" if original.matrix.is_none() && handler(data)? == Some(*b"vide") => {
                original.matrix = track_matrix(data)?;
            }
            _ => {}
        }
    }
    Ok(original)
}

/// `mvhd`'s creation and modification times, version 0 or 1.
fn movie_times(mvhd: &[u8]) -> io::Result<(u64, u64)> {
    let short = || invalid("short mvhd");
    match mvhd.first() {
        Some(1) => {
            let creation = mvhd.get(4..12).ok_or_else(short)?;
            let modification = mvhd.get(12..20).ok_or_else(short)?;
            Ok((
                u64::from_be_bytes(creation.try_into().map_err(invalid)?),
                u64::from_be_bytes(modification.try_into().map_err(invalid)?),
            ))
        }
        Some(_) => {
            let creation = mvhd.get(4..8).ok_or_else(short)?;
            let modification = mvhd.get(8..12).ok_or_else(short)?;
            Ok((
                u64::from(u32::from_be_bytes(creation.try_into().map_err(invalid)?)),
                u64::from(u32::from_be_bytes(
                    modification.try_into().map_err(invalid)?,
                )),
            ))
        }
        None => Err(short()),
    }
}

/// The display matrix of a `trak`'s `tkhd`.
fn track_matrix(trak: &[u8]) -> io::Result<Option<[i32; 9]>> {
    for child in children(trak)? {
        if &child.kind != b"tkhd" {
            continue;
        }
        let tkhd = &trak[child.content..child.end];
        let offset = matrix_offset(*tkhd.first().ok_or_else(|| invalid("empty tkhd"))?);
        let bytes = tkhd
            .get(offset..offset + 36)
            .ok_or_else(|| invalid("short tkhd"))?;
        let mut matrix = [0; 9];
        for (value, word) in matrix.iter_mut().zip(bytes.chunks_exact(4)) {
            *value = i32::from_be_bytes(word.try_into().map_err(invalid)?);
        }
        return Ok(Some(matrix));
    }
    Ok(None)
}

/// `mvhd` with `times`; refused if version 0 cannot hold them.
fn with_times(mvhd: &[u8], (creation, modification): (u64, u64)) -> io::Result<Vec<u8>> {
    let mut out = mvhd.to_vec();
    let content = header_len(mvhd);
    match out.get(content) {
        Some(1) => {
            out[content + 4..content + 12].copy_from_slice(&creation.to_be_bytes());
            out[content + 12..content + 20].copy_from_slice(&modification.to_be_bytes());
        }
        Some(_) => {
            let (creation, modification) = (
                u32::try_from(creation).map_err(invalid)?,
                u32::try_from(modification).map_err(invalid)?,
            );
            out[content + 4..content + 8].copy_from_slice(&creation.to_be_bytes());
            out[content + 8..content + 12].copy_from_slice(&modification.to_be_bytes());
        }
        None => return Err(invalid("short mvhd")),
    }
    Ok(out)
}

/// The original's `matrix`, its translation scaled by `scale`.
fn scaled(matrix: [i32; 9], scale: f64) -> [i32; 9] {
    let mut out = matrix;
    for index in [6, 7] {
        out[index] = (f64::from(matrix[index]) * scale).round() as i32;
    }
    out
}

/// `trak` (a whole box) with its `tkhd` matrix set to `matrix`.
fn with_matrix(trak: &[u8], matrix: [i32; 9]) -> io::Result<Vec<u8>> {
    let mut out = trak.to_vec();
    let header = header_len(trak);
    for child in children(&trak[header..])? {
        if &child.kind != b"tkhd" {
            continue;
        }
        let at = header + child.content;
        let offset = at + matrix_offset(trak[at]);
        if offset + 36 > header + child.end {
            return Err(invalid("short tkhd"));
        }
        for (index, value) in matrix.iter().enumerate() {
            out[offset + 4 * index..offset + 4 * index + 4].copy_from_slice(&value.to_be_bytes());
        }
        return Ok(out);
    }
    Err(invalid("a track without tkhd"))
}

/// Gives `copy`, re-encoded from `original` with its frame scaled by
/// `scale`, the original's movie metadata, as the module says. `copy`'s
/// movie box must be its last box, as ffmpeg writes it.
pub(crate) fn carry(original: &Path, copy: &Path, scale: f64) -> io::Result<()> {
    let (_, source) = movie_box(&mut File::open(original)?)?;
    let from = read_original(&source)?;
    let mut file = OpenOptions::new().read(true).write(true).open(copy)?;
    let (at, moov) = movie_box(&mut file)?;
    if at + moov.len() as u64 != file.metadata()?.len() {
        return Err(invalid("the copy's movie box is not its last box"));
    }
    let content = &moov[header_len(&moov)..];
    let mut out = Vec::with_capacity(moov.len());
    let mut video_done = false;
    for child in children(content)? {
        let whole = &content[child.start..child.end];
        let inner = &content[child.content..child.end];
        match &child.kind {
            b"mvhd" => match from.times {
                Some(times) => out.extend(with_times(whole, times)?),
                None => out.extend_from_slice(whole),
            },
            // The original's, below.
            b"udta" | b"meta" => {}
            b"trak" if !video_done && handler(inner)? == Some(*b"vide") => {
                video_done = true;
                match from.matrix {
                    Some(matrix) => out.extend(with_matrix(whole, scaled(matrix, scale))?),
                    None => out.extend_from_slice(whole),
                }
            }
            _ => out.extend_from_slice(whole),
        }
    }
    for metadata in &from.metadata {
        out.extend_from_slice(metadata);
    }
    let size = u32::try_from(out.len() + 8).map_err(invalid)?;
    let mut new = Vec::with_capacity(out.len() + 8);
    new.extend_from_slice(&size.to_be_bytes());
    new.extend_from_slice(b"moov");
    new.extend(out);
    file.set_len(at)?;
    file.seek(SeekFrom::Start(at))?;
    file.write_all(&new)?;
    file.sync_all()
}

/// The display matrix of a file's only video track: where its 36 bytes
/// sit in the file, what they hold, and the track's width and height
/// (16.16 fixed point), which the matrix turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrackMatrix {
    pub at: u64,
    pub matrix: [i32; 9],
    pub width: i32,
    pub height: i32,
}

/// [`TrackMatrix`] of `file`, an MP4 or QuickTime file; refused unless it
/// has exactly one video track.
pub(crate) fn video_track_matrix(file: &mut File) -> io::Result<TrackMatrix> {
    let (moov_at, moov) = movie_box(file)?;
    let header = header_len(&moov);
    let content = &moov[header..];
    let mut found = None;
    for child in children(content)? {
        let trak = &content[child.content..child.end];
        if &child.kind != b"trak" || handler(trak)? != Some(*b"vide") {
            continue;
        }
        if found.is_some() {
            return Err(invalid("it has more than one video track"));
        }
        let tkhd = children(trak)?
            .into_iter()
            .find(|inner| &inner.kind == b"tkhd")
            .ok_or_else(|| invalid("its video track has no header"))?;
        let data = &trak[tkhd.content..tkhd.end];
        let offset = matrix_offset(*data.first().ok_or_else(|| invalid("empty tkhd"))?);
        let bytes = data
            .get(offset..offset + 44)
            .ok_or_else(|| invalid("short tkhd"))?;
        let word = |index: usize| {
            i32::from_be_bytes([
                bytes[4 * index],
                bytes[4 * index + 1],
                bytes[4 * index + 2],
                bytes[4 * index + 3],
            ])
        };
        let mut matrix = [0; 9];
        for (index, value) in matrix.iter_mut().enumerate() {
            *value = word(index);
        }
        let within = header + child.content + tkhd.content + offset;
        found = Some(TrackMatrix {
            at: moov_at + within as u64,
            matrix,
            width: word(9),
            height: word(10),
        });
    }
    found.ok_or_else(|| invalid("it has no video track"))
}

/// The movie metadata [`carry`] gives, read from `file`: the creation and
/// modification times, the video track's display matrix, and the `udta`
/// and `meta` boxes.
#[cfg(test)]
pub(super) fn metadata_of(file: &Path) -> io::Result<Original> {
    let (_, moov) = movie_box(&mut File::open(file)?)?;
    read_original(&moov)
}

/// Appends `boxes`, whole boxes, at the end of the movie box of `file`,
/// whose movie box must be last: how tests give a synthetic clip the
/// metadata phones write.
#[cfg(test)]
pub(crate) fn append_to_movie(file: &Path, boxes: &[u8]) -> io::Result<()> {
    let mut handle = OpenOptions::new().read(true).write(true).open(file)?;
    let (at, mut moov) = movie_box(&mut handle)?;
    if header_len(&moov) != 8 || at + moov.len() as u64 != handle.metadata()?.len() {
        return Err(invalid("not a 32-bit movie box at the end of the file"));
    }
    moov.extend_from_slice(boxes);
    let size = u32::try_from(moov.len()).map_err(invalid)?;
    moov[..4].copy_from_slice(&size.to_be_bytes());
    handle.seek(SeekFrom::Start(at))?;
    handle.write_all(&moov)?;
    Ok(())
}
