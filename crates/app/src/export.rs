// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Exporting photos and videos: copies for sharing, written into a folder
//! the user chose. The originals and their sidecars are only read.
//!
//! A photo's copy is a JPEG, rendered again from its original (see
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
//! A video's copy is made by [`glister_media::export::video`]: its streams
//! copied as they are, or, when a smaller size is chosen and the video is
//! larger, scaled into H.264 in MP4. Its metadata is the file's own, not
//! the library's: all of it, the creation time and the camera without the
//! location, or none, as [`MetadataChoice`] says. A video that cannot be
//! made smaller safely is copied as it is, and the report counts it.
//!
//! [`export`] writes each copy to a temporary file in the folder, syncs
//! it, then renames it to the original's name, with `.jpg` for a photo
//! and `.mp4` for a smaller video, or the first free `name-1.jpg`,
//! `name-2.jpg`…: it never replaces a file. Cancelling stops after the
//! current photo, or at once within a video, whose unfinished copy is
//! removed; a full disk stops the export; the copies made stay. Logs
//! hold counts only.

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
    export::{
        CopyMetadata, TEMPORARY_PREFIX, decode_copy, encode_copy,
        video::{self, copy_video},
    },
    fit_long_edge,
    metadata::{CaptureTime, GpsPosition},
};
use gtk::{gio, glib};
use jiff::{Timestamp, tz::Offset};

use crate::{
    folder_import::{Storage, candidate_name},
    library::Library,
    photo_edits,
};

#[cfg(test)]
mod tests;

/// Kept free on the folder's disk beyond what the copies take.
pub const FREE_SPACE_MARGIN: u64 = 64 << 20;

/// What exported copies keep of the originals' metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MetadataChoice {
    /// The capture date and time with its offset, the camera, lens and
    /// exposure, the title, the comment and the location.
    KeepLocation,
    /// The same without the location.
    #[default]
    RemoveLocation,
    /// Nothing: no EXIF and no XMP, no tag in a video.
    RemoveAll,
}

/// How to export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The photos' copies' long edge at most, in pixels; `None` keeps the
    /// original's size.
    pub long_edge: Option<u32>,
    /// The videos' copies' short side at most, in pixels (1080 for
    /// 1080p); `None` keeps the original's size.
    pub video_short_side: Option<u32>,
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

/// How far an export is: `done` of `total` items, and `part` of the next
/// one, from 0 to 1, which a video says as it goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub part: f64,
}

/// Why one item was not exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Failure {
    /// Its original could not be read or decoded.
    Read,
    /// Its copy could not be encoded: too large for a JPEG.
    Encode,
    /// Its copy could not be written into the folder.
    Write,
    /// A video `ffmpeg` could not copy.
    Video,
}

/// What an export did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The photos exported.
    pub photos: usize,
    /// The videos exported.
    pub videos: usize,
    /// The copies written, in the order of their originals.
    pub copies: Vec<PathBuf>,
    /// Videos among them copied as they are though a smaller size was
    /// chosen and they are larger: they could not be made smaller safely.
    pub not_reduced: usize,
    /// Each item that failed: why, and the error.
    pub failed: Vec<(Failure, String)>,
    /// Whether the user cancelled it before its last item.
    pub cancelled: bool,
    /// Why it stopped before its last item: a full disk.
    pub stopped: Option<String>,
}

impl Report {
    /// How many items failed for `failure`.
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
            let mut edited = photo_edits::read(&opened.store).map_err(|error| error.to_string())?;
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

/// Exports copies of `originals` into the folder `settings` names,
/// writing the photos through `storage`. `progress` is told how far it
/// is; once `cancel` is set, it stops after the current photo, or within
/// the current video.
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
    let needed = originals
        .iter()
        .map(|original| estimated_size(original, settings))
        .sum::<u64>();
    let available = storage
        .available(folder)
        .map_err(|_| ExportError::FolderMissing(folder.clone()))?;
    if available < needed.saturating_add(FREE_SPACE_MARGIN) {
        return Err(ExportError::NotEnoughSpace { needed, available });
    }

