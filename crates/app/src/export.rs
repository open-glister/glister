// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Exporting photos: resized JPEG copies, for sharing, written into a
//! folder the user chose. The originals and their sidecars are only read.
//!
//! Each copy is rendered again from its original (see
//! [`glister_media::export`]): oriented, in sRGB, fitted to the long edge
//! chosen, never upscaled, at the JPEG quality chosen, with the edits made
//! in Shotwell rendered over it (#29).
//!
//! A copy's metadata is built from what the library holds, its edits
//! included (a capture time set in Glister), never copied from the file.
//! [`MetadataChoice`] says how much: everything Glister knows, the same
//! without the location (the default), or nothing at all. The pictures'
//! tags are among it only when the user turned that setting on (off in a
//! new library): their names in `dc:subject` and their paths in
//! `lr:hierarchicalSubject`, as in sidecars.
//!
//! [`export`] writes each copy to a temporary file in the folder, syncs
//! it, then renames it to the original's name with `.jpg`, or the first
//! free `name-1.jpg`, `name-2.jpg`…: it never replaces a file. Videos are
//! skipped. Cancelling stops after the current photo, and a full disk
//! stops the export; the copies made stay. Logs hold counts only.

use std::{
    ffi::OsString,
    fmt, fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use glister_domain::{MediaItem, MediaItemId, MediaKind};
use glister_library_store::SidecarKeywords;
use glister_media::{
    Edited,
    export::{CopyMetadata, decode_copy, encode_copy},
    fit_long_edge,
    metadata::{CaptureTime, GpsPosition},
};
use gtk::{gio, glib};
use jiff::{Timestamp, tz::Offset};

use crate::{
    folder_import::{Storage, candidate_name},
    library::Library,
    shotwell_edits,
};

#[cfg(test)]
mod tests;

/// The start of the name of a copy being written. A crash can leave one,
/// hidden, in the folder.
const TEMPORARY_PREFIX: &str = ".glister-export-";

/// Kept free on the folder's disk beyond what the copies take.
pub const FREE_SPACE_MARGIN: u64 = 64 << 20;

/// What exported copies keep of the photos' metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MetadataChoice {
    /// The capture date and time with its offset, the camera, lens and
    /// exposure, the title, the comment and the location.
    KeepLocation,
    /// The same without the location.
    #[default]
    RemoveLocation,
    /// Nothing: no EXIF and no XMP.
    RemoveAll,
}

/// How to export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The copies' long edge at most, in pixels; `None` keeps the
    /// original's size.
    pub long_edge: Option<u32>,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    pub metadata: MetadataChoice,
    /// Where the copies go.
    pub folder: PathBuf,
}

/// A photo or video to export: its original and what the library holds
/// about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Original {
    pub path: PathBuf,
    pub item: MediaItem,
    /// The edits made in Shotwell, rendered over the copy.
    pub edited: Option<Arc<Edited>>,
    /// Its tags, for the copy: none unless the user includes them.
    pub tags: SidecarKeywords,
}

/// How far an export is: `done` of `total` photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Why one photo was not exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Failure {
    /// Its original could not be read or decoded.
    Read,
    /// Its copy could not be encoded: too large for a JPEG.
    Encode,
    /// Its copy could not be written into the folder.
    Write,
}

/// What an export did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub exported: usize,
    /// The copies written, in the order of their photos.
    pub copies: Vec<PathBuf>,
    /// Videos left out: Glister exports photos only.
    pub videos: usize,
    /// Each photo that failed: why, and the error.
    pub failed: Vec<(Failure, String)>,
    /// Whether the user cancelled it before its last photo.
    pub cancelled: bool,
    /// Why it stopped before its last photo: a full disk.
    pub stopped: Option<String>,
}

impl Report {
    /// How many photos failed for `failure`.
    pub fn failed(&self, failure: Failure) -> usize {
        self.failed
            .iter()
            .filter(|(failed, _)| *failed == failure)
            .count()
    }
}

/// Why an export cannot start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The folder chosen is not there, or is not a folder.
    FolderMissing(PathBuf),
    /// Its disk lacks room for the copies and the margin.
    NotEnoughSpace { needed: u64, available: u64 },
    /// The library failed to say what to export.
    Library(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FolderMissing(folder) => {
                write!(f, "The folder {} cannot be found.", folder.display())
            }
            Self::NotEnoughSpace { needed, available } => write!(
                f,
                "Not enough space: the copies may need up to {}, and the folder's disk has {} \
                 free.",
                glib::format_size(*needed),
                glib::format_size(*available)
            ),
            Self::Library(error) => write!(f, "The library failed: {error}"),
        }
    }
}

