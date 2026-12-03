// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library root, and the facts read from the files themselves.
//!
//! An item's file-derived columns first hold what the import knew (for a
//! Shotwell import, Shotwell's values). Reading the file then replaces
//! each fact the file records, and marks the item read: from then on a
//! Shotwell import no longer touches them.

use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

use glister_domain::{
    CaptureFacts, CaptureTime, MediaItemId, MediaKind, Orientation, PixelSize, RelativePath,
    UtcOffset,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, kind_from_db, path_from_db},
};

/// An item whose file has not been read yet.
#[derive(Clone, Debug, PartialEq)]
pub struct UnreadFile {
    pub id: MediaItemId,
    pub kind: MediaKind,
    pub path: RelativePath,
}

/// What reading an item's file established. Each `None` is a fact the file
/// does not record, or that could not be read: the stored value is kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileFacts {
    pub file_size: Option<u64>,
    pub mime_type: Option<String>,
    pub captured: Option<CaptureTime>,
    pub pixel_size: Option<PixelSize>,
    /// Kept only for items not from Shotwell, whose orientation holds the
    /// rotations made there.
    pub orientation: Option<Orientation>,
    pub video_duration: Option<Duration>,
    /// The camera, exposure and capture modes, when the file's metadata
    /// was read: they replace the stored ones, which only a file provides.
    /// The location replaces the stored one only when the file has one.
    pub capture: Option<CaptureFacts>,
}

/// The timeline columns of one item, compared before and after an update.
type TimelineColumns = (i64, Option<i64>, Option<i64>, i64, Option<i64>);

impl LibraryStore {
    /// The absolute path the items' relative paths start from, once set.
    pub fn library_root(&self) -> StoreResult<Option<PathBuf>> {
        library_root(&self.connection)
    }

    /// Record the library root once. A different root would reinterpret
    /// every stored relative path.
    pub fn set_library_root(&mut self, root: &Path) -> StoreResult<()> {
        ensure_library_root(&self.connection, root, true)
    }

    /// Every item whose file has not been read yet, newest first, so the
    /// top of the timeline is read first.
    pub fn unread_files(&self) -> StoreResult<Vec<UnreadFile>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, kind, relative_path FROM media_items \
             WHERE file_facts_read = 0 \
             ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC",
        )?;
        let files = statement
            .query_map([], |row| {
                Ok(UnreadFile {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    kind: kind_from_db(row, 1)?,
                    path: path_from_db(row, 2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Store what reading each file established and mark the items read,
    /// in one transaction. Returns whether the timeline changed: an item's
    /// time, shape or duration.
    pub fn record_file_facts(&mut self, facts: &[(MediaItemId, FileFacts)]) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        let mut changed = false;
        {
            let mut timeline_columns = transaction.prepare_cached(
                "SELECT COALESCE(captured_local, imported_at_unix), width, height, orientation, \
                        video_duration_ms \
                 FROM media_items WHERE id = ?1",
            )?;
            let mut update = transaction.prepare_cached(
                "UPDATE media_items SET \
                    file_size = COALESCE(?2, file_size), \
                    mime_type = COALESCE(?3, mime_type), \
                    captured_local = CASE WHEN ?4 IS NULL THEN captured_local ELSE ?4 END, \
                    captured_utc_offset = CASE WHEN ?4 IS NULL THEN captured_utc_offset \
                                               ELSE ?5 END, \
                    width = COALESCE(?6, width), height = COALESCE(?7, height), \
                    orientation = CASE \
                        WHEN EXISTS (SELECT 1 FROM shotwell_items WHERE item_id = ?1) \
                        THEN orientation ELSE COALESCE(?8, orientation) END, \
                    video_duration_ms = COALESCE(?9, video_duration_ms), \
                    camera_make = CASE WHEN ?10 THEN ?11 ELSE camera_make END, \
                    camera_model = CASE WHEN ?10 THEN ?12 ELSE camera_model END, \
                    lens = CASE WHEN ?10 THEN ?13 ELSE lens END, \
                    f_number = CASE WHEN ?10 THEN ?14 ELSE f_number END, \
                    exposure_time_seconds = CASE WHEN ?10 THEN ?15 ELSE exposure_time_seconds END, \
                    iso = CASE WHEN ?10 THEN ?16 ELSE iso END, \
                    focal_length_mm = CASE WHEN ?10 THEN ?17 ELSE focal_length_mm END, \
                    focal_length_35mm = CASE WHEN ?10 THEN ?18 ELSE focal_length_35mm END, \
                    latitude = COALESCE(?19, latitude), longitude = COALESCE(?20, longitude), \
                    capture_modes = CASE WHEN ?10 THEN ?21 ELSE capture_modes END, \
                    file_facts_read = 1 \
                 WHERE id = ?1",
            )?;
            for (id, facts) in facts {
                let read = |statement: &mut rusqlite::CachedStatement<'_>| {
                    statement
                        .query_row([id.get()], |row| {
                            Ok((
                                row.get(0)?,
                                row.get(1)?,
                                row.get(2)?,
                                row.get(3)?,
                                row.get(4)?,
                            ))
                        })
                        .optional()
                };
                let before: Option<TimelineColumns> = read(&mut timeline_columns)?;
                let capture = facts.capture.as_ref();
                let location = capture.and_then(|capture| capture.location);
                update.execute(params![
                    id.get(),
                    facts.file_size.map(|size| size as i64),
                    facts.mime_type,
                    facts.captured.map(|captured| captured.local.seconds()),
                    facts
                        .captured
                        .and_then(|captured| captured.utc_offset)
                        .map(UtcOffset::seconds),
                    facts.pixel_size.map(PixelSize::width),
                    facts.pixel_size.map(PixelSize::height),
                    facts.orientation.map(Orientation::exif),
                    facts
                        .video_duration
                        .map(|duration| duration.as_millis() as i64),
                    capture.is_some(),
                    capture.and_then(|capture| capture.camera_make.as_deref()),
                    capture.and_then(|capture| capture.camera_model.as_deref()),
                    capture.and_then(|capture| capture.lens.as_deref()),
                    capture.and_then(|capture| capture.f_number),
                    capture.and_then(|capture| capture.exposure_time_seconds),
                    capture.and_then(|capture| capture.iso),
                    capture.and_then(|capture| capture.focal_length_mm),
                    capture.and_then(|capture| capture.focal_length_35mm),
                    location.map(|location| location.latitude),
                    location.map(|location| location.longitude),
                    capture.map(|capture| capture.modes.bits()),
                ])?;
                changed |= read(&mut timeline_columns)? != before;
            }
        }
        transaction.commit()?;
        Ok(changed)
    }
}

fn library_root(connection: &Connection) -> StoreResult<Option<PathBuf>> {
    let root: Option<Vec<u8>> = connection
        .query_row("SELECT root FROM library WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(root.map(|bytes| PathBuf::from(OsStr::from_bytes(&bytes))))
}

pub(super) fn ensure_library_root(
    connection: &Connection,
    root: &Path,
    record_if_missing: bool,
) -> StoreResult<()> {
    if !root.is_absolute() {
        return Err(StoreError::LibraryRootNotAbsolute(root.to_owned()));
    }
    match library_root(connection)? {
        Some(recorded) if recorded != root => Err(StoreError::LibraryRootDiffers { recorded }),
        None if record_if_missing => {
            connection.execute(
                "INSERT INTO library (id, root) VALUES (1, ?1)",
                [root.as_os_str().as_bytes()],
            )?;
            Ok(())
        }
        _ => Ok(()),
    }
}
