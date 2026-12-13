// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Exported videos: a copy of one video made in the folder it goes to,
//! as it is or smaller, with the metadata asked. The original is only
//! read. `ffmpeg` and `ffprobe` do the work, as subprocesses, for the
//! reasons [`crate::reencode`] gives.
//!
//! # Size
//!
//! - As it is: the file's streams copied packet for packet, nothing
//!   re-encoded, in the original's container.
//! - Smaller: the picture scaled (Lanczos) so its short side is the one
//!   asked, upright (a phone's rotation is applied to the frames, which
//!   every player then shows the same), in H.264 (`libx264` at its own
//!   defaults, preset medium and CRF 23, 8-bit 4:2:0) with the sound
//!   copied, in MP4: what plays everywhere a shared copy may land. A
//!   video whose short side is already that or less goes as it is.
//!
//! A video that cannot be made smaller safely also goes as it is, and
//! [`VideoCopy::not_reduced`] says why: one [`crate::reencode`]'s allowlist
//! refuses (HDR or more than 8 bits, which an 8-bit encode would flatten,
//! interlaced, several pictures), or whose sound MP4 cannot hold as it is.
//!
//! # Metadata
//!
//! - [`Metadata::Everything`]: a video that goes as it is is the file,
//!   byte for byte; a smaller one carries the container's tags `ffmpeg`
//!   writes again, the location among them.
//! - [`Metadata::WithoutLocation`]: nothing is carried over but the
//!   creation time, the make and the model, given again one by one
//!   (`ffmpeg` writes the last two in QuickTime only). No list of location
//!   tags to remove can be complete; a list of what is kept is.
//! - [`Metadata::Nothing`]: no tag, of the container or of its streams,
//!   and no chapter.
//!
//! In the last two, and in any smaller copy, only the picture and the
//! sound are kept: a data track may locate each frame (action cameras
//! write one), and subtitles are text nobody checked. The rotation is not
//! metadata: it stays, in the display matrix of a copy made as it is, in
//! the frames of a smaller one.
//!
//! What a camera wrote inside the picture's own stream is copied with it
//! when the picture is, and AVCHD camcorders with GPS write the place
//! there: an AVCHD video (an MPEG transport stream) is not copied as it
//! is without its location or its metadata, but refused, saying so. A
//! smaller copy, re-encoded, does not carry it.
//!
//! # Files
//!
//! The copy is written to a temporary file in the folder
//! ([`super::TEMPORARY_PREFIX`]), which the caller renames. Cancelling
//! kills `ffmpeg`; then, and after any failure, the temporary file is
//! removed.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use tempfile::TempPath;

use super::TEMPORARY_PREFIX;
use crate::reencode::probe::{Probe, probe};
use crate::reencode::{Kept, LOCAL_FILES, MP4_AUDIO, Run, allowed_video, reached};

#[cfg(test)]
mod tests;

/// The bytes read between two looks at the cancel flag, when a file is
/// copied as it is.
const CHUNK: usize = 1 << 20;

/// What the container's tags say that a copy without the location still
/// says, by `ffmpeg`'s name for each, with the names `ffprobe` reads it
/// under.
const KEPT_FACTS: [(&str, &[&str]); 3] = [
    (
        "creation_time",
        &["creation_time", "com_apple_quicktime_creationdate"],
    ),
    (
        "make",
        &[
            "make",
            "com_apple_quicktime_make",
            "com_android_manufacturer",
        ],
    ),
    (
        "model",
        &["model", "com_apple_quicktime_model", "com_android_model"],
    ),
];

/// What a copy keeps of the video's metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metadata {
    Everything,
    /// The creation time, the make and the model.
    WithoutLocation,
    Nothing,
}

/// One video to copy.
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// The original: only read.
    pub source: &'a Path,
    /// The copy's short side at most, in pixels; `None` keeps its size.
    pub short_side: Option<u32>,
    pub metadata: Metadata,
    /// Where the copy is made.
    pub folder: &'a Path,
    /// Set to stop: the subprocess under way is killed.
    pub cancel: &'a AtomicBool,
    /// Told how far this video is, from 0 to 1.
    pub progress: &'a dyn Fn(f64),
}

/// A copy made, in the folder under a temporary name; removed when
/// dropped.
#[derive(Debug)]
pub struct VideoCopy {
    pub file: TempPath,
    /// Its container's extension, without the dot: `mp4` for a smaller
    /// copy, the original's otherwise.
    pub extension: String,
    /// Why it was made as it is though a smaller one was asked and it is
    /// larger: it could not be made smaller safely.
    pub not_reduced: Option<String>,
}

/// Why a video was not copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CopyError {}

impl From<Kept> for CopyError {
    fn from(kept: Kept) -> Self {
        match kept {
            Kept::Cancelled => Self::Cancelled,
            Kept::Failed(why) | Kept::Refused(why) => Self::Failed(why),
            other @ Kept::TooSmall { .. } => Self::Failed(other.to_string()),
        }
    }
}

fn failed(what: &str, error: impl std::fmt::Display) -> CopyError {
    CopyError::Failed(format!("{what}: {error}"))
}

