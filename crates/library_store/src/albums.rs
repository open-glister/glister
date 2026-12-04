// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Albums: collections the user makes by hand. They live in the database
//! only; deleting one never deletes its items.
//!
//! Each change is one call over a set of items, in one transaction, and
//! returns the items it changed, so that it can be undone exactly. A
//! deleted album comes back with its id, name and items
//! ([`LibraryStore::restore_album`]).

use glister_domain::{Album, AlbumId, MediaItemId};
use rusqlite::{Transaction, params};

use crate::{LibraryStore, StoreError, StoreResult, codec::id_from_db, items::id_array};

/// An album as the sidebar lists it, with the number of its items not in
/// the Trash.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub name: String,
    pub item_count: u32,
}

/// Fails with [`StoreError::UnknownAlbum`] unless `album` exists.
fn check_album(transaction: &Transaction<'_>, album: AlbumId) -> StoreResult<()> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM albums WHERE id = ?1)",
        [album.get()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::UnknownAlbum(album))
    }
}

/// Adds `items` to `album`, skipping those already in it or gone from the
/// library. Returns those added.
fn add_items(
    transaction: &Transaction<'_>,
    album: AlbumId,
    items: &[MediaItemId],
) -> StoreResult<Vec<MediaItemId>> {
    let mut statement = transaction.prepare_cached(
        "INSERT INTO album_items (album_id, item_id) \
         SELECT ?1, id FROM media_items WHERE id IN rarray(?2) \
         ON CONFLICT DO NOTHING \
         RETURNING item_id",
    )?;
    let added = statement
        .query_map(params![album.get(), id_array(items)], |row| {
            id_from_db(row, 0, MediaItemId::new)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(added)
}

impl LibraryStore {
    /// A new album holding `items`, in one transaction. Its id is never
    /// used again once it is deleted.
    pub fn create_album(&mut self, album: &Album, items: &[MediaItemId]) -> StoreResult<AlbumId> {
        let transaction = self.connection.transaction()?;
        transaction.execute("INSERT INTO albums (name) VALUES (?1)", [&album.name])?;
        let id = AlbumId::new(transaction.last_insert_rowid()).expect("SQLite rowids are positive");
        add_items(&transaction, id, items)?;
        transaction.commit()?;
        Ok(id)
    }

    pub fn rename_album(&mut self, album: AlbumId, name: &str) -> StoreResult<()> {
        let changed = self.connection.execute(
            "UPDATE albums SET name = ?2 WHERE id = ?1",
            params![album.get(), name],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownAlbum(album));
        }
        Ok(())
    }

    /// Deletes `album`. Its items stay in the library. Returns the items
    /// it held, those in the Trash included, in no particular order.
    pub fn delete_album(&mut self, album: AlbumId) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        check_album(&transaction, album)?;
        let held = {
            let mut statement = transaction
                .prepare_cached("DELETE FROM album_items WHERE album_id = ?1 RETURNING item_id")?;
            statement
                .query_map([album.get()], |row| id_from_db(row, 0, MediaItemId::new))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.execute("DELETE FROM albums WHERE id = ?1", [album.get()])?;
        transaction.commit()?;
        Ok(held)
    }

    /// Brings back the deleted album `id`, named as `album`, holding those
    /// of `items` still in the library, in one transaction: what undoes
    /// its deletion. Ids are never reused, so `id` is free unless the album
    /// was restored already, which fails. Returns the items it holds.
    pub fn restore_album(
        &mut self,
        id: AlbumId,
        album: &Album,
        items: &[MediaItemId],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO albums (id, name) VALUES (?1, ?2)",
            params![id.get(), album.name],
        )?;
        let added = add_items(&transaction, id, items)?;
        transaction.commit()?;
        Ok(added)
    }

    /// Adds `items` to `album`. Returns those that were not in it yet.
    pub fn add_to_album(
        &mut self,
        album: AlbumId,
        items: &[MediaItemId],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        check_album(&transaction, album)?;
        let added = add_items(&transaction, album, items)?;
        transaction.commit()?;
        Ok(added)
    }

    /// Takes `items` out of `album`; they stay in the library. Returns
    /// those that were in it.
    pub fn remove_from_album(
        &mut self,
        album: AlbumId,
        items: &[MediaItemId],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        check_album(&transaction, album)?;
        let removed = {
            let mut statement = transaction.prepare_cached(
                "DELETE FROM album_items WHERE album_id = ?1 AND item_id IN rarray(?2) \
                 RETURNING item_id",
            )?;
            statement
                .query_map(params![album.get(), id_array(items)], |row| {
                    id_from_db(row, 0, MediaItemId::new)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.commit()?;
        Ok(removed)
    }

    /// Every album, by name, with its item count.
    pub fn albums(&self) -> StoreResult<Vec<AlbumSummary>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT a.id, a.name, COUNT(m.id) \
             FROM albums AS a \
             LEFT JOIN album_items AS ai ON ai.album_id = a.id \
             LEFT JOIN media_items AS m ON m.id = ai.item_id AND m.trashed_at_unix IS NULL \
             GROUP BY a.id \
             ORDER BY a.name COLLATE NOCASE, a.id",
        )?;
        let albums = statement
            .query_map([], |row| {
                Ok(AlbumSummary {
                    id: id_from_db(row, 0, AlbumId::new)?,
                    name: row.get(1)?,
                    item_count: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(albums)
    }

    /// The items of `album` not in the Trash, in timeline order: newest
    /// first. Empty for an album that does not exist.
    pub fn album_items(&self, album: AlbumId) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id FROM album_items AS ai \
             JOIN media_items AS m ON m.id = ai.item_id \
             WHERE ai.album_id = ?1 AND m.trashed_at_unix IS NULL \
             ORDER BY COALESCE(m.captured_local, m.imported_at_unix) DESC, m.id DESC",
        )?;
        let items = statement
            .query_map([album.get()], |row| id_from_db(row, 0, MediaItemId::new))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }
}
