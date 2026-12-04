// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing: moved or deleted outside Glister. The
//! store never touches a file. It lists every item's file for the caller
//! to look for ([`LibraryStore::stored_files`]), and points items at the
//! paths their originals were found at ([`LibraryStore::relink`]).

use glister_domain::{MediaItemId, RelativePath};
use rusqlite::{OptionalExtension, params};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, path_from_db, path_to_db},
};

/// An item's file, as the library records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredFile {
    pub id: MediaItemId,
    pub path: RelativePath,
    /// Its size in bytes, when it was last read.
    pub size: u64,
}

impl LibraryStore {
    /// Every item's file, those in the Trash included, in no order.
    pub fn stored_files(&self) -> StoreResult<Vec<StoredFile>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT id, relative_path, file_size FROM media_items")?;
        let files = statement
            .query_map([], |row| {
                Ok(StoredFile {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    path: path_from_db(row, 1)?,
                    size: u64::try_from(row.get::<_, i64>(2)?).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Points each item of `moves` at its new path, relative to the
    /// library root, in one transaction. A path another item holds is
    /// left to it: that move is not made. Returns the items moved.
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
        transaction.commit()?;
        Ok(moved)
    }
}

#[cfg(test)]
mod tests;
