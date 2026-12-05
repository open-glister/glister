// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Trash: items the user deleted, out of every view but the Trash's,
//! until it is emptied. Moving to the Trash and restoring only change
//! `trashed_at_unix`, one call over a set of items, and return the items
//! they changed, so that they can be undone exactly.
//!
//! Emptying deletes the files for good. The store never touches a file:
//! the caller deletes each one, and the store then deletes the rows of
//! the items whose file is gone. It works in chunks of [`DELETE_CHUNK`]
//! items, one transaction each, so no other connection can restore an
//! item between its file and its row, and none waits on the write lock
//! for longer than a chunk takes.

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

use glister_domain::{MediaItemId, TRASH_RETENTION_SECONDS};
use rusqlite::{Transaction, params};

use crate::{
    LibraryStore, StoreResult,
    codec::id_from_db,
    items::{TimelineEntry, id_array, timeline_entry},
};

/// How many items one transaction deletes for good: emptying holds the
/// write lock while it deletes their files, so other writers (the face
/// scanner, People, an import) wait at most that long.
pub(crate) const DELETE_CHUNK: usize = 256;

/// The Trash in timeline order, as [`crate::items::TIMELINE_SQL`] orders
/// the timeline.
const TRASH_SQL: &str = "SELECT id, COALESCE(captured_local, imported_at_unix), kind, width, height, \
            orientation, video_duration_ms, favourite, relative_path, \
            captured_local IS NOT NULL, import_batch, hidden \
     FROM media_items \
     WHERE trashed_at_unix IS NOT NULL \
     ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC";

/// Runs `sql`, one statement over a set of items whose `RETURNING` lists
/// those it changed, and returns them.
fn changed_items(
    connection: &rusqlite::Connection,
    sql: &str,
    parameters: impl rusqlite::Params,
) -> StoreResult<Vec<MediaItemId>> {
    let mut statement = connection.prepare_cached(sql)?;
    let changed = statement
        .query_map(parameters, |row| id_from_db(row, 0, MediaItemId::new))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(changed)
}

/// Deletes the rows of those of `items` that `select` lists, within
/// `transaction`, once `delete_file` says each one's file is gone (it
/// deleted it, or found it missing). `select` takes the items as `?1`
/// and lists their `id, relative_path`. Returns those rows' items.
pub(crate) fn delete_chunk(
    transaction: &Transaction<'_>,
    select: &str,
    items: &[MediaItemId],
    mut delete_file: impl FnMut(MediaItemId, &Path) -> bool,
) -> StoreResult<Vec<MediaItemId>> {
    let selected: Vec<(MediaItemId, Vec<u8>)> = {
        let mut statement = transaction.prepare_cached(select)?;
        statement
            .query_map([id_array(items)], |row| {
                Ok((id_from_db(row, 0, MediaItemId::new)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?
    };
    // The path as stored, unchecked: the caller refuses one that is not a
    // plain relative path, rather than failing the whole call.
    let deleted: Vec<MediaItemId> = selected
        .iter()
        .filter(|(id, path)| delete_file(*id, Path::new(OsStr::from_bytes(path))))
        .map(|(id, _)| *id)
        .collect();
    // Faces, album and tag memberships and scans go with the rows; events
    // and Shotwell's import records forget them.
    transaction.execute(
        "DELETE FROM media_items WHERE id IN rarray(?1)",
        [id_array(&deleted)],
    )?;
    Ok(deleted)
}

impl LibraryStore {
    /// Moves `items` to the Trash, as of `now_unix`. Returns those that
    /// were not in it yet.
    pub fn move_to_trash(
        &mut self,
        items: &[MediaItemId],
        now_unix: i64,
    ) -> StoreResult<Vec<MediaItemId>> {
        changed_items(
            &self.connection,
            "UPDATE media_items SET trashed_at_unix = ?1 \
             WHERE trashed_at_unix IS NULL AND id IN rarray(?2) \
             RETURNING id",
            params![now_unix, id_array(items)],
        )
    }

    /// Takes `items` out of the Trash. Returns those that were in it. A
    /// file a replacement took the place of stays: it comes back only as
    /// its item's file ([`Self::put_back`]).
    pub fn restore_from_trash(&mut self, items: &[MediaItemId]) -> StoreResult<Vec<MediaItemId>> {
        changed_items(
            &self.connection,
            "UPDATE media_items SET trashed_at_unix = NULL \
             WHERE trashed_at_unix IS NOT NULL AND id IN rarray(?1) \
               AND id NOT IN (SELECT file_id FROM replaced_files) \
             RETURNING id",
            [id_array(items)],
        )
    }

    /// The items in the Trash, in timeline order: newest first.
    pub fn trash(&self) -> StoreResult<Vec<TimelineEntry>> {
        let mut statement = self.connection.prepare_cached(TRASH_SQL)?;
        let entries = statement
            .query_map([], timeline_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(entries)
    }

    /// The bytes the files in the Trash take: what emptying it frees.
    pub fn trash_size(&self) -> StoreResult<u64> {
        let bytes: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(file_size), 0) FROM media_items \
             WHERE trashed_at_unix IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(bytes).unwrap_or_default())
    }

    /// Deletes for good those of `items` that are in the Trash. For each,
    /// `delete_file` gets the item and its path relative to the library
    /// root, as stored, and returns whether the file is gone (deleted, or
    /// missing already); the rows of those items are then deleted, in the
    /// same transaction as their chunk's files, and the others stay in the
    /// Trash. Returns the items deleted.
    ///
    /// If a transaction fails after some of its files were deleted, their
    /// items stay in the Trash with their files missing, and the next
    /// emptying removes them; earlier chunks stay deleted.
    pub fn delete_from_trash(
        &mut self,
        items: &[MediaItemId],
        mut delete_file: impl FnMut(MediaItemId, &Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let mut deleted = Vec::new();
        for chunk in items.chunks(DELETE_CHUNK) {
            let transaction = self.connection.transaction()?;
            deleted.extend(delete_chunk(
                &transaction,
                "SELECT id, relative_path FROM media_items \
                 WHERE trashed_at_unix IS NOT NULL AND id IN rarray(?1)",
                chunk,
                &mut delete_file,
            )?);
            transaction.commit()?;
        }
        Ok(deleted)
    }

    /// Empties the Trash of the items trashed
    /// [`TRASH_RETENTION_SECONDS`] or more before `now_unix`, by their
    /// stored date, as [`Self::delete_from_trash`] does. An item trashed
    /// after `now_unix` (the clock was ahead then, or is behind now) is not
    /// due: it counts as just trashed. Its date is not changed, so a clock
    /// set back for a while never brings anything's turn forward.
    pub fn empty_expired_trash(
        &mut self,
        now_unix: i64,
        delete_file: impl FnMut(MediaItemId, &Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let due = {
            let mut statement = self
                .connection
                .prepare_cached("SELECT id FROM media_items WHERE trashed_at_unix <= ?1")?;
            statement
                .query_map([now_unix.saturating_sub(TRASH_RETENTION_SECONDS)], |row| {
                    id_from_db(row, 0, MediaItemId::new)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        self.delete_from_trash(&due, delete_file)
    }
}

#[cfg(test)]
mod tests;
