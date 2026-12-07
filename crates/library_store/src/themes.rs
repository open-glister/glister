// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What each photo shows, for tag suggestions: one theme vector per photo
//! (`glister_faces::theme`), by the model that made it. Machine state:
//! forgotten when the file changes ([`crate::replace::forget_looks`]) and
//! made again when the model does.

use rusqlite::params;

use crate::{
    LibraryStore, StoreResult, UnreadFile,
    codec::{id_from_db, kind_from_db, path_from_db},
};
use glister_domain::MediaItemId;

/// Values in a theme vector.
pub const THEME_VALUES: usize = 384;

impl LibraryStore {
    /// Whether the user turned tag suggestions on. Off in a new library.
    pub fn tag_suggestions_enabled(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .query_row("SELECT tag_suggestions FROM preferences", [], |row| {
                row.get(0)
            })?)
    }

    /// Turning them off keeps what was described.
    pub fn set_tag_suggestions_enabled(&mut self, on: bool) -> StoreResult<()> {
        self.connection
            .execute("UPDATE preferences SET tag_suggestions = ?1", [on])?;
        Ok(())
    }

    /// The photos out of the Trash without a theme by `embedder`: the
    /// tagged ones first, the examples every tag's suggestions start from,
    /// then newest first, so the top of the timeline comes first.
    pub fn photos_without_theme(&self, embedder: &str) -> StoreResult<Vec<UnreadFile>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, kind, relative_path FROM media_items AS m \
             WHERE kind = 0 AND trashed_at_unix IS NULL \
               AND NOT EXISTS (SELECT 1 FROM photo_themes \
                               WHERE item_id = m.id AND embedder = ?1) \
             ORDER BY EXISTS (SELECT 1 FROM item_tags WHERE item_id = m.id) DESC, \
                      COALESCE(captured_local, imported_at_unix) DESC, id DESC",
        )?;
        let files = statement
            .query_map([embedder], |row| {
                Ok(UnreadFile {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    kind: kind_from_db(row, 1)?,
                    path: path_from_db(row, 2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files)
    }

    /// Stores each photo's theme by `embedder`, `None` for one that cannot
    /// be decoded, replacing any stored. An item deleted meanwhile is
    /// skipped.
    pub fn record_themes(
        &mut self,
        embedder: &str,
        themes: &[(MediaItemId, Option<Vec<f32>>)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO photo_themes (item_id, embedder, vector) \
                 SELECT id, ?2, ?3 FROM media_items WHERE id = ?1 \
                 ON CONFLICT (item_id) DO UPDATE \
                 SET embedder = excluded.embedder, vector = excluded.vector",
            )?;
            for (id, vector) in themes {
                let bytes: Option<Vec<u8>> = vector
                    .as_ref()
                    .filter(|vector| vector.len() == THEME_VALUES)
                    .map(|vector| {
                        vector
                            .iter()
                            .flat_map(|value| value.to_le_bytes())
                            .collect()
                    });
                insert.execute(params![id.get(), embedder, bytes])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The theme vectors by `embedder` of the photos out of the Trash.
    pub fn theme_vectors(&self, embedder: &str) -> StoreResult<Vec<(MediaItemId, Vec<f32>)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT t.item_id, t.vector FROM photo_themes AS t \
             JOIN media_items AS m ON m.id = t.item_id \
             WHERE t.embedder = ?1 AND t.vector IS NOT NULL AND m.trashed_at_unix IS NULL",
        )?;
        let vectors = statement
            .query_map([embedder], |row| {
                let bytes: Vec<u8> = row.get(1)?;
                let vector = bytes
                    .chunks_exact(4)
                    .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                    .collect();
                Ok((id_from_db(row, 0, MediaItemId::new)?, vector))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(vectors)
    }
}

#[cfg(test)]
mod tests {
    use glister_domain::{
        CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath,
    };

    use super::*;

    fn photo(name: &str) -> MediaItem {
        MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(format!("{name}.jpg")).expect("path"),
            file_size: 1,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 0,
            import_batch: 0,
            pixel_size: PixelSize::new(10, 10),
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        }
    }

    #[test]
    fn each_photo_is_described_once_per_model() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[photo("a"), photo("b"), photo("c")])
            .expect("insert");
        let pending = |store: &LibraryStore, model| {
            store
                .photos_without_theme(model)
                .expect("list")
                .iter()
                .map(|file| file.id)
                .collect::<Vec<_>>()
        };
        // Newest first, but tagged photos before any other.
        assert_eq!(pending(&store, "one"), [ids[2], ids[1], ids[0]]);
        let trip = glister_domain::Tag {
            name: "Trip".to_owned(),
            parent: None,
        };
        store.create_tag(&trip, &[ids[0]]).expect("tag");
        assert_eq!(pending(&store, "one"), [ids[0], ids[2], ids[1]]);
        let vector = vec![0.5; THEME_VALUES];
        store
            .record_themes("one", &[(ids[0], Some(vector.clone())), (ids[1], None)])
            .expect("record");
        assert_eq!(pending(&store, "one"), [ids[2]]);
        // Undecodable photos have no vector to compare.
        assert_eq!(store.theme_vectors("one"), Ok(vec![(ids[0], vector)]));
        // Another model describes every photo again.
        assert_eq!(pending(&store, "two").len(), 3);
        assert_eq!(store.theme_vectors("two"), Ok(Vec::new()));
    }
}
