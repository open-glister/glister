// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The photos shown otherwise than their file says, which the thumbnails,
//! the viewer and exported copies render: those with edits made in
//! Shotwell (#29) or in Glister, and those rotated in Glister
//! (`crate::orientations`).
//!
//! Glister keeps its edits as text (`glister_edits`, which this crate
//! does not read) in `photo_edits`, and Shotwell's, verbatim, in
//! `shotwell_items`: whoever renders them converts those. Once a photo is
//! edited in Glister, those edits are the photo's: they replace
//! Shotwell's, which a Shotwell import keeps updating underneath.
//! Reverted, they are empty, and the photo is shown without any edit.
//!
//! A photo is edited in the orientation it is shown in: its first edit
//! gives the library that orientation, which may be its file's rather
//! than Shotwell's (`LibraryStore::shown_as_their_files`). Its edits then
//! hold it there, as they hold the photo's look: a Shotwell import no
//! longer changes it, and a photo whose edits were reverted is still
//! shown in it. As the edits are its file's, so is that orientation: it
//! goes with the file when the file is replaced. A rotation made in
//! Glister is the item's, and stays ([`EditedFacts::ORIENTATION`]).
//!
//! Each change reports what the photo held before and after it, and
//! [`LibraryStore::restore_edits`] puts either back exactly: that is how
//! an edit is undone and redone.

use std::rc::Rc;

use glister_domain::{MediaItemId, Orientation, PixelSize};
use rusqlite::{OptionalExtension, Transaction, params, types::Value};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{id_from_db, orientation_from_db, pixel_size_from_db},
    orientations::{OrientationState, photo_states},
};

/// A photo shown otherwise than its file says.
#[derive(Clone, Debug, PartialEq)]
pub struct EditedPhoto {
    pub item: MediaItemId,
    /// Its edits: Glister's text if it holds some, else Shotwell's
    /// `transformations` text, verbatim ([`Self::shotwell`] tells which);
    /// empty for a photo without edits.
    pub transformations: String,
    /// Whether the edits are Shotwell's, in Shotwell's form.
    pub shotwell: bool,
    /// The orientation the photo is shown in: the library's, which holds
    /// the rotations made in Shotwell and in Glister.
    pub orientation: Orientation,
    /// The photo's stored pixel size, which a crop and a straightening
    /// change.
    pub pixel_size: Option<PixelSize>,
    /// Whether the photo was rotated or edited in Glister: it is then
    /// shown in `orientation` even when its edits change nothing.
    pub turned: bool,
}

/// A photo's edits made in Glister and its orientation: what undoing or
/// redoing an edit puts back.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditsState {
    pub id: MediaItemId,
    /// Glister's edits, as text; `None` when Glister holds none
    /// (Shotwell's, if any, are shown).
    pub transformations: Option<String>,
    pub orientation: OrientationState,
}

/// A photo edited, as it was and as it is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditsChanged {
    pub before: EditsState,
    pub after: EditsState,
}

/// The edits Glister holds for `id`, and its orientation; `None` unless it
/// is a photo of the library.
fn edits_state(transaction: &Transaction<'_>, id: MediaItemId) -> StoreResult<Option<EditsState>> {
    let ids: Rc<Vec<Value>> = Rc::new(vec![Value::from(id.get())]);
    let Some(orientation) = photo_states(transaction, &ids)?.remove(&id) else {
        return Ok(None);
    };
    let transformations = transaction
        .prepare_cached("SELECT transformations FROM photo_edits WHERE item_id = ?1")?
        .query_row([id.get()], |row| row.get(0))
        .optional()?
        .flatten();
    Ok(Some(EditsState {
        id,
        transformations,
        orientation,
    }))
}

