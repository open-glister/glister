// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Content hashes, and what a folder import needs from the library: the
//! items a file may duplicate, the names already taken in a folder, and
//! its new items with their hashes.

use std::{collections::HashSet, os::unix::ffi::OsStrExt, rc::Rc};

use glister_domain::{ContentHash, MediaItem, MediaItemId, RelativePath};
use rusqlite::{params, types::Value};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, insert_item, path_from_db},
};

/// An item whose file may be a copy of one being imported: it has the
/// same size.
#[derive(Clone, Debug, PartialEq)]
pub struct SameSizeItem {
    pub id: MediaItemId,
    pub path: RelativePath,
    pub file_size: u64,
    /// `None` until computed.
    pub content_hash: Option<ContentHash>,
}

fn hash_from_db(bytes: Option<Vec<u8>>) -> Option<ContentHash> {
    // The schema keeps every stored hash 32 bytes long.
    bytes.and_then(|bytes| bytes.try_into().ok().map(ContentHash))
}

impl LibraryStore {
    /// Every item, in the Trash or not, whose file is one of `sizes`
    /// bytes long.
    pub fn items_of_sizes(&self, sizes: &[u64]) -> StoreResult<Vec<SameSizeItem>> {
        let sizes: Vec<Value> = sizes.iter().map(|size| Value::from(*size as i64)).collect();
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path, file_size, content_hash FROM media_items \
             WHERE file_size IN rarray(?1)",
        )?;
        let items = statement
            .query_map([Rc::new(sizes)], |row| {
                Ok(SameSizeItem {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    path: path_from_db(row, 1)?,
                    file_size: row.get::<_, i64>(2)? as u64,
                    content_hash: hash_from_db(row.get(3)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Stores the content hash computed for each item.
    pub fn record_content_hashes(
        &mut self,
        hashes: &[(MediaItemId, ContentHash)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut update = transaction
                .prepare_cached("UPDATE media_items SET content_hash = ?2 WHERE id = ?1")?;
            for (id, hash) in hashes {
                update.execute(params![id.get(), hash.0.as_slice()])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The paths of the items whose file lies in `folder` or below it.
    pub fn paths_under(&self, folder: &RelativePath) -> StoreResult<HashSet<RelativePath>> {
        // The paths after "folder/" and before "folder0" ('0' follows '/'):
        // a range of the `relative_path` index.
        let bytes = folder.as_path().as_os_str().as_bytes();
        let first = [bytes, b"/"].concat();
        let last = [bytes, b"0"].concat();
        let mut statement = self.connection.prepare_cached(
            "SELECT relative_path FROM media_items \
             WHERE relative_path > ?1 AND relative_path < ?2",
        )?;
        let paths = statement
            .query_map(params![first, last], |row| path_from_db(row, 0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        Ok(paths)
    }

    /// Inserts `items`, each with the content hash of its file, in one
    /// transaction: all of them, or none if one fails. Returns their ids
    /// in the same order.
    pub fn insert_imported(
        &mut self,
        items: &[(MediaItem, ContentHash)],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let mut ids = Vec::with_capacity(items.len());
        {
            let mut hash = transaction
                .prepare_cached("UPDATE media_items SET content_hash = ?2 WHERE id = ?1")?;
            for (item, content_hash) in items {
                let id = insert_item(&transaction, item)?;
                hash.execute(params![id.get(), content_hash.0.as_slice()])?;
                ids.push(id);
            }
        }
        transaction.commit()?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::{CaptureFacts, MediaKind, Orientation};

    use super::*;

    fn item(path: &str, file_size: u64) -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(path).expect("path"),
            file_size,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 1_800_000_000,
            import_batch: 1_800_000_000,
            pixel_size: None,
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        }
    }

    #[test]
    fn items_of_the_same_size_come_with_their_hash_once_known() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let trashed = MediaItem {
            trashed_at_unix: Some(1_800_000_100),
            ..item("2026/01/02/b.jpg", 20)
        };
        let ids = store
            .insert_items(&[item("2026/01/02/a.jpg", 10), trashed, item("c.jpg", 30)])
            .expect("insert");
        let imported = store
            .insert_imported(&[(item("2026/01/03/d.jpg", 10), ContentHash([4; 32]))])
            .expect("import");
        store
            .record_content_hashes(&[(ids[1], ContentHash([2; 32]))])
            .expect("hashes");

        let mut found = store.items_of_sizes(&[10, 20, 40]).expect("items");
        found.sort_by_key(|item| item.id);

        assert_eq!(
            found
                .iter()
                .map(|item| (item.id, item.file_size, item.content_hash))
                .collect::<Vec<_>>(),
            [
                (ids[0], 10, None),
                (ids[1], 20, Some(ContentHash([2; 32]))),
                (imported[0], 10, Some(ContentHash([4; 32]))),
            ]
        );
        assert_eq!(
            found[0].path,
            RelativePath::new("2026/01/02/a.jpg").expect("path")
        );
    }

    #[test]
    fn the_paths_under_a_folder_leave_its_neighbours_out() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        store
            .insert_items(&[
                item("2026/01/02/a.jpg", 1),
                item("2026/01/02/deeper/b.jpg", 1),
                item("2026/01/020/c.jpg", 1),
                item("2026/01/02.jpg", 1),
                item("2026/01/03/d.jpg", 1),
            ])
            .expect("insert");

        let paths = store
            .paths_under(&RelativePath::new("2026/01/02").expect("folder"))
            .expect("paths");

        let expected: HashSet<RelativePath> = ["2026/01/02/a.jpg", "2026/01/02/deeper/b.jpg"]
            .into_iter()
            .map(|path| RelativePath::new(path).expect("path"))
            .collect();
        assert_eq!(paths, expected);
    }

    #[test]
    fn an_import_that_fails_stores_none_of_its_items() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        store.insert_items(&[item("a.jpg", 1)]).expect("insert");

        let result = store.insert_imported(&[
            (item("b.jpg", 1), ContentHash([1; 32])),
            (item("a.jpg", 1), ContentHash([2; 32])),
        ]);

        assert!(result.is_err());
        assert_eq!(store.items_of_sizes(&[1]).expect("items").len(), 1);
    }
}
