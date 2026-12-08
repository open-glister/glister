// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Read-only import of a Shotwell library database.
//!
//! [`import_shotwell`] reads a Shotwell `photo.db` from a private copy, so
//! that nothing is ever written to it or beside it, and merges its photos, videos, events and tags into a
//! Glister library. It can run again at any time: a new run updates what an
//! earlier one imported instead of adding it twice (see
//! [`LibraryStore::merge_shotwell`] for which values a new run refreshes).
//!
//! Mapping decisions, from Shotwell's source:
//!
//! - Capture time: Shotwell stores the file's wall-clock time converted to
//!   Unix seconds in the importing computer's zone. Converting back in that
//!   zone ([`ImportOptions::time_zone`]) restores the wall-clock time. The
//!   offset is left unknown: Shotwell assumed it, the file did not prove it.
//! - Values the user may have corrected in Shotwell without writing them to
//!   the file (capture time, location, title, comment): when the file is
//!   first read and disagrees, or has none, Shotwell's value is kept as the
//!   user's edit, which reading the file again never replaces
//!   ([`LibraryStore::record_file_facts`]).
//! - Rotation: Shotwell keeps the orientation a photo is shown in, and
//!   leaves the file's as it was. The import keeps Shotwell's, and when
//!   the file is first read and states another, the photo is marked
//!   rotated, exactly as one rotated in Glister
//!   ([`LibraryStore::record_file_facts`]). A photo whose file was read
//!   before this rule existed is not marked by importing again.
//! - Favourite: Shotwell's "flagged" mark, its deprecated favourite flag, or
//!   a five-star rating (what Shotwell turns that flag into).
//! - Trash: the item enters Glister's Trash on the first import that sees
//!   it trashed, starting its 30 days then.
//! - Hidden: Shotwell's deprecated hidden flag, or a rejected rating (what
//!   Shotwell turns that flag into, and hides by default). A re-import
//!   changes it only where Shotwell's changed, as for favourites.
//! - Offline: Glister has no such state. The items are imported as usual
//!   and counted. Shotwell's raw flags and rating are kept with the
//!   mapping.
//! - Edits: the `transformations` text (straightening, crop, colour
//!   adjustments) is kept verbatim, and shown as the Glister edits that
//!   come closest ([`edits::convert`]); a part that cannot be read is
//!   logged here, with the photo's Shotwell id, and left out. Red-eye
//!   fixes are not converted, and the copy an external editor wrote is
//!   not used (its path is kept): both are counted. The original file is
//!   the one imported, and is never written.

#![forbid(unsafe_code)]

use std::{
    collections::HashSet,
    ffi::OsStr,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use glister_domain::{
    CaptureFacts, CaptureTime, GeoPoint, LocalDateTime, MediaItem, MediaKind, Orientation,
    PixelSize, RelativePath,
};
use glister_library_store::{
    LibraryStore, ShotwellBatch, ShotwellEvent, ShotwellItem, ShotwellMergeCounts, ShotwellTag,
    StoreError,
};
use jiff::{Timestamp, tz::TimeZone};

pub mod edits;
mod source;
#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;

use source::SourceItem;

/// Shotwell's flag bits and rating values, from its source.
pub mod flags {
    /// `PhotoTable.flags` (`LibraryPhoto` in Photo.vala).
    pub mod photo {
        /// Deprecated; Shotwell turns it into a rejected rating on load.
        pub const HIDDEN: i64 = 0x01;
        /// Deprecated; Shotwell turns it into a five-star rating on load.
        pub const FAVORITE: i64 = 0x02;
        pub const TRASH: i64 = 0x04;
        pub const OFFLINE: i64 = 0x08;
        pub const FLAGGED: i64 = 0x10;
    }

    /// `VideoTable.flags` (`Video` in Video.vala).
    pub mod video {
        pub const TRASH: i64 = 0x01;
        pub const OFFLINE: i64 = 0x02;
        pub const FLAGGED: i64 = 0x04;
    }

    /// `Rating.REJECTED` (Photo.vala).
    pub const RATING_REJECTED: i64 = -1;
    /// `Rating.FIVE`.
    pub const RATING_FIVE: i64 = 5;
}

#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// The absolute Glister library root. Shotwell items whose file lies
    /// outside it are skipped; the others are stored relative to it.
    pub library_root: PathBuf,
    /// The zone of the computer that imported the pictures into Shotwell.
    pub time_zone: TimeZone,
}

impl ImportOptions {
    /// Options for a Shotwell library imported on this computer, in its
    /// current time zone.
    pub fn new(library_root: impl Into<PathBuf>) -> Self {
        Self {
            library_root: library_root.into(),
            time_zone: TimeZone::system(),
        }
    }
}