    let mut report = Report::default();
    let mut done = Progress {
        done: 0,
        total: originals.len(),
        part: 0.0,
    };
    progress(done);
    let cancellable = gio::Cancellable::new();
    for original in originals {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let exported = match original.item.kind {
            MediaKind::Photo => {
                export_one(original, settings, storage, &cancellable).map(|copy| (copy, true))
            }
            MediaKind::Video => export_video(original, settings, cancel, &|part| {
                progress(Progress { part, ..done });
            }),
        };
        match exported {
            Ok((copy, as_asked)) => {
                match original.item.kind {
                    MediaKind::Photo => report.photos += 1,
                    MediaKind::Video => report.videos += 1,
                }
                report.not_reduced += usize::from(!as_asked);
                report.copies.push(copy);
            }
            Err(ItemError::Failed(failure, error)) => report.failed.push((failure, error)),
            Err(ItemError::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(ItemError::DiskFull(error)) => {
                report.stopped = Some(format!("The folder's disk is full: {error}."));
                break;
            }
        }
        done.done += 1;
        progress(done);
    }
    if !report.copies.is_empty()
        && let Err(error) = storage.sync_folder(folder)
    {
        eprintln!("glister: export: cannot sync the folder: {error}");
    }
    log(&report);
    Ok(report)
}

/// What the copy of `photo` may take on the disk, at most. A photo: one
/// byte per pixel up to quality 94 and three from 95 up, more than photos
/// take at those qualities; the file's own size when its pixel size is
/// unknown. A video: its file's size, which a smaller copy stays under.
fn estimated_size(photo: &Original, settings: &Settings) -> u64 {
    let item = &photo.item;
    let Some(size) = item.pixel_size.filter(|_| item.kind == MediaKind::Photo) else {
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

/// Why one item was not exported.
enum ItemError {
    Failed(Failure, String),
    /// The disk, or the user's quota, is full: the export stops.
    DiskFull(String),
    /// The user cancelled it within a video.
    Cancelled,
}

impl ItemError {
    /// A copy that could not be written into the folder.
    fn write(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
                Self::DiskFull(error.to_string())
            }
            _ => Self::Failed(Failure::Write, error.to_string()),
        }
    }
}

/// Renders, encodes and writes the copy of `photo`; where it went.
fn export_one(
    photo: &Original,
    settings: &Settings,
    storage: &dyn Storage,
    cancellable: &gio::Cancellable,
) -> Result<PathBuf, ItemError> {
    let image = match &photo.edited {
        Some(edited) => edited.decode_copy(&photo.path, cancellable, settings.long_edge),
        None => decode_copy(&photo.path, cancellable, settings.long_edge),
    }
    .map_err(|error| ItemError::Failed(Failure::Read, error.to_string()))?;
    let metadata = copy_metadata(photo, settings.metadata);
    let bytes = encode_copy(&image, settings.quality, metadata.as_ref())
        .map_err(|error| ItemError::Failed(Failure::Encode, error.to_string()))?;
    let name = copy_name(&photo.path);
    write_copy(&settings.folder, &name, &bytes, storage).map_err(ItemError::write)
}

/// Copies `video` into the folder, as it is or smaller; where the copy
/// went, and whether it is as small as asked: `false` for a video copied
/// as it is because it could not be made smaller safely.
fn export_video(
    video: &Original,
    settings: &Settings,
    cancel: &AtomicBool,
    progress: &dyn Fn(f64),
) -> Result<(PathBuf, bool), ItemError> {
    let made = copy_video(&video::Request {
        source: &video.path,
        short_side: settings.video_short_side,
        metadata: match settings.metadata {
            MetadataChoice::KeepLocation => video::Metadata::Everything,
            MetadataChoice::RemoveLocation => video::Metadata::WithoutLocation,
            MetadataChoice::RemoveAll => video::Metadata::Nothing,
        },
        folder: &settings.folder,
        cancel,
        progress,
    })
    .map_err(|error| match error {
        video::CopyError::Cancelled => ItemError::Cancelled,
        video::CopyError::Failed(why) => ItemError::Failed(Failure::Video, why),
    })?;
    let name = video_name(&video.path, &made.extension);
    let copy = keep(made.file, &settings.folder, &name).map_err(ItemError::write)?;
    Ok((copy, made.not_reduced.is_none()))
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

/// The name of a video's copy in a container of `extension`: the
/// original's, as it is when the container is its own.
fn video_name(original: &Path, extension: &str) -> OsString {
    let own = original
        .extension()
        .is_some_and(|own| own.to_string_lossy().eq_ignore_ascii_case(extension));
    if let Some(name) = original.file_name().filter(|_| own) {
        return name.to_owned();
    }
    let mut name = original
        .file_stem()
        .map_or_else(|| OsString::from("video"), ToOwned::to_owned);
    if !extension.is_empty() {
        name.push(".");
        name.push(extension);
    }
    name
}

/// Writes `bytes` to a temporary file in `folder`, syncs it, then gives
/// it its name ([`keep`]). A failure leaves nothing behind.
fn write_copy(
    folder: &Path,
    name: &OsString,
    bytes: &[u8],
    storage: &dyn Storage,
) -> io::Result<PathBuf> {
    // 0666 less the umask, as for any file a program makes: the copy is
    // for sharing.
    let (mut file, temporary) = tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(folder)?
        .into_parts();
    storage.write(&mut file, bytes)?;
    file.sync_all()?;
    keep(temporary, folder, name)
}

/// Renames `temporary`, a copy written in `folder`, to the first free
/// name from `name`: `name`, `name-1`…, which it returns. It never
/// replaces a file; when no name is free, the copy is removed.
fn keep(mut temporary: tempfile::TempPath, folder: &Path, name: &OsString) -> io::Result<PathBuf> {
    const MAX_NAMES: u32 = 10_000;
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
    let failures = [
        Failure::Read,
        Failure::Encode,
        Failure::Write,
        Failure::Video,
    ]
    .map(|failure| report.failed(failure));
    if failures.iter().any(|count| *count > 0) {
        eprintln!(
            "glister: export: {} photos could not be read, {} could not be encoded, {} copies \
             could not be written, {} videos could not be copied",
            failures[0], failures[1], failures[2], failures[3]
        );
    }
    if report.stopped.is_some() {
        eprintln!(
            "glister: export stopped after {} copies: the disk is full",
            report.copies.len()
        );
    }
}
