// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Albums: collections the user makes by hand, and smart albums, which
//! save a search. They live in the database only; deleting one never
//! deletes its items.
//!
//! A smart album stores its query, not its items: what it holds is what
//! [`LibraryStore::search`] finds each time it is read, so it follows the
//! library. Items are never added to it by hand.
//!
//! Each change is one call over a set of items, in one transaction, and
//! returns the items it changed, so that it can be undone exactly. A
//! deleted album comes back with its id, name, query, folder and items
//! ([`LibraryStore::restore_album`]).
//!
//! The sidebar shows albums in folders. A folder is the name its albums
//! share (`albums.folder`), nothing more: it holds no item, it is there
//! while an album names it and gone with the last one, and albums given
//! the name of a folder there already join it
//! ([`LibraryStore::place_albums`]).

use glister_domain::{Album, AlbumId, MediaItemId};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{LibraryStore, StoreError, StoreResult, codec::id_from_db, items::id_array};

/// An album as the sidebar lists it, with the number of the items it
/// holds by hand not in the Trash: none for a smart album, whose items are
/// counted only once searched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub name: String,
    /// The search a smart album saves; `None` for an album made by hand.
    pub query: Option<String>,
    /// The folder it is in; `None` at the top.
    pub folder: Option<String>,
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
/// library, and all of them for a smart album. Returns those added.
fn add_items(
    transaction: &Transaction<'_>,
    album: AlbumId,
    items: &[MediaItemId],
) -> StoreResult<Vec<MediaItemId>> {
    let mut statement = transaction.prepare_cached(
        "INSERT INTO album_items (album_id, item_id) \
         SELECT ?1, id FROM media_items WHERE id IN rarray(?2) \
           AND (SELECT search_query FROM albums WHERE id = ?1) IS NULL \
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
    /// A new album holding `items`, in one transaction; a smart album
    /// takes none. Its id is never used again once it is deleted.
    pub fn create_album(&mut self, album: &Album, items: &[MediaItemId]) -> StoreResult<AlbumId> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO albums (name, search_query) VALUES (?1, ?2)",
            params![album.name, album.query],
        )?;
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
    /// it held, those in the Trash included, in no particular order: none
    /// for a smart album.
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

    /// Brings back the deleted album `id`, named and saving the query of
    /// `album`, in `folder`, holding those of `items` still in the
    /// library, in one transaction: what undoes its deletion. Ids are
    /// never reused, so `id` is free unless the album was restored
    /// already, which fails. Returns the items it holds.
    pub fn restore_album(
        &mut self,
        id: AlbumId,
        album: &Album,
        folder: Option<&str>,
        items: &[MediaItemId],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO albums (id, name, search_query, folder) VALUES (?1, ?2, ?3, ?4)",
            params![id.get(), album.name, album.query, folder],
        )?;
        let added = add_items(&transaction, id, items)?;
        transaction.commit()?;
        Ok(added)
    }

    /// Puts each album in the folder beside it, or at the top with `None`,
    /// in one transaction: what moves albums in the sidebar, and what
    /// undoes it. A folder no album names any more is gone.
    pub fn place_albums(&mut self, places: &[(AlbumId, Option<String>)]) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        for (album, folder) in places {
            let changed = transaction.execute(
                "UPDATE albums SET folder = ?2 WHERE id = ?1",
                params![album.get(), folder],
            )?;
            if changed == 0 {
                return Err(StoreError::UnknownAlbum(*album));
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Adds `items` to `album`. Returns those that were not in it yet:
    /// none for a smart album.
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

    /// Every album with its query, folder and item count, as the sidebar
    /// lists them: the folders and the albums at the top by name, each
    /// folder's albums together, by name.
    pub fn albums(&self) -> StoreResult<Vec<AlbumSummary>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT a.id, a.name, a.search_query, a.folder, COUNT(m.id) \
             FROM albums AS a \
             LEFT JOIN album_items AS ai ON ai.album_id = a.id \
             LEFT JOIN media_items AS m ON m.id = ai.item_id AND m.trashed_at_unix IS NULL \
             GROUP BY a.id \
             ORDER BY COALESCE(a.folder, a.name) COLLATE NOCASE, a.folder IS NULL, a.folder, \
                      a.name COLLATE NOCASE, a.id",
        )?;
        let albums = statement
            .query_map([], |row| {
                Ok(AlbumSummary {
                    id: id_from_db(row, 0, AlbumId::new)?,
                    name: row.get(1)?,
                    query: row.get(2)?,
                    folder: row.get(3)?,
                    item_count: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(albums)
    }

    /// The items of `album` not in the Trash: an album's made by hand in
    /// timeline order, newest first; a smart album's, what its search
    /// finds now, in no particular order ([`Self::search`]). Empty for an
    /// album that does not exist.
    pub fn album_items(&self, album: AlbumId) -> StoreResult<Vec<MediaItemId>> {
        let query: Option<String> = self
            .connection
            .query_row(
                "SELECT search_query FROM albums WHERE id = ?1",
                [album.get()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        if let Some(query) = query {
            return self.search(&query);
        }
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