/// What an import did.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImportSummary {
    pub photos_read: u32,
    pub videos_read: u32,
    pub events_read: u32,
    pub tags_read: u32,
    /// Items whose file lies outside the library root: not imported.
    pub skipped_outside_root: u32,
    /// Events with no item inside the library root: not imported.
    pub events_without_items: u32,
    /// Among the items inside the library root: how many Shotwell has in
    /// its trash, as favourites, hidden or rejected, offline (file missing),
    /// and with edits.
    pub trashed: u32,
    pub favourites: u32,
    pub hidden: u32,
    pub offline: u32,
    pub with_edits: u32,
    /// Among those with edits: how many have red-eye fixes, which are not
    /// converted into Glister's edits.
    pub red_eye_skipped: u32,
    /// How many have a copy an external editor wrote, which is not used.
    pub external_copies_skipped: u32,
    /// Among the items inside the library root: how many have no file on
    /// disk now, whatever Shotwell's offline flag says. They are imported
    /// all the same.
    pub missing: u32,
    pub merged: ShotwellMergeCounts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImportError {
    LibraryRootNotAbsolute(PathBuf),
    /// The Shotwell database could not be opened or read.
    Shotwell(String),
    Store(StoreError),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LibraryRootNotAbsolute(root) => {
                write!(
                    f,
                    "the library root {} is not an absolute path",
                    root.display()
                )
            }
            Self::Shotwell(detail) => write!(f, "cannot read the Shotwell database: {detail}"),
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<StoreError> for ImportError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// What a Shotwell library holds, read as an import reads it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShotwellSurvey {
    pub photos: u32,
    pub videos: u32,
    pub events: u32,
    pub tags: u32,
    /// The deepest folder holding every photo and video: the library root
    /// a first import takes. `None` without any item.
    pub common_folder: Option<PathBuf>,
}