/// The originals of `ids` that the library holds, in the order of `ids`,
/// with the edits made in Shotwell and, when the user includes them, their
/// tags, read in a few queries on the library thread.
pub fn originals(library: &Library, ids: Vec<MediaItemId>) -> Result<Vec<Original>, ExportError> {
    let read = library
        .run(move |opened| {
            let root = opened
                .root
                .clone()
                .ok_or_else(|| "the library has no folder".to_owned())?;
            let mut items = opened
                .store
                .items(&ids)
                .map_err(|error| error.to_string())?;
            // The order asked for: the timeline's.
            let order: std::collections::HashMap<MediaItemId, usize> = ids
                .iter()
                .enumerate()
                .map(|(index, id)| (*id, index))
                .collect();
            items.sort_by_key(|(id, _)| order.get(id).copied());
            let mut edited =
                shotwell_edits::read(&opened.store).map_err(|error| error.to_string())?;
            let mut tags = if opened
                .store
                .export_tags()
                .map_err(|error| error.to_string())?
            {
                opened
                    .store
                    .tag_keywords(&ids)
                    .map_err(|error| error.to_string())?
            } else {
                std::collections::HashMap::new()
            };
            Ok(items
                .into_iter()
                .map(|(id, item)| Original {
                    path: item.path.resolve(&root),
                    edited: edited.remove(&id).map(|photo| photo.edited),
                    tags: tags.remove(&id).unwrap_or_default(),
                    item,
                })
                .collect())
        })
        .recv_blocking();
    match read {
        Ok(result) => result.map_err(ExportError::Library),
        Err(_) => Err(ExportError::Library("the library is not open".to_owned())),
    }
}

/// Exports copies of the photos among `originals` into the folder
/// `settings` names, writing through `storage`. `progress` is told how far
/// it is; once `cancel` is set, it stops after the current photo.
pub fn export(
    originals: &[Original],
    settings: &Settings,
    storage: &dyn Storage,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, ExportError> {
    let folder = &settings.folder;
    if !folder.is_dir() {
        return Err(ExportError::FolderMissing(folder.clone()));
    }
    let photos: Vec<&Original> = originals
        .iter()
        .filter(|original| original.item.kind == MediaKind::Photo)
        .collect();
    let needed = photos
        .iter()
        .map(|photo| estimated_size(photo, settings))
        .sum::<u64>();
    let available = storage
        .available(folder)
        .map_err(|_| ExportError::FolderMissing(folder.clone()))?;
    if available < needed.saturating_add(FREE_SPACE_MARGIN) {
        return Err(ExportError::NotEnoughSpace { needed, available });
    }

    let mut report = Report {
        videos: originals.len() - photos.len(),
        ..Report::default()
    };
    let mut done = Progress {
        done: 0,
        total: photos.len(),
    };
    progress(done);
    let cancellable = gio::Cancellable::new();
    for photo in photos {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match export_one(photo, settings, storage, &cancellable) {
            Ok(copy) => {
                report.exported += 1;
                report.copies.push(copy);
            }
            Err(PhotoError::Failed(failure, error)) => report.failed.push((failure, error)),
            Err(PhotoError::DiskFull(error)) => {
                report.stopped = Some(format!("The folder's disk is full: {error}."));
                break;
            }
        }
        done.done += 1;
        progress(done);
    }
    if report.exported > 0
        && let Err(error) = storage.sync_folder(folder)
    {
        eprintln!("glister: export: cannot sync the folder: {error}");
    }
    log(&report);
    Ok(report)
}

/// What the copy of `photo` may take on the disk: one byte per pixel up
/// to quality 94 and three from 95 up, more than photos take at those
/// qualities; the file's own size when its pixel size is unknown.
fn estimated_size(photo: &Original, settings: &Settings) -> u64 {
    let item = &photo.item;
    let Some(size) = item.pixel_size else {
        return item.file_size;
    };
    let (width, height) = match &photo.edited {
        Some(edited) => edited.displayed_size(size.width(), size.height()),
        None => (size.width(), size.height()),
    };
    let (width, height) = match settings.long_edge {
        Some(edge) => fit_long_edge(width, height, edge),
        None => (width, height),
    };
    let bytes_per_pixel = if settings.quality >= 95 { 3 } else { 1 };
    u64::from(width) * u64::from(height) * bytes_per_pixel
}

/// Why one photo was not exported.
enum PhotoError {
    Failed(Failure, String),
    /// The disk, or the user's quota, is full: the export stops.
    DiskFull(String),
}

/// Renders, encodes and writes the copy of `photo`; where it went.
fn export_one(
    photo: &Original,
    settings: &Settings,
    storage: &dyn Storage,
    cancellable: &gio::Cancellable,
) -> Result<PathBuf, PhotoError> {
    let image = match &photo.edited {
        Some(edited) => edited.decode_copy(&photo.path, cancellable, settings.long_edge),
        None => decode_copy(&photo.path, cancellable, settings.long_edge),
    }
    .map_err(|error| PhotoError::Failed(Failure::Read, error.to_string()))?;
    let metadata = copy_metadata(photo, settings.metadata);
    let bytes = encode_copy(&image, settings.quality, metadata.as_ref())
        .map_err(|error| PhotoError::Failed(Failure::Encode, error.to_string()))?;
    let name = copy_name(&photo.path);
    write_copy(&settings.folder, &name, &bytes, storage).map_err(|error| match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            PhotoError::DiskFull(error.to_string())
        }
        _ => PhotoError::Failed(Failure::Write, error.to_string()),
    })
}

