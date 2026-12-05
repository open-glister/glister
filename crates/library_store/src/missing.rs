// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing: moved or deleted outside Glister. The
//! store never touches a file. It lists every item's file for the caller
//! to look for ([`LibraryStore::stored_files`]), points items at the
//! paths their originals were found at ([`LibraryStore::relink`]), and
//! removes from the library those the caller finds missing
//! ([`LibraryStore::remove_missing`]).

use std::path::Path;

use glister_domain::{MediaItemId, MediaKind, RelativePath};
use rusqlite::{OptionalExtension, params};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, kind_from_db, path_from_db, path_to_db},
    trash::{DELETE_CHUNK, delete_chunk},
};

/// An item's file, as the library records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFile {
    pub id: MediaItemId,
    pub kind: MediaKind,
    pub path: RelativePath,
    /// Its size in bytes, when it was last read.
    pub size: u64,
    /// Its modification time, in Unix seconds, when it was last read, if
    /// known (`crate::changed`).
    pub modified_unix: Option<i64>,
}

/// The columns [`stored_file`] reads, in its order.
pub(crate) const STORED_FILE_COLUMNS: &str =
    "id, kind, relative_path, file_size, file_modified_unix";

/// The [`StoredFile`] of a row of [`STORED_FILE_COLUMNS`].
pub(crate) fn stored_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredFile> {
    Ok(StoredFile {
        id: id_from_db(row, 0, MediaItemId::new)?,
        kind: kind_from_db(row, 1)?,
        path: path_from_db(row, 2)?,
        size: u64::try_from(row.get::<_, i64>(3)?).unwrap_or_default(),
        modified_unix: row.get(4)?,
    })
}

impl LibraryStore {
    /// Every item's file, those in the Trash included, in no order.
    pub fn stored_files(&self) -> StoreResult<Vec<StoredFile>> {
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT {STORED_FILE_COLUMNS} FROM media_items"))?;
        let files = statement
            .query_map([], stored_file)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Points each item of `moves` at its new path, relative to the
    /// library root, in one transaction, and forgets its perceptual
    /// signature. A path another item holds is left to it: that move is
    /// not made. Returns the items moved.
    pub fn relink(
        &mut self,
        moves: &[(MediaItemId, RelativePath)],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let mut moved = Vec::with_capacity(moves.len());
        {
            let mut statement = transaction.prepare_cached(
                "UPDATE OR IGNORE media_items SET relative_path = ?2 WHERE id = ?1 RETURNING id",
            )?;
            for (item, path) in moves {
                let changed = statement
                    .query_row(params![item.get(), path_to_db(path)], |row| {
                        id_from_db(row, 0, MediaItemId::new)
                    })
                    .optional()?;
                moved.extend(changed);
            }
        }
        // Another file: Duplicates signs it again, tag suggestions look at
        // it again.
        let moved_ids = crate::items::id_array(&moved);
        transaction.execute(
            "DELETE FROM picture_signatures WHERE item_id IN rarray(?1)",
            [&moved_ids],
        )?;
        transaction.execute(
            "DELETE FROM photo_themes WHERE item_id IN rarray(?1)",
            [&moved_ids],
        )?;
        transaction.commit()?;
        Ok(moved)
    }

    /// Removes from the library those of `items` whose file `is_missing`
    /// says is missing, given its path relative to the library root, as
    /// stored; the others stay. Their faces, album and tag memberships
    /// go with them. Works in chunks, as emptying the Trash does, each
    /// file looked for in the transaction that removes its item. Returns
    /// the items removed.
    pub fn remove_missing(
        &mut self,
        items: &[MediaItemId],
        mut is_missing: impl FnMut(&Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let mut removed = Vec::new();
        for chunk in items.chunks(DELETE_CHUNK) {
            let transaction = self.connection.transaction()?;
            removed.extend(delete_chunk(
                &transaction,
                "SELECT id, relative_path FROM media_items WHERE id IN rarray(?1)",
                chunk,
                |_, path| is_missing(path),
            )?);
            transaction.commit()?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests;
