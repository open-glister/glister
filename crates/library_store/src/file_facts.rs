// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library root, and the facts read from the files themselves.
//!
//! An item's file-derived columns first hold what the import knew (for a
//! Shotwell import, Shotwell's values). Reading the file then replaces
//! each fact the file records, and marks the item read: from then on a
//! Shotwell import no longer touches them. The describing facts (capture
//! time, location, title, comment) are compared first: an imported value
//! the file contradicts or lacks is the user's correction, and stays (see
//! [`crate::edits`]).

use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

use glister_domain::{
    CaptureFacts, CaptureTime, MediaItemId, MediaKind, Orientation, PixelSize, RelativePath,
};
use jiff::tz::TimeZone;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    EditedFacts, LibraryStore, SidecarValues, StoreError, StoreResult,
    codec::{
        captured_from_db, described_columns, described_from_row, id_from_db, kind_from_db,
        optional_orientation_from_db, path_from_db, write_described,
    },
    edits::{
        Described, Incoming, reconcile, sidecar_comment, sidecar_orientation, sidecar_time,
        sidecar_title,
    },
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
    /// The file's modification time, in Unix seconds: with its size, what
    /// tells that the file changed since (`crate::changed`).
    pub modified_unix: Option<i64>,
    pub mime_type: Option<String>,
    pub captured: Option<CaptureTime>,
    pub pixel_size: Option<PixelSize>,
    /// Kept for photos from Shotwell, whose orientation holds the rotations
    /// made there, and for photos rotated in Glister; Shotwell does not
    /// rotate videos, so a video's comes from its file.
    pub orientation: Option<Orientation>,
    pub video_duration: Option<Duration>,
    /// The camera, exposure and capture modes, when the file's metadata
    /// was read: they replace the stored ones, which only a file provides.
    /// The location replaces the stored one only when the file has one.
    pub capture: Option<CaptureFacts>,
    pub title: Option<String>,
    pub comment: Option<String>,
    /// The capture time the file's XMP sidecar states, if any.
    pub sidecar_captured: Option<CaptureTime>,
    /// The title the file's XMP sidecar states (`dc:title`), if any.
    pub sidecar_title: Option<String>,
    /// The comment the file's XMP sidecar states (`dc:description`), if
    /// any.
    pub sidecar_comment: Option<String>,
    /// The orientation a photo's XMP sidecar states (`tiff:Orientation`),
    /// if any.
    pub sidecar_orientation: Option<Orientation>,
    /// The edits made in Glister a photo's XMP sidecar states, as
    /// Shotwell's `transformations` text, if any.
    pub sidecar_edits: Option<String>,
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

    /// Records `root` as the library root, in place of the one recorded,
    /// if any: the library's files are now under it, at the same paths
    /// relative to it. The caller checks that they are.
    pub fn change_library_root(&mut self, root: &Path) -> StoreResult<()> {
        if !root.is_absolute() {
            return Err(StoreError::LibraryRootNotAbsolute(root.to_owned()));
        }
        self.connection.execute(
            "INSERT INTO library (id, root) VALUES (1, ?1) \
             ON CONFLICT (id) DO UPDATE SET root = excluded.root",
            [root.as_os_str().as_bytes()],
        )?;
        Ok(())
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
    /// time, shape, duration or edits.
    ///
    /// On an item's first read, an imported capture time, location, title
    /// or comment that the file contradicts or lacks is kept as the user's
    /// edit; a capture time without an offset is compared as a time on a
    /// clock in `zone`, this computer's. An edited value is never replaced.
    /// A capture time, title or comment the file's XMP sidecar states fills
    /// in one the library holds no edit for (see `edits::sidecar_time`), and
    /// an orientation it states that is not the file's is a rotation the
    /// user made: the photo keeps it. On its first read, a photo from
    /// Shotwell whose orientation there is not its file's was rotated
    /// there: it is marked rotated, as by [`LibraryStore::rotate`], so the
    /// rotation is shown, exported and mirrored to the sidecar. The edits
    /// a photo's sidecar states become its own, as made in Glister, unless
    /// it holds some made in Glister already, even reverted or undone.
    pub fn record_file_facts(
        &mut self,
        facts: &[(MediaItemId, FileFacts)],
        zone: &TimeZone,
    ) -> StoreResult<bool> {
        let transaction = self.connection.transaction()?;
        let changed = record_facts(&transaction, facts, zone)?;
        transaction.commit()?;
        Ok(changed)
    }

    /// Which describing facts of `id` the user edited.
    pub fn edited_facts(&self, id: MediaItemId) -> StoreResult<EditedFacts> {
        Ok(self
            .connection
            .query_row(
                "SELECT edited FROM media_items WHERE id = ?1",
                [id.get()],
                |row| row.get(0),
            )
            .optional()?
            .map_or(EditedFacts::empty(), EditedFacts::from_bits))
    }

    /// How many items have each describing fact edited.
    pub fn edit_counts(&self) -> StoreResult<crate::EditCounts> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(SUM(edited & 1 <> 0), 0), COALESCE(SUM(edited & 2 <> 0), 0), \
                    COALESCE(SUM(edited & 4 <> 0), 0), COALESCE(SUM(edited & 8 <> 0), 0) \
             FROM media_items",
            [],
            |row| {
                Ok(crate::EditCounts {
                    capture_time: row.get(0)?,
                    location: row.get(1)?,
                    title: row.get(2)?,
                    comment: row.get(3)?,
                })
            },
        )?)
    }
}

