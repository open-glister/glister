// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The photos shown otherwise than their file says, which the thumbnails,
//! the viewer and exported copies render: those with edits Shotwell
//! stores for them (#29), and those rotated in Glister
//! (`crate::orientations`).

use glister_domain::{MediaItemId, Orientation, PixelSize};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, orientation_from_db, pixel_size_from_db},
};

/// A photo shown otherwise than its file says.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedPhoto {
    pub item: MediaItemId,
    /// Shotwell's `transformations` text, verbatim; empty for a photo
    /// without edits made there.
    pub transformations: String,
    /// The orientation the photo is shown in: the library's, which holds
    /// the rotations made in Shotwell and in Glister.
    pub orientation: Orientation,
    /// The photo's stored pixel size, which a crop and a straightening
    /// change.
    pub pixel_size: Option<PixelSize>,
    /// Whether the photo was rotated in Glister: it is then shown in
    /// `orientation` even when its edits change nothing.
    pub turned: bool,
}

impl LibraryStore {
    /// Every library photo with edits made in Shotwell or rotated in
    /// Glister, trashed or not, in one query and in no particular order.
    /// Shotwell's last import holds its edits: each import replaces them
    /// with Shotwell's current ones.
    pub fn edited_photos(&self) -> StoreResult<Vec<EditedPhoto>> {
        // The second part repeats the condition of the partial index
        // `media_items_turned` (`EditedFacts::ORIENTATION`), so it reads
        // the rotated photos only.
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, s.transformations, m.orientation, m.width, m.height, \
                    m.edited & 32 <> 0 \
             FROM shotwell_items s JOIN media_items m ON m.id = s.item_id \
             WHERE s.shotwell_kind = 0 AND trim(s.transformations, char(32, 9, 10, 13)) <> '' \
             UNION ALL \
             SELECT m.id, '', m.orientation, m.width, m.height, 1 \
             FROM media_items m \
             WHERE m.edited & 32 <> 0 AND m.kind = 0 \
               AND NOT EXISTS ( \
                   SELECT 1 FROM shotwell_items s \
                   WHERE s.item_id = m.id AND s.shotwell_kind = 0 \
                     AND trim(s.transformations, char(32, 9, 10, 13)) <> '')",
        )?;
        let edits = statement
            .query_map([], |row| {
                Ok(EditedPhoto {
                    item: id_from_db(row, 0, MediaItemId::new)?,
                    transformations: row.get(1)?,
                    orientation: orientation_from_db(row, 2)?,
                    pixel_size: pixel_size_from_db(row, 3)?,
                    turned: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(edits)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::EditedFacts;

    #[test]
    fn the_index_of_rotated_photos_follows_the_mark() {
        assert_eq!(EditedFacts::ORIENTATION.bits(), 32);
        let store = LibraryStore::open_in_memory().expect("store");
        let plan: Vec<String> = store
            .connection
            .prepare(
                "EXPLAIN QUERY PLAN SELECT id FROM media_items m \
                 WHERE m.edited & 32 <> 0 AND m.kind = 0",
            )
            .expect("prepare")
            .query_map([], |row| row.get(3))
            .expect("plan")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert!(
            plan.iter().any(|step| step.contains("media_items_turned")),
            "{plan:?}"
        );
    }

    #[test]
    fn lists_the_photos_edited_in_shotwell_as_imported_last() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let mut batch = crate::tests::shotwell_batch();
        let root = Path::new("/shotwell");
        store.merge_shotwell(&batch, root).expect("merge");
        let edits = store.edited_photos().expect("edits");
        assert_eq!(edits.len(), 1, "only the photo with edits");
        assert_eq!(edits[0].transformations, "[adjustments]\nexposure=0.5\n");
        assert_eq!(edits[0].orientation, batch.items[1].item.orientation);
        assert_eq!(edits[0].pixel_size, batch.items[1].item.pixel_size);

        // Edited again in Shotwell, and the other one reset there.
        batch.items[0].transformations = Some("[crop]\nleft=1\ntop=2\nright=3\nbottom=4\n".into());
        batch.items[1].transformations = Some("  \n".into());
        store.merge_shotwell(&batch, root).expect("merge again");
        let edits = store.edited_photos().expect("edits");
        assert_eq!(edits.len(), 1);
        assert!(edits[0].transformations.starts_with("[crop]"));
    }
}
