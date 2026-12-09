// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What each item shows, for tag suggestions: its theme vectors
//! (`glister_faces::theme`), one for a photo, one for each frame looked at
//! in a video, by the model that made them. Machine state: forgotten when
//! the file changes ([`crate::replace::forget_looks`]) and made again when
//! the model does.
//!
//! A vector is stored as one signed byte per value, scaled so that its
//! largest is 127 or -127: only its direction counts, a quarter of the
//! space of 32-bit floats keeps it, and two vectors are compared as they
//! are stored. Measured on a real library
//! (counts only): the similarity of two photos moves by 0.0004 on average
//! and 0.003 at worst, and the 200 photos offered for a tag are 99.8 %
//! the same.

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

    /// The photos and videos out of the Trash without a theme by
    /// `embedder`: the tagged ones first, the examples every tag's
    /// suggestions start from, then newest first, so the top of the
    /// timeline comes first.
    pub fn items_without_theme(&self, embedder: &str) -> StoreResult<Vec<UnreadFile>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, kind, relative_path FROM media_items AS m \
             WHERE trashed_at_unix IS NULL \
               AND NOT EXISTS (SELECT 1 FROM item_themes \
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

    /// Stores each item's theme vectors by `embedder` (one for a photo,
    /// one for each frame of a video), none for an item that cannot be
    /// decoded, replacing any stored. An item deleted meanwhile is skipped.
    pub fn record_themes(
        &mut self,
        embedder: &str,
        themes: &[(MediaItemId, Vec<Vec<f32>>)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO item_themes (item_id, embedder, vectors) \
                 SELECT id, ?2, ?3 FROM media_items WHERE id = ?1 \
                 ON CONFLICT (item_id) DO UPDATE \
                 SET embedder = excluded.embedder, vectors = excluded.vectors",
            )?;
            for (id, vectors) in themes {
                let bytes: Option<Vec<u8>> = vectors
                    .iter()
                    .map(|vector| stored(vector))
                    .collect::<Option<Vec<_>>>()
                    .filter(|vectors| !vectors.is_empty())
                    .map(|vectors| vectors.concat());
                insert.execute(params![id.get(), embedder, bytes])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// The theme vectors by `embedder` of each item out of the Trash, as
    /// stored: [`THEME_VALUES`] signed bytes for each vector, one vector
    /// for a photo, one for each frame of a video, in the video's order.
    pub fn theme_vectors(&self, embedder: &str) -> StoreResult<Vec<(MediaItemId, Vec<u8>)>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT t.item_id, t.vectors FROM item_themes AS t \
             JOIN media_items AS m ON m.id = t.item_id \
             WHERE t.embedder = ?1 AND t.vectors IS NOT NULL AND m.trashed_at_unix IS NULL",
        )?;
        let vectors = statement
            .query_map([embedder], |row| {
                Ok((id_from_db(row, 0, MediaItemId::new)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(vectors)
    }
}

/// `vector` as it is stored: a signed byte per value, the largest at 127
/// or -127. None for one that is not a theme vector: of another length,
/// or without a direction.
fn stored(vector: &[f32]) -> Option<Vec<u8>> {
    let largest = vector
        .iter()
        .fold(0.0_f32, |largest, value| largest.max(value.abs()));
    (vector.len() == THEME_VALUES && largest > 0.0 && largest.is_finite()).then(|| {
        vector
            .iter()
            .map(|value| (value / largest * 127.0).round() as i8 as u8)
            .collect()
    })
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
    fn each_item_is_described_once_per_model() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let clip = MediaItem {
            kind: MediaKind::Video,
            path: RelativePath::new("clip.mp4").expect("path"),
            mime_type: "video/mp4".to_owned(),
            ..photo("clip")
        };
        let ids = store
            .insert_items(&[photo("a"), photo("b"), photo("c"), clip])
            .expect("insert");
        let pending = |store: &LibraryStore, model| {
            store
                .items_without_theme(model)
                .expect("list")
                .iter()
                .map(|file| file.id)
                .collect::<Vec<_>>()
        };
        // Newest first, but tagged items before any other.
        assert_eq!(pending(&store, "one"), [ids[3], ids[2], ids[1], ids[0]]);
        let trip = glister_domain::Tag {
            name: "Trip".to_owned(),
            parent: None,
        };
        store.create_tag(&trip, &[ids[0]]).expect("tag");
        assert_eq!(pending(&store, "one"), [ids[0], ids[3], ids[2], ids[1]]);
        // Unit vectors along one axis, and one between two axes.
        let along = |axis: usize, value: f32| {
            let mut vector = vec![0.0; THEME_VALUES];
            vector[axis] = value;
            vector
        };
        let mut between = along(0, 0.6);
        between[1] = -0.8;
        store
            .record_themes(
                "one",
                &[
                    (ids[0], vec![along(0, 1.0)]),
                    (ids[1], Vec::new()),
                    (ids[3], vec![along(5, -1.0), between]),
                ],
            )
            .expect("record");
        assert_eq!(pending(&store, "one"), [ids[2]]);
        // A photo has one vector, a video one for each frame, in its
        // order, each kept to a byte's precision; an undecodable item has
        // none to compare.
        let bytes = |values: &[(usize, i8)]| {
            let mut vector = vec![0_u8; THEME_VALUES];
            for &(axis, value) in values {
                vector[axis] = value as u8;
            }
            vector
        };
        assert_eq!(
            store.theme_vectors("one"),
            Ok(vec![
                (ids[0], bytes(&[(0, 127)])),
                (
                    ids[3],
                    [bytes(&[(5, -127)]), bytes(&[(0, 95), (1, -127)])].concat()
                ),
            ])
        );
        // A vector of another length, or without a direction, is no
        // theme: its item is recorded as undecodable.
        store
            .record_themes(
                "one",
                &[(ids[2], vec![along(0, 1.0), vec![0.0; THEME_VALUES]])],
            )
            .expect("record");
        assert_eq!(pending(&store, "one"), []);
        assert_eq!(store.theme_vectors("one").expect("vectors").len(), 2);
        // Another model describes every item again.
        assert_eq!(pending(&store, "two").len(), 4);
        assert_eq!(store.theme_vectors("two"), Ok(Vec::new()));
    }
}
