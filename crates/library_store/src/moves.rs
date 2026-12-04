// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Keeping the library organised: the setting, the items it files, and
//! the journal of the moves that file them. The store never touches a
//! file: the caller moves each one, journaling the move here first
//! ([`LibraryStore::journal_moves`]), then points its item at the name it
//! ends at ([`LibraryStore::point_moved`]) and forgets the move once the
//! other name is gone ([`LibraryStore::forget_moves`]).

use glister_domain::{LocalDateTime, MediaItemId, RelativePath};
use rusqlite::{OptionalExtension, params};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, path_from_db, path_to_db},
    items::id_array,
};

/// What identifies a file on its disk: the same pair at two names means
/// one file with two names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
}

/// One item's file going from one path to another, relative to the
/// library root, with its XMP sidecar if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMove {
    pub item: MediaItemId,
    pub from: RelativePath,
    pub to: RelativePath,
    pub file: FileIdentity,
    /// Its sidecar's identity, if the file had one when the move began.
    pub sidecar: Option<FileIdentity>,
}

/// An item out of the Trash, as organising files it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedItem {
    pub id: MediaItemId,
    pub path: RelativePath,
    /// Its capture time on the wall clock, which names its folder.
    pub captured: Option<LocalDateTime>,
}

fn placed_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlacedItem> {
    Ok(PlacedItem {
        id: id_from_db(row, 0, MediaItemId::new)?,
        path: path_from_db(row, 1)?,
        captured: row
            .get::<_, Option<i64>>(2)?
            .map(LocalDateTime::from_seconds),
    })
}

/// An identity as SQLite holds it: its bits in a signed integer.
fn identity_to_db(identity: FileIdentity) -> (i64, i64) {
    (identity.device as i64, identity.inode as i64)
}

impl LibraryStore {
    /// Whether Glister keeps the library organised in Year/Month/Day
    /// folders, moving files. Off in a new library: Glister never moves
    /// or renames a file.
    pub fn keep_organised(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT keep_organised FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    pub fn set_keep_organised(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET keep_organised = ?1", [on])?;
        Ok(())
    }

    /// Every item out of the Trash, in no order.
    pub fn placed_items(&self) -> StoreResult<Vec<PlacedItem>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path, captured_local FROM media_items \
             WHERE trashed_at_unix IS NULL",
        )?;
        let items = statement
            .query_map([], placed_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Those of `ids` that exist and are out of the Trash, in no order.
    pub fn placed_items_of(&self, ids: &[MediaItemId]) -> StoreResult<Vec<PlacedItem>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path, captured_local FROM media_items \
             WHERE id IN rarray(?1) AND trashed_at_unix IS NULL",
        )?;
        let items = statement
            .query_map([id_array(ids)], placed_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Records `moves` before any of them touches a file, in one
    /// transaction that a power cut cannot take back: it is synced to the
    /// disk before this returns. An item may have one move under way.
    pub fn journal_moves(&mut self, moves: &[FileMove]) -> StoreResult<()> {
        // With WAL, `synchronous = FULL` syncs the log at each commit;
        // the connection's usual NORMAL syncs it only at checkpoints.
        self.connection.pragma_update(None, "synchronous", "FULL")?;
        let journaled = (|| {
            let transaction = self.connection.transaction()?;
            {
                let mut insert = transaction.prepare_cached(
                    "INSERT INTO file_moves (item_id, from_path, to_path, device, inode, \
                        sidecar_device, sidecar_inode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?;
                for file_move in moves {
                    let (device, inode) = identity_to_db(file_move.file);
                    let sidecar = file_move.sidecar.map(identity_to_db);
                    insert.execute(params![
                        file_move.item.get(),
                        path_to_db(&file_move.from),
                        path_to_db(&file_move.to),
                        device,
                        inode,
                        sidecar.map(|(device, _)| device),
                        sidecar.map(|(_, inode)| inode),
                    ])?;
                }
            }
            transaction.commit()
        })();
        self.connection
            .pragma_update(None, "synchronous", "NORMAL")?;
        Ok(journaled?)
    }

    /// The moves journaled and not yet forgotten: those a crash or a
    /// stop interrupted, once no move is running.
    pub fn journaled_moves(&self) -> StoreResult<Vec<FileMove>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT item_id, from_path, to_path, device, inode, sidecar_device, sidecar_inode \
             FROM file_moves ORDER BY item_id",
        )?;
        let moves = statement
            .query_map([], |row| {
                let identity = |device: i64, inode: i64| FileIdentity {
                    device: device as u64,
                    inode: inode as u64,
                };
                let sidecar: Option<(i64, i64)> = row
                    .get::<_, Option<i64>>(5)?
                    .zip(row.get::<_, Option<i64>>(6)?);
                Ok(FileMove {
                    item: id_from_db(row, 0, MediaItemId::new)?,
                    from: path_from_db(row, 1)?,
                    to: path_from_db(row, 2)?,
                    file: identity(row.get(3)?, row.get(4)?),
                    sidecar: sidecar.map(|(device, inode)| identity(device, inode)),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(moves)
    }

    /// Points each item of `moves` at the first of its two paths, if it
    /// points at one of them, in one transaction: the path its file ends
    /// at, the other being where the file was or was going. An item that
    /// points elsewhere, is gone, or whose path another item holds, is
    /// left as it is. Returns the items that point at their path now.
    pub fn point_moved(
        &mut self,
        moves: &[(MediaItemId, RelativePath, RelativePath)],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let mut pointed = Vec::with_capacity(moves.len());
        {
            let mut update = transaction.prepare_cached(
                "UPDATE OR IGNORE media_items SET relative_path = ?2 \
                 WHERE id = ?1 AND relative_path IN (?2, ?3) RETURNING id",
            )?;
            for (item, at, other) in moves {
                let changed = update
                    .query_row(
                        params![item.get(), path_to_db(at), path_to_db(other)],
                        |row| id_from_db(row, 0, MediaItemId::new),
                    )
                    .optional()?;
                pointed.extend(changed);
            }
        }
        transaction.commit()?;
        Ok(pointed)
    }

    /// Forgets the moves of `items`, settled.
    pub fn forget_moves(&mut self, items: &[MediaItemId]) -> StoreResult<()> {
        self.connection.execute(
            "DELETE FROM file_moves WHERE item_id IN rarray(?1)",
            [id_array(items)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
