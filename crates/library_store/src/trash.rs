// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Trash: items the user deleted, out of every view but the Trash's,
//! until it is emptied. Moving to the Trash and restoring only change
//! `trashed_at_unix`, one call over a set of items, and return the items
//! they changed, so that they can be undone exactly.
//!
//! Emptying deletes the files for good. The store never touches a file:
//! the caller deletes each one, and the store then deletes the rows of
//! the items whose file is gone, all in one transaction, so no other
//! connection can restore an item between its file and its row.

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

use glister_domain::{MediaItemId, TRASH_RETENTION_SECONDS};
use rusqlite::{Transaction, params};

use crate::{
    LibraryStore, StoreResult,
    codec::id_from_db,
    items::{TimelineEntry, id_array, timeline_entry},
};

/// The Trash in timeline order, as [`crate::items::TIMELINE_SQL`] orders
/// the timeline.
const TRASH_SQL: &str = "SELECT id, COALESCE(captured_local, imported_at_unix), kind, width, height, \
            orientation, video_duration_ms, favourite, relative_path \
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

/// Deletes for good the items `sql` selects (their id and stored path),
/// within `transaction`: each file through `delete_file`, then the rows of
/// those whose file is gone. Returns those rows' items.
fn delete_selected(
    transaction: &Transaction<'_>,
    sql: &str,
    parameters: impl rusqlite::Params,
    mut delete_file: impl FnMut(MediaItemId, &Path) -> bool,
) -> StoreResult<Vec<MediaItemId>> {
    let selected: Vec<(MediaItemId, Vec<u8>)> = {
        let mut statement = transaction.prepare_cached(sql)?;
        statement
            .query_map(parameters, |row| {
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

    /// Takes `items` out of the Trash. Returns those that were in it.
    pub fn restore_from_trash(&mut self, items: &[MediaItemId]) -> StoreResult<Vec<MediaItemId>> {
        changed_items(
            &self.connection,
            "UPDATE media_items SET trashed_at_unix = NULL \
             WHERE trashed_at_unix IS NOT NULL AND id IN rarray(?1) \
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

    /// Deletes for good those of `items` that are in the Trash. For each,
    /// `delete_file` gets the item and its path relative to the library
    /// root, as stored, and returns whether the file is gone (deleted, or
    /// missing already); the rows of those items are then deleted, in the
    /// same transaction, and the others stay in the Trash. Returns the
    /// items deleted.
    ///
    /// If the transaction fails after some files were deleted, their items
    /// stay in the Trash with their files missing, and the next emptying
    /// removes them.
    pub fn delete_from_trash(
        &mut self,
        items: &[MediaItemId],
        delete_file: impl FnMut(MediaItemId, &Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let deleted = delete_selected(
            &transaction,
            "SELECT id, relative_path FROM media_items \
             WHERE trashed_at_unix IS NOT NULL AND id IN rarray(?1)",
            [id_array(items)],
            delete_file,
        )?;
        transaction.commit()?;
        Ok(deleted)
    }

    /// Empties the Trash of the items trashed
    /// [`TRASH_RETENTION_SECONDS`] or more before `now_unix`, as
    /// [`Self::delete_from_trash`] does. An item trashed after `now_unix`
    /// (the clock was ahead then, or is behind now) counts as trashed at
    /// `now_unix`, and is stored so: its 30 days start again.
    pub fn empty_expired_trash(
        &mut self,
        now_unix: i64,
        delete_file: impl FnMut(MediaItemId, &Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE media_items SET trashed_at_unix = ?1 WHERE trashed_at_unix > ?1",
            [now_unix],
        )?;
        let deleted = delete_selected(
            &transaction,
            "SELECT id, relative_path FROM media_items WHERE trashed_at_unix <= ?1",
            [now_unix.saturating_sub(TRASH_RETENTION_SECONDS)],
            delete_file,
        )?;
        transaction.commit()?;
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests;
