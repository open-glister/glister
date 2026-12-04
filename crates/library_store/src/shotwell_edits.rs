// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The edits Shotwell stores for the photos imported from it (#29), which
//! the thumbnails, the viewer and exported copies render.

use glister_domain::{MediaItemId, Orientation, PixelSize};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, orientation_from_db, pixel_size_from_db},
};

/// A photo imported from Shotwell with edits made there.
#[derive(Clone, Debug, PartialEq)]
pub struct ShotwellEdits {
    pub item: MediaItemId,
    /// Shotwell's `transformations` text, verbatim, never empty.
    pub transformations: String,
    /// Shotwell's orientation of the photo, which its edits are shown in.
    pub orientation: Orientation,
    /// The photo's stored pixel size, which its crop and straightening
    /// change.
    pub pixel_size: Option<PixelSize>,
}

impl LibraryStore {
    /// Every library photo with edits made in Shotwell, trashed or not, in
    /// one query and in no particular order. Shotwell's last import holds
    /// them: each import replaces them with Shotwell's current ones.
    pub fn shotwell_edits(&self) -> StoreResult<Vec<ShotwellEdits>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, s.transformations, m.orientation, m.width, m.height \
             FROM shotwell_items s JOIN media_items m ON m.id = s.item_id \
             WHERE s.shotwell_kind = 0 AND trim(s.transformations, char(32, 9, 10, 13)) <> ''",
        )?;
        let edits = statement
            .query_map([], |row| {
                Ok(ShotwellEdits {
                    item: id_from_db(row, 0, MediaItemId::new)?,
                    transformations: row.get(1)?,
                    orientation: orientation_from_db(row, 2)?,
                    pixel_size: pixel_size_from_db(row, 3)?,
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

    #[test]
    fn lists_the_photos_edited_in_shotwell_as_imported_last() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let mut batch = crate::tests::shotwell_batch();
        let root = Path::new("/shotwell");
        store.merge_shotwell(&batch, root).expect("merge");
        let edits = store.shotwell_edits().expect("edits");
        assert_eq!(edits.len(), 1, "only the photo with edits");
        assert_eq!(edits[0].transformations, "[adjustments]\nexposure=0.5\n");
        assert_eq!(edits[0].orientation, batch.items[1].item.orientation);
        assert_eq!(edits[0].pixel_size, batch.items[1].item.pixel_size);

        // Edited again in Shotwell, and the other one reset there.
        batch.items[0].transformations = Some("[crop]\nleft=1\ntop=2\nright=3\nbottom=4\n".into());
        batch.items[1].transformations = Some("  \n".into());
        store.merge_shotwell(&batch, root).expect("merge again");
        let edits = store.shotwell_edits().expect("edits");
        assert_eq!(edits.len(), 1);
        assert!(edits[0].transformations.starts_with("[crop]"));
    }
}
