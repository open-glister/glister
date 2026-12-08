// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Read-only import of a Shotwell library database.
//!
//! [`import_shotwell`] reads a Shotwell `photo.db` from a private copy, so
//! that nothing is ever written to it or beside it, and adds its photos,
//! videos, events and tags to a Glister library, in Glister's own terms
//! ([`LibraryStore::import_library`]): the library keeps nothing of
//! Shotwell's. It is meant to run once. Run again, it adds the files the
//! library does not hold yet, and changes nothing already there.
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
//!   leaves the file's as it was. The import reads each photo's file for
//!   its own: where Shotwell's is another, the photo comes in rotated,
//!   exactly as one rotated in Glister. A photo whose file cannot be read
//!   then is not: it takes its file's orientation once it is read.
//! - Favourite: Shotwell's "flagged" mark, its deprecated favourite flag, or
//!   four stars and more. Glister has no stars: the ratings are not kept.
//! - Trash: the item enters Glister's Trash, starting its 30 days then.
//! - Hidden: Shotwell's deprecated hidden flag, or a rejected rating (what
//!   Shotwell turns that flag into, and hides by default).
//! - Offline: Glister has no such state. The items are imported as usual
//!   and counted.
//! - Edits: the `transformations` text (straightening, crop, colour
//!   adjustments) becomes the Glister edits that come closest
//!   ([`edits::convert`]), the photo's own from then on; a part that
//!   cannot be read is logged here, with the photo's Shotwell id, and
//!   left out. Red-eye fixes are not converted, and the copy an external
//!   editor wrote is not used: both are counted. The original file is the
//!   one imported, and is never written.

#![forbid(unsafe_code)]

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use glister_domain::{
    CaptureFacts, CaptureTime, GeoPoint, LocalDateTime, MediaItem, MediaKind, Orientation,
    PixelSize, RelativePath,
};
use glister_library_store::{
    ImportCounts, ImportedEvent, ImportedItem, ImportedTag, LibraryImport, LibraryStore, StoreError,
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
    /// `Rating.FOUR`: from there up, a favourite in Glister.
    pub const RATING_FOUR: i64 = 4;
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
    /// How many photos the user rotated in Shotwell: shown there in
    /// another orientation than their file states.
    pub rotated: u32,
    pub added: ImportCounts,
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
/// database is only read, and each photo's file for its orientation; the
/// addition to `store` is one transaction.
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
    // Where each of Shotwell's events is among those imported.
    let event_index: HashMap<i64, usize> = library
        .events
        .iter()
        .enumerate()
        .map(|(index, event)| (event.id, index))
        .collect();
    let mut items = Vec::with_capacity(library.items.len());
    // Where each of Shotwell's items is among those imported.
    let mut item_index = HashMap::with_capacity(library.items.len());
    let mut events_with_items = vec![false; library.events.len()];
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
        let event = source.event_id.and_then(|id| event_index.get(&id).copied());
        if let Some(event) = event {
            events_with_items[event] = true;
        }
        item_index.insert(source.source, items.len());
        let mut item = convert(source, path, options, now_unix, &mut summary);
        item.event = event;
        items.push(item);
    }

    summary.events_without_items = events_with_items.iter().filter(|with| !**with).count() as u32;
    let events = library
        .events
        .into_iter()
        .map(|event| ImportedEvent {
            name: event.name.filter(|name| !name.is_empty()),
            key: event.key.and_then(|key| item_index.get(&key).copied()),
        })
        .collect();
    let tags = library
        .tags
        .into_iter()
        .map(|tag| ImportedTag {
            path: tag_levels(&tag.name)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            members: tag
                .members
                .iter()
                .filter_map(|member| item_index.get(member).copied())
                .collect(),
        })
        .collect();

    summary.added = store.import_library(
        &LibraryImport {
            items,
            events,
            tags,
        },
        &options.library_root,
    )?;
    Ok(summary)
}

/// The levels of the tag Shotwell names `name`. Shotwell names a tag in a
/// tree by its path (`/Places/Paris`): it is the tag "Paris" under the tag
/// "Places". Empty levels are skipped; a name with no level (`/`), or not
/// starting with `/`, is one level, the name itself.
fn tag_levels(name: &str) -> Vec<&str> {
    match name.strip_prefix('/') {
        Some(path) if path.split('/').any(|level| !level.is_empty()) => {
            path.split('/').filter(|level| !level.is_empty()).collect()
        }
        _ => vec![name],
    }
}

/// Whether the photo at `file` is shown in Shotwell in another
/// orientation than its file states: the user rotated it there. Not so
/// when the file cannot be read.
fn rotated_in_shotwell(file: &Path, shown: Orientation) -> bool {
    glister_media::metadata::read_photo_metadata(file)
        .ok()
        .and_then(|metadata| Orientation::from_exif(metadata.orientation.exif_value()))
        .is_some_and(|stated| stated != shown)
}

fn convert(
    source: SourceItem,
    path: RelativePath,
    options: &ImportOptions,
    now_unix: i64,
    summary: &mut ImportSummary,
) -> ImportedItem {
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
    let favourite = favourite || source.rating >= flags::RATING_FOUR;
    let hidden = hidden || source.rating == flags::RATING_REJECTED;
    let with_edits = source
        .transformations
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    let mut edits = None;
    if let Some(text) = source.transformations.as_deref() {
        let converted = edits::convert(text);
        for problem in converted.problems {
            eprintln!(
                "glister: Shotwell photo {}: edits partly left out: {problem}",
                source.source.id
            );
        }
        summary.red_eye_skipped += u32::from(converted.red_eye_skipped);
        edits = (!converted.edits.is_empty()).then(|| converted.edits.to_text());
    }
    let orientation = source
        .orientation
        .and_then(|value| u16::try_from(value).ok())
        .and_then(Orientation::from_exif)
        .unwrap_or_default();
    let rotated = kind == MediaKind::Photo && rotated_in_shotwell(&source.filename, orientation);
    summary.rotated += u32::from(rotated);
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
        orientation,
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
    ImportedItem {
        item,
        // Decided by the caller, which knows the events.
        event: None,
        edits,
        rotated,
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