/// The photos shown edited, `filter` added to each part: Shotwell's
/// edits where Glister holds none, then Glister's, then the photos only
/// rotated. The last part repeats the condition of the partial index
/// `media_items_turned` (`EditedFacts::ORIENTATION`), so it reads the
/// rotated photos only.
fn edited_sql(filter: &str) -> String {
    format!(
        "SELECT m.id, s.transformations, m.orientation, m.width, m.height, \
                m.edited & 32 <> 0, 1 \
         FROM shotwell_items s JOIN media_items m ON m.id = s.item_id \
         WHERE s.shotwell_kind = 0 AND trim(s.transformations, char(32, 9, 10, 13)) <> '' \
           AND NOT EXISTS (SELECT 1 FROM photo_edits g \
                           WHERE g.item_id = m.id AND g.transformations IS NOT NULL) {filter} \
         UNION ALL \
         SELECT m.id, g.transformations, m.orientation, m.width, m.height, 1, 0 \
         FROM photo_edits g JOIN media_items m ON m.id = g.item_id \
         WHERE m.kind = 0 AND g.transformations IS NOT NULL {filter} \
         UNION ALL \
         SELECT m.id, '', m.orientation, m.width, m.height, 1, 0 \
         FROM media_items m \
         WHERE m.edited & 32 <> 0 AND m.kind = 0 \
           AND NOT EXISTS (SELECT 1 FROM photo_edits g \
                           WHERE g.item_id = m.id AND g.transformations IS NOT NULL) \
           AND NOT EXISTS ( \
               SELECT 1 FROM shotwell_items s \
               WHERE s.item_id = m.id AND s.shotwell_kind = 0 \
                 AND trim(s.transformations, char(32, 9, 10, 13)) <> '') {filter}"
    )
}