/// What a copy of `photo` states about itself under `choice`: built from
/// the library's values, never read from the file.
fn copy_metadata(photo: &Original, choice: MetadataChoice) -> Option<CopyMetadata> {
    let item = &photo.item;
    let location = match choice {
        MetadataChoice::KeepLocation => item.facts.location,
        MetadataChoice::RemoveLocation => None,
        MetadataChoice::RemoveAll => return None,
    };
    let facts = &item.facts;
    Some(CopyMetadata {
        captured: item.captured.and_then(capture_time),
        camera_make: facts.camera_make.clone(),
        camera_model: facts.camera_model.clone(),
        lens: facts.lens.clone(),
        f_number: facts.f_number.map(f64::from),
        exposure_time: facts.exposure_time_seconds,
        iso: facts.iso,
        focal_length_mm: facts.focal_length_mm.map(f64::from),
        focal_length_35mm: facts
            .focal_length_35mm
            .and_then(|mm| u16::try_from(mm).ok()),
        gps: location.map(|point| GpsPosition {
            latitude: point.latitude,
            longitude: point.longitude,
            // The library does not keep the altitude.
            altitude_m: None,
        }),
        title: item.title.clone(),
        comment: item.comment.clone(),
        keywords: photo.tags.names.clone(),
        keyword_paths: photo.tags.paths.clone(),
    })
}

/// The library's capture time as EXIF states it: its wall-clock fields
/// and its offset, when known.
fn capture_time(time: glister_domain::CaptureTime) -> Option<CaptureTime> {
    // The wall-clock time is stored as if it were UTC.
    let wall_clock = Offset::UTC.to_datetime(Timestamp::from_second(time.local.seconds()).ok()?);
    Some(CaptureTime {
        year: u16::try_from(wall_clock.year()).ok()?,
        month: wall_clock.month() as u8,
        day: wall_clock.day() as u8,
        hour: wall_clock.hour() as u8,
        minute: wall_clock.minute() as u8,
        second: wall_clock.second() as u8,
        nanosecond: 0,
        utc_offset_minutes: time
            .utc_offset
            .and_then(|offset| i16::try_from(offset.seconds() / 60).ok()),
    })
    .filter(|time| (1..=9999).contains(&time.year))
}

/// The copy's name: the original's, with `.jpg`.
fn copy_name(original: &Path) -> OsString {
    let mut name = original
        .file_stem()
        .map_or_else(|| OsString::from("photo"), ToOwned::to_owned);
    name.push(".jpg");
    name
}

/// Writes `bytes` to a temporary file in `folder`, syncs it, then renames
/// it to the first free name from `name`: `name`, `name-1`…, which it
/// returns. It never replaces a file; a failure leaves nothing behind.
fn write_copy(
    folder: &Path,
    name: &OsString,
    bytes: &[u8],
    storage: &dyn Storage,
) -> io::Result<PathBuf> {
    const MAX_NAMES: u32 = 10_000;
    // 0666 less the umask, as for any file a program makes: the copy is
    // for sharing.
    let (mut file, temporary) = tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(folder)?
        .into_parts();
    storage.write(&mut file, bytes)?;
    file.sync_all()?;
    let mut temporary = temporary;
    for number in 0..MAX_NAMES {
        let path = folder.join(candidate_name(name, number));
        match temporary.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                temporary = error.path;
            }
            Err(error) => return Err(error.error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free name for the copy",
    ))
}

/// Logs what an export did, in counts only: never a file's name.
fn log(report: &Report) {
    let failures =
        [Failure::Read, Failure::Encode, Failure::Write].map(|failure| report.failed(failure));
    if failures.iter().any(|count| *count > 0) {
        eprintln!(
            "glister: export: {} photos could not be read, {} could not be encoded, {} could \
             not be written",
            failures[0], failures[1], failures[2]
        );
    }
    if report.stopped.is_some() {
        eprintln!(
            "glister: export stopped after {} copies: the disk is full",
            report.exported
        );
    }
}