/// Copies `request.source` into `request.folder` as the module says.
pub fn copy_video(request: &Request) -> Result<VideoCopy, CopyError> {
    let own = request
        .source
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if request.short_side.is_none() && request.metadata == Metadata::Everything {
        return copy_bytes(request, own, None);
    }
    let run = Run::new(request.cancel);
    let source = probe(request.source, &run)?;
    let (short_side, not_reduced) = match request.short_side.map(|side| reducible(&source, side)) {
        Some(Ok(true)) => (request.short_side, None),
        Some(Err(why)) => (None, Some(why)),
        None | Some(Ok(false)) => (None, None),
    };
    if short_side.is_none() && request.metadata == Metadata::Everything {
        return copy_bytes(request, own, not_reduced);
    }
    if short_side.is_none() && source.format.split(',').any(|name| name == "mpegts") {
        return Err(CopyError::Failed(
            "its camera may have written the place inside the picture, which a copy as it is \
             would keep"
                .to_owned(),
        ));
    }

    let extension = if short_side.is_some() {
        "mp4".to_owned()
    } else {
        own
    };
    let file = temporary(request.folder, &extension)?.into_temp_path();
    let mut command = Command::new("ffmpeg");
    command.args(["-nostdin", "-hide_banner", "-nostats", "-v", "error"]);
    command.args(["-progress", "pipe:1", "-y"]);
    command.args(LOCAL_FILES);
    command.arg("-i").arg(request.source);
    // The picture, not a cover, and the sound, if any; copied as they
    // are unless the picture is made smaller.
    command.args(["-map", "0:V", "-map", "0:a?", "-c", "copy"]);
    if let Some(side) = short_side {
        command.args(["-c:v", "libx264", "-preset", "medium", "-crf", "23"]);
        command.args(["-pix_fmt", "yuv420p", "-filter:v"]);
        // The short side as asked, the other in proportion and even,
        // which 4:2:0 needs.
        command.arg(format!(
            "scale='if(gt(iw,ih),-2,{side})':'if(gt(iw,ih),{side},-2)':flags=lanczos"
        ));
        // The index first: a copy shared on the web plays as it loads.
        command.args(["-movflags", "+faststart"]);
    }
    match request.metadata {
        Metadata::Everything => {}
        Metadata::WithoutLocation => {
            command.args(["-map_metadata", "-1"]);
            for (name, keys) in KEPT_FACTS {
                if let Some(value) = keys.iter().find_map(|key| source.tags.get(*key)) {
                    command.arg("-metadata").arg(format!("{name}={value}"));
                }
            }
        }
        Metadata::Nothing => {
            command.args(["-map_metadata", "-1", "-map_metadata:s", "-1"]);
            // Nor the muxer's and the encoder's own names.
            command.args(["-map_chapters", "-1", "-fflags", "+bitexact"]);
        }
    }
    if extension == "qt" {
        // `ffmpeg` names the container after the extension, and does not
        // know QuickTime's other one.
        command.args(["-f", "mov"]);
    }
    command.arg(&file);
    (request.progress)(0.0);
    run.lines(command, "ffmpeg", &mut |line| {
        if let Some(done) = reached(line, source.duration) {
            (request.progress)(done);
        }
    })?;
    File::open(&file)
        .and_then(|made| made.sync_all())
        .map_err(|error| failed("cannot write the copy", error))?;
    (request.progress)(1.0);
    Ok(VideoCopy {
        file,
        extension,
        not_reduced,
    })
}

/// Whether the video `source` can be made smaller, to `side` pixels on
/// its short side: `Ok(false)` when it is that small already, and why not
/// when it cannot be safely.
fn reducible(source: &Probe, side: u32) -> Result<bool, String> {
    let small = source
        .streams
        .iter()
        .filter(|stream| stream.kind == "video" && !stream.attached_picture)
        .all(|stream| stream.width.min(stream.height) <= side);
    if small {
        return Ok(false);
    }
    allowed_video(source).map_err(|kept| match kept {
        Kept::Refused(why) | Kept::Failed(why) => why,
        other => other.to_string(),
    })?;
    match source
        .streams
        .iter()
        .find(|stream| stream.kind == "audio" && !MP4_AUDIO.contains(&stream.codec.as_str()))
    {
        Some(odd) => Err(format!(
            "its sound ({}) cannot be kept as it is in MP4",
            if odd.codec.is_empty() {
                "unknown"
            } else {
                &odd.codec
            }
        )),
        None => Ok(true),
    }
}

/// A new temporary file in `folder`, its name ending with `extension`:
/// 0666 less the umask, as for any file a program makes, since the copy
/// is for sharing.
fn temporary(folder: &Path, extension: &str) -> Result<tempfile::NamedTempFile, CopyError> {
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(&suffix)
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(folder)
        .map_err(|error| failed("cannot write into the folder", error))
}

/// The file itself, byte for byte.
fn copy_bytes(
    request: &Request,
    extension: String,
    not_reduced: Option<String>,
) -> Result<VideoCopy, CopyError> {
    let cannot_read = |error| failed("cannot read it", error);
    let cannot_write = |error: io::Error| failed("cannot write the copy", error);
    let mut original = File::open(request.source).map_err(cannot_read)?;
    let size = original.metadata().map_err(cannot_read)?.len().max(1);
    let (mut copy, file) = temporary(request.folder, &extension)?.into_parts();
    let mut buffer = vec![0; CHUNK];
    let mut copied = 0_u64;
    (request.progress)(0.0);
    loop {
        if request.cancel.load(Ordering::Relaxed) {
            return Err(CopyError::Cancelled);
        }
        let read = match original.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(cannot_read(error)),
        };
        copy.write_all(&buffer[..read]).map_err(cannot_write)?;
        copied += read as u64;
        (request.progress)((copied as f64 / size as f64).min(1.0));
    }
    copy.sync_all().map_err(cannot_write)?;
    (request.progress)(1.0);
    Ok(VideoCopy {
        file,
        extension,
        not_reduced,
    })
}