/// Read what the Shotwell database at `shotwell_db` holds, from a private
/// copy.
pub fn survey_shotwell(shotwell_db: &Path) -> Result<ShotwellSurvey, ImportError> {
    let library = source::read(shotwell_db).map_err(ImportError::Shotwell)?;
    let mut survey = ShotwellSurvey {
        events: library.events.len() as u32,
        tags: library.tags.len() as u32,
        ..ShotwellSurvey::default()
    };
    let mut common: Option<PathBuf> = None;
    for item in &library.items {
        match item.source.kind {
            MediaKind::Photo => survey.photos += 1,
            MediaKind::Video => survey.videos += 1,
        }
        let folder = item.filename.parent().unwrap_or(Path::new("/"));
        common = Some(match common {
            None => folder.to_owned(),
            Some(common) => common
                .components()
                .zip(folder.components())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    survey.common_folder = common;
    Ok(survey)
}

/// Import the Shotwell database at `shotwell_db` into `store`. The Shotwell
/// database is only read; the merge into `store` is one transaction.
pub fn import_shotwell(
    shotwell_db: &Path,
    store: &mut LibraryStore,
    options: &ImportOptions,
) -> Result<ImportSummary, ImportError> {
    if !options.library_root.is_absolute() {
        return Err(ImportError::LibraryRootNotAbsolute(
            options.library_root.clone(),
        ));
    }
    let library = source::read(shotwell_db).map_err(ImportError::Shotwell)?;
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);

    let mut summary = ImportSummary {
        events_read: library.events.len() as u32,
        tags_read: library.tags.len() as u32,
        ..ImportSummary::default()
    };
    let mut items = Vec::with_capacity(library.items.len());
    for source in library.items {
        match source.source.kind {
            MediaKind::Photo => summary.photos_read += 1,
            MediaKind::Video => summary.videos_read += 1,
        }
        let Some(path) = source
            .filename
            .strip_prefix(&options.library_root)
            .ok()
            .and_then(RelativePath::new)
        else {
            summary.skipped_outside_root += 1;
            continue;
        };
        // One stat per item, in the pass that reads them: an error other
        // than "not found" (a folder that cannot be read) is not counted.
        summary.missing += u32::from(matches!(source.filename.try_exists(), Ok(false)));
        let item = convert(source, path, options, now_unix, &mut summary);
        items.push(item);
    }

    let events_with_items: HashSet<i64> = items
        .iter()
        .filter_map(|item| item.shotwell_event)
        .collect();
    let events: Vec<ShotwellEvent> = library
        .events
        .into_iter()
        .filter(|event| events_with_items.contains(&event.id))
        .map(|event| ShotwellEvent {
            id: event.id,
            name: event.name.filter(|name| !name.is_empty()),
            key: event.key,
        })
        .collect();
    summary.events_without_items = summary.events_read - events.len() as u32;
    let tags = library
        .tags
        .into_iter()
        .map(|tag| ShotwellTag {
            name: tag.name,
            members: tag.members,
        })
        .collect();

    summary.merged = store.merge_shotwell(
        &ShotwellBatch {
            items,
            events,
            tags,
        },
        &options.library_root,
    )?;
    Ok(summary)
}

fn convert(
    source: SourceItem,
    path: RelativePath,
    options: &ImportOptions,
    now_unix: i64,
    summary: &mut ImportSummary,
) -> ShotwellItem {
    let kind = source.source.kind;
    let flags = source.flags;
    let (trashed, offline, favourite, hidden) = match kind {
        MediaKind::Photo => (
            flags & flags::photo::TRASH != 0,
            flags & flags::photo::OFFLINE != 0,
            flags & (flags::photo::FLAGGED | flags::photo::FAVORITE) != 0,
            flags & flags::photo::HIDDEN != 0,
        ),
        MediaKind::Video => (
            flags & flags::video::TRASH != 0,
            flags & flags::video::OFFLINE != 0,
            flags & flags::video::FLAGGED != 0,
            false,
        ),
    };
    let favourite = favourite || source.rating == flags::RATING_FIVE;
    let hidden = hidden || source.rating == flags::RATING_REJECTED;
    let with_edits = source
        .transformations
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if let Some(text) = source.transformations.as_deref() {
        let converted = edits::convert(text);
        for problem in converted.problems {
            eprintln!(
                "glister: Shotwell photo {}: edits partly left out: {problem}",
                source.source.id
            );
        }
        summary.red_eye_skipped += u32::from(converted.red_eye_skipped);
    }
    summary.external_copies_skipped += u32::from(source.editable_path.is_some());
    summary.trashed += u32::from(trashed);
    summary.offline += u32::from(offline);
    summary.favourites += u32::from(favourite);
    summary.hidden += u32::from(hidden);
    summary.with_edits += u32::from(with_edits);

    let item = MediaItem {
        kind,
        mime_type: mime_type(kind, source.file_format, &source.filename).to_owned(),
        path,
        file_size: source
            .filesize
            .and_then(|size| u64::try_from(size).ok())
            .unwrap_or(0),
        captured: source
            .exposure_time
            .and_then(|seconds| wall_clock(seconds, &options.time_zone))
            .map(|local| CaptureTime {
                local,
                utc_offset: None,
            }),
        imported_at_unix: source.time_created.unwrap_or(now_unix),
        // Shotwell's import, else the row's own import time.
        import_batch: source
            .import_id
            .filter(|id| *id > 0)
            .or(source.time_created)
            .unwrap_or(now_unix),
        pixel_size: source.width.zip(source.height).and_then(|(width, height)| {
            PixelSize::new(u32::try_from(width).ok()?, u32::try_from(height).ok()?)
        }),
        orientation: source
            .orientation
            .and_then(|value| u16::try_from(value).ok())
            .and_then(Orientation::from_exif)
            .unwrap_or_default(),
        video_duration: source.clip_duration,
        favourite,
        hidden,
        trashed_at_unix: trashed.then_some(now_unix),
        title: source.title.filter(|title| !title.trim().is_empty()),
        comment: source.comment.filter(|comment| !comment.trim().is_empty()),
        event: None,
        facts: CaptureFacts {
            location: source
                .gps
                .and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
            ..CaptureFacts::default()
        },
    };
    ShotwellItem {
        source: source.source,
        item,
        exposure_time: source.exposure_time,
        shotwell_event: source.event_id.filter(|id| *id > 0),
        shotwell_path: source.filename,
        flags,
        rating: source.rating,
        transformations: source.transformations,
        editable_path: source.editable_path,
    }
}

/// The wall-clock time Shotwell read from the file, from the Unix seconds
/// it stored. Shotwell writes 0, or nothing, when the file has no date.
fn wall_clock(exposure_time: i64, time_zone: &TimeZone) -> Option<LocalDateTime> {
    if exposure_time == 0 {
        return None;
    }
    let offset = time_zone.to_offset(Timestamp::from_second(exposure_time).ok()?);
    Some(LocalDateTime::from_seconds(
        exposure_time + i64::from(offset.seconds()),
    ))
}

/// The MIME type of a photo, from Shotwell's `PhotoFileFormat` code, or of
/// a video, from its file name's extension (Shotwell records no format for
/// videos).
fn mime_type(kind: MediaKind, file_format: Option<i64>, filename: &Path) -> &'static str {
    const UNKNOWN: &str = "application/octet-stream";
    match kind {
        MediaKind::Photo => match file_format {
            Some(0) => "image/jpeg",
            // Camera raw: shared-mime-info's parent type of every raw format.
            Some(1) => "image/x-dcraw",
            Some(2) => "image/png",
            Some(3) => "image/tiff",
            Some(4) => "image/bmp",
            Some(5) => "image/gif",
            Some(6) => "image/webp",
            Some(7) => "image/avif",
            Some(8) => "image/heif",
            Some(9) => "image/jxl",
            Some(10) => "image/jp2",
            Some(11) => "image/svg+xml",
            _ => UNKNOWN,
        },
        MediaKind::Video => filename
            .extension()
            .and_then(OsStr::to_str)
            .and_then(glister_domain::media_format)
            .filter(|(kind, _)| *kind == MediaKind::Video)
            .map_or(UNKNOWN, |(_, mime_type)| mime_type),
    }
}

#[cfg(test)]
mod tests;