/// A row of [`edited_sql`].
fn edited_photo(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditedPhoto> {
    Ok(EditedPhoto {
        item: id_from_db(row, 0, MediaItemId::new)?,
        transformations: row.get(1)?,
        orientation: orientation_from_db(row, 2)?,
        pixel_size: pixel_size_from_db(row, 3)?,
        turned: row.get(5)?,
        shotwell: row.get(6)?,
    })
}

impl LibraryStore {
    /// Every library photo with edits made in Shotwell or Glister, or
    /// rotated in Glister, trashed or not, in one query and in no
    /// particular order. Shotwell's last import holds its edits: each
    /// import replaces them with Shotwell's current ones.
    pub fn edited_photos(&self) -> StoreResult<Vec<EditedPhoto>> {
        let mut statement = self.connection.prepare_cached(&edited_sql(""))?;
        let edits = statement
            .query_map([], edited_photo)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(edits)
    }

    /// [`Self::edited_photos`] for the photo `id` alone: `None` when it is
    /// shown as its file says, or is not a photo of the library.
    pub fn edited_photo(&self, id: MediaItemId) -> StoreResult<Option<EditedPhoto>> {
        Ok(self
            .connection
            .prepare_cached(&edited_sql("AND m.id = ?1"))?
            .query_row([id.get()], edited_photo)
            .optional()?)
    }

    /// Gives the photo `id` the edits `transformations` (Glister's text;
    /// empty for none), which replace any it had, Shotwell's included, in
    /// `shown`, the orientation it is shown in. A photo rotated in Glister
    /// keeps the library's, which is the one shown. `None` when `id` is not
    /// a photo of the library.
    pub fn set_edits(
        &mut self,
        id: MediaItemId,
        transformations: &str,
        shown: Orientation,
    ) -> StoreResult<Option<EditsChanged>> {
        let mark = EditedFacts::ORIENTATION;
        let transaction = self.connection.transaction()?;
        let Some(before) = edits_state(&transaction, id)? else {
            return Ok(None);
        };
        transaction.execute(
            "UPDATE media_items SET orientation = ?2 WHERE id = ?1 AND edited & ?3 = 0",
            params![id.get(), shown.exif(), mark.bits()],
        )?;
        write_edits(&transaction, id, Some(transformations))?;
        let after = edits_state(&transaction, id)?.unwrap_or_else(|| before.clone());
        transaction.commit()?;
        Ok(Some(EditsChanged { before, after }))
    }

    /// Gives the photo of `state` exactly those edits and that orientation
    /// and orientation mark; its other marks stay. `None` when it is no
    /// longer a photo of the library.
    pub fn restore_edits(&mut self, state: &EditsState) -> StoreResult<Option<EditsChanged>> {
        let mark = EditedFacts::ORIENTATION;
        let transaction = self.connection.transaction()?;
        let Some(before) = edits_state(&transaction, state.id)? else {
            return Ok(None);
        };
        transaction.execute(
            "UPDATE media_items SET orientation = ?2, edited = (edited & ~?3) | (?4 & ?3) \
             WHERE id = ?1",
            params![
                state.id.get(),
                state.orientation.orientation.exif(),
                mark.bits(),
                state.orientation.edited.bits()
            ],
        )?;
        write_edits(&transaction, state.id, state.transformations.as_deref())?;
        let after = edits_state(&transaction, state.id)?.unwrap_or_else(|| before.clone());
        transaction.commit()?;
        Ok(Some(EditsChanged { before, after }))
    }
}

/// Makes `transformations` Glister's edits of `id`, `None` for none; what
/// its sidecar holds stays recorded. The item is then mirrored to its
/// sidecar, as after any change made in Glister.
fn write_edits(
    transaction: &Transaction<'_>,
    id: MediaItemId,
    transformations: Option<&str>,
) -> StoreResult<()> {
    transaction.execute(
        "INSERT INTO photo_edits (item_id, transformations) VALUES (?1, ?2) \
         ON CONFLICT (item_id) DO UPDATE SET transformations = excluded.transformations",
        params![id.get(), transformations],
    )?;
    transaction.execute(
        "UPDATE media_items SET sidecar_mirror = 1 WHERE id = ?1",
        [id.get()],
    )?;
    Ok(())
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

    /// The item Shotwell's photo `shotwell_id` was imported as.
    fn imported(store: &LibraryStore, shotwell_id: i64) -> MediaItemId {
        store
            .connection
            .query_row(
                "SELECT item_id FROM shotwell_items WHERE shotwell_id = ?1",
                [shotwell_id],
                |row| id_from_db(row, 0, MediaItemId::new),
            )
            .expect("imported")
    }

    /// What `edited_photos` says of `id`: its edits and whether it is
    /// listed turned; `None` when not listed.
    fn shown(store: &LibraryStore, id: MediaItemId) -> Option<(String, bool)> {
        let listed = store
            .edited_photos()
            .expect("edits")
            .into_iter()
            .find(|photo| photo.item == id);
        assert_eq!(
            store.edited_photo(id).expect("edit"),
            listed,
            "alone, the same"
        );
        listed.map(|photo| (photo.transformations, photo.turned))
    }

    #[test]
    fn glister_edits_replace_shotwells_until_undone() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let batch = crate::tests::shotwell_batch();
        let root = Path::new("/shotwell");
        store.merge_shotwell(&batch, root).expect("merge");
        let id = imported(&store, 2);
        let shotwells = "[adjustments]\nexposure=0.5\n".to_owned();
        assert_eq!(shown(&store, id), Some((shotwells.clone(), false)));
        let from_shotwell = |store: &LibraryStore| {
            store
                .edited_photo(id)
                .expect("read")
                .expect("listed")
                .shotwell
        };
        assert!(from_shotwell(&store));

        let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
        let change = store
            .set_edits(id, crop, Orientation::Normal)
            .expect("edit")
            .expect("a photo");
        assert_eq!(change.before.transformations, None);
        assert_eq!(change.after.transformations.as_deref(), Some(crop));
        assert_eq!(change.after.orientation.edited, EditedFacts::empty());
        assert_eq!(shown(&store, id), Some((crop.to_owned(), true)));
        assert!(!from_shotwell(&store), "Glister's own now");

        // A new import keeps Glister's, and the orientation it was made in.
        let mut turned = batch.clone();
        turned.items[1].item.orientation = Orientation::Rotate90;
        store.merge_shotwell(&turned, root).expect("merge again");
        assert_eq!(shown(&store, id), Some((crop.to_owned(), true)));
        let orientation = |store: &LibraryStore| {
            store
                .connection
                .query_row(
                    "SELECT orientation FROM media_items WHERE id = ?1",
                    [id.get()],
                    |row| row.get::<_, u16>(0),
                )
                .expect("orientation")
        };
        assert_eq!(orientation(&store), Orientation::Normal.exif());

        // Reverted: no edit at all, in the orientation it was shown in.
        let reverted = store
            .set_edits(id, "", Orientation::Normal)
            .expect("revert")
            .expect("a photo");
        assert_eq!(orientation(&store), Orientation::Normal.exif());
        assert_eq!(shown(&store, id), Some((String::new(), true)));

        // Undone, step by step, back to Shotwell's.
        store.restore_edits(&reverted.before).expect("undo revert");
        assert_eq!(shown(&store, id), Some((crop.to_owned(), true)));
        let undone = store
            .restore_edits(&change.before)
            .expect("undo edit")
            .expect("a photo");
        assert_eq!(undone.after, change.before);
        assert_eq!(shown(&store, id), Some((shotwells, false)));
        // Redone.
        store.restore_edits(&change.after).expect("redo");
        assert_eq!(shown(&store, id), Some((crop.to_owned(), true)));
    }

    #[test]
    fn glister_edits_are_due_in_the_sidecar_and_shotwells_never() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        store
            .merge_shotwell(&crate::tests::shotwell_batch(), Path::new("/shotwell"))
            .expect("merge");
        let id = imported(&store, 2);
        let edits_due = |store: &LibraryStore| {
            store
                .sidecars_due()
                .expect("due")
                .into_iter()
                .find(|due| due.id == id)
                .map(|due| (due.wanted.transformations, due.written.transformations))
        };
        assert_eq!(edits_due(&store), None, "Shotwell's edits stay its own");

        let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
        let change = store
            .set_edits(id, crop, Orientation::Normal)
            .expect("edit")
            .expect("a photo");
        assert_eq!(edits_due(&store), Some((Some(crop.to_owned()), None)));
        let wanted = |store: &LibraryStore| {
            store
                .sidecars_due()
                .expect("due")
                .into_iter()
                .find(|due| due.id == id)
                .expect("due")
                .wanted
        };
        let written = wanted(&store);
        store
            .record_sidecars(&[(id, written.clone())])
            .expect("record");
        assert_eq!(edits_due(&store), None);

        // Reverted, then undone back to Shotwell's: either way, Glister's
        // come back out.
        store
            .set_edits(id, "", Orientation::Normal)
            .expect("revert");
        assert_eq!(edits_due(&store), Some((None, Some(crop.to_owned()))));
        store.restore_edits(&change.before).expect("undo");
        assert_eq!(edits_due(&store), Some((None, Some(crop.to_owned()))));
        store
            .record_sidecars(&[(id, wanted(&store))])
            .expect("record");
        assert_eq!(edits_due(&store), None);
        assert_eq!(written.transformations.as_deref(), Some(crop));
    }

    #[test]
    fn a_sidecars_edits_are_taken_unless_glister_holds_some() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        store
            .merge_shotwell(&crate::tests::shotwell_batch(), Path::new("/shotwell"))
            .expect("merge");
        let (first, second) = (imported(&store, 1), imported(&store, 2));
        let reverted = store
            .set_edits(second, "", Orientation::Normal)
            .expect("revert")
            .expect("a photo");
        let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
        let read = |id| {
            (
                id,
                crate::FileFacts {
                    sidecar_edits: Some(crop.to_owned()),
                    ..crate::FileFacts::default()
                },
            )
        };
        let changed = store
            .record_file_facts(&[read(first), read(second)], &jiff::tz::TimeZone::UTC)
            .expect("read");
        assert!(changed, "shown otherwise");

        assert_eq!(shown(&store, first), Some((crop.to_owned(), true)));
        assert_eq!(shown(&store, second), Some((String::new(), true)));
        assert_eq!(
            store
                .edited_photo(second)
                .expect("edit")
                .map(|photo| photo.transformations),
            reverted.after.transformations
        );
        // Its sidecar holds them already.
        assert!(
            store
                .sidecars_due()
                .expect("due")
                .iter()
                .all(|due| due.wanted.transformations == due.written.transformations)
        );
    }

    #[test]
    fn a_photo_shown_as_its_file_is_edited_in_that_orientation() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let mut batch = crate::tests::shotwell_batch();
        batch.items[0].item.orientation = Orientation::Rotate90;
        store
            .merge_shotwell(&batch, Path::new("/shotwell"))
            .expect("merge");
        let id = imported(&store, 1);
        assert_eq!(shown(&store, id), None, "shown as its file");

        let change = store
            .set_edits(id, "[straighten]\nangle=2\n\n", Orientation::Normal)
            .expect("edit")
            .expect("a photo");
        assert_eq!(change.before.orientation.orientation, Orientation::Rotate90);
        assert_eq!(change.after.orientation.orientation, Orientation::Normal);
        assert!(
            store.shown_as_their_files(&[id]).expect("shown").is_empty(),
            "its orientation is the library's now"
        );
        store.restore_edits(&change.before).expect("undo");
        assert_eq!(shown(&store, id), None);
        assert_eq!(store.shown_as_their_files(&[id]).expect("shown").len(), 1);
    }

    #[test]
    fn only_a_photo_of_the_library_is_edited() {
        let mut store = LibraryStore::open_in_memory().expect("store");
        let missing = MediaItemId::new(99).expect("id");
        assert_eq!(store.set_edits(missing, "", Orientation::Normal), Ok(None));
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