/// [`LibraryStore::record_file_facts`], in `transaction`.
pub(crate) fn record_facts(
    transaction: &Transaction<'_>,
    facts: &[(MediaItemId, FileFacts)],
    zone: &TimeZone,
) -> StoreResult<bool> {
    let mut changed = false;
    {
        let mut timeline_columns = transaction.prepare_cached(
            "SELECT COALESCE(captured_local, imported_at_unix), width, height, orientation, \
                    video_duration_ms \
             FROM media_items WHERE id = ?1",
        )?;
        let mut stored = transaction.prepare_cached(concat!(
            "SELECT file_facts_read, ",
            described_columns!(),
            ", sidecar_captured_local, sidecar_captured_utc_offset, \
                sidecar_title, sidecar_comment, sidecar_orientation \
             FROM media_items WHERE id = ?1"
        ))?;
        let mut update = transaction.prepare_cached(
            "UPDATE media_items SET \
                file_size = COALESCE(?2, file_size), \
                mime_type = COALESCE(?3, mime_type), \
                width = COALESCE(?4, width), height = COALESCE(?5, height), \
                orientation = CASE \
                    WHEN kind = 0 \
                     AND (edited & ?19 <> 0 \
                          OR EXISTS (SELECT 1 FROM shotwell_items WHERE item_id = ?1)) \
                    THEN orientation ELSE COALESCE(?6, orientation) END, \
                video_duration_ms = COALESCE(?7, video_duration_ms), \
                camera_make = CASE WHEN ?8 THEN ?9 ELSE camera_make END, \
                camera_model = CASE WHEN ?8 THEN ?10 ELSE camera_model END, \
                lens = CASE WHEN ?8 THEN ?11 ELSE lens END, \
                f_number = CASE WHEN ?8 THEN ?12 ELSE f_number END, \
                exposure_time_seconds = CASE WHEN ?8 THEN ?13 ELSE exposure_time_seconds END, \
                iso = CASE WHEN ?8 THEN ?14 ELSE iso END, \
                focal_length_mm = CASE WHEN ?8 THEN ?15 ELSE focal_length_mm END, \
                focal_length_35mm = CASE WHEN ?8 THEN ?16 ELSE focal_length_35mm END, \
                capture_modes = CASE WHEN ?8 THEN ?17 ELSE capture_modes END, \
                file_modified_unix = COALESCE(?18, file_modified_unix), \
                file_facts_read = 1 \
             WHERE id = ?1",
        )?;
        let mut record_sidecar = transaction.prepare_cached(
            "UPDATE media_items \
             SET sidecar_captured_local = ?2, sidecar_captured_utc_offset = ?3 \
             WHERE id = ?1",
        )?;
        // The sidecar holds them already: no write is due.
        let mut take_edits = transaction.prepare_cached(
            "INSERT INTO photo_edits (item_id, transformations, sidecar_transformations) \
             SELECT id, ?2, ?2 FROM media_items WHERE id = ?1 AND kind = 0 \
             ON CONFLICT (item_id) DO NOTHING",
        )?;
        let mut take_orientation = transaction.prepare_cached(
            "UPDATE media_items SET orientation = ?2, sidecar_orientation = ?2 WHERE id = ?1",
        )?;
        // A Shotwell photo whose orientation there is not its file's was
        // rotated in Shotwell: a rotation like one made in Glister.
        let mut rotated_in_shotwell = transaction.prepare_cached(
            "UPDATE media_items SET edited = edited | ?3, sidecar_mirror = 1 \
             WHERE id = ?1 AND kind = 0 AND edited & ?3 = 0 AND orientation <> ?2 \
               AND EXISTS (SELECT 1 FROM shotwell_items \
                           WHERE item_id = ?1 AND shotwell_kind = 0)",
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
            let Some((already_read, described, edited, written)) = stored
                .query_row([id.get()], |row| {
                    let (described, edited) = described_from_row(row, 1)?;
                    // What Glister last wrote to the sidecar.
                    let written = SidecarValues {
                        captured: captured_from_db(row, 8)?,
                        title: row.get(10)?,
                        comment: row.get(11)?,
                        orientation: optional_orientation_from_db(row, 12)?,
                        // Not a fact of the file.
                        transformations: None,
                    };
                    Ok((row.get::<_, bool>(0)?, described, edited, written))
                })
                .optional()?
            else {
                // Deleted meanwhile.
                continue;
            };
            let capture = facts.capture.as_ref();
            let from_file = Described {
                captured: facts.captured,
                location: capture.and_then(|capture| capture.location),
                title: facts.title.clone(),
                comment: facts.comment.clone(),
            };
            let source = if already_read {
                Incoming::Reread
            } else {
                Incoming::FirstRead
            };
            let from_sidecar = sidecar_time(
                edited,
                facts.captured,
                facts.sidecar_captured,
                written.captured,
            );
            let (mut described, mut edited) = reconcile(described, edited, from_file, source, zone);
            // After the file's, so that a title or comment kept as an edit,
            // the user's or Shotwell's, wins over the sidecar's. Not
            // recorded as written: unless the user changes the item,
            // nothing is mirrored for it, and its sidecar keeps them as
            // they are.
            let title_from_sidecar = sidecar_title(
                edited,
                facts.title.as_deref(),
                facts.sidecar_title.clone(),
                written.title.as_deref(),
            );
            let comment_from_sidecar = sidecar_comment(
                edited,
                facts.comment.as_deref(),
                facts.sidecar_comment.clone(),
                written.comment.as_deref(),
            );
            if let Some(title) = title_from_sidecar {
                described.title = Some(title);
                edited = edited.union(EditedFacts::TITLE);
            }
            if let Some(comment) = comment_from_sidecar {
                described.comment = Some(comment);
                edited = edited.union(EditedFacts::COMMENT);
            }
            // A rotation the sidecar holds and the library does not: the
            // sidecar holds it already, so no write is due.
            let orientation_from_sidecar = facts.orientation.and_then(|file| {
                sidecar_orientation(
                    edited,
                    Some(file),
                    facts.sidecar_orientation,
                    written.orientation,
                )
            });
            if orientation_from_sidecar.is_some() {
                edited = edited.union(EditedFacts::ORIENTATION);
            }
            if let Some(time) = from_sidecar {
                described.captured = Some(time);
                edited = edited
                    .union(EditedFacts::CAPTURE_TIME)
                    .union(EditedFacts::CAPTURE_TIME_IN_GLISTER);
                // The sidecar holds it already: no write is due.
                record_sidecar.execute(params![
                    id.get(),
                    time.local.seconds(),
                    time.utc_offset.map(|offset| offset.seconds()),
                ])?;
            }
            write_described(transaction, *id, &described, edited)?;
            update.execute(params![
                id.get(),
                facts.file_size.map(|size| size as i64),
                facts.mime_type,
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
                capture.map(|capture| capture.modes.bits()),
                facts.modified_unix,
                EditedFacts::ORIENTATION.bits(),
            ])?;
            if let Some(orientation) = orientation_from_sidecar {
                take_orientation.execute(params![id.get(), orientation.exif()])?;
            }
            // Shown edited from now on: as a change to the timeline, its
            // pictures are loaded again.
            if let Some(edits) = &facts.sidecar_edits {
                changed |= take_edits.execute(params![id.get(), edits])? > 0;
            }
            if let Some(file) = facts.orientation.filter(|_| !already_read) {
                // Shown turned from now on: a change to the timeline too.
                changed |= rotated_in_shotwell.execute(params![
                    id.get(),
                    file.exif(),
                    EditedFacts::ORIENTATION.bits(),
                ])? > 0;
            }
            changed |= read(&mut timeline_columns)? != before;
        }
    }
    Ok(changed)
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
