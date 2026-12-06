// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Rotating a set of photos by a quarter turn.
//!
//! A photo's orientation says how its stored pixels are turned to show
//! it. Until the user rotates it, it is the file's own (or Shotwell's,
//! for a photo imported from it). Rotating changes the orientation in the
//! library only, and marks it set in Glister ([`EditedFacts::ORIENTATION`]):
//! the file is never written, and reading it or importing from Shotwell
//! again no longer replaces the orientation. The photo is then shown as
//! the library says ([`LibraryStore::edited_photos`]), and its sidecar
//! mirrors the orientation (`crate::sidecars`).
//!
//! A photo from Shotwell without edits made there is shown as its file
//! says until then, whatever orientation Shotwell holds for it. Its first
//! rotation starts from what is shown: the caller reads the files of
//! [`LibraryStore::shown_as_their_files`] and hands their orientations to
//! [`LibraryStore::rotate`].
//!
//! Videos are not rotated: their orientation is their file's, which the
//! player applies itself.
//!
//! Each rotation reports what every photo held before and after it, and
//! [`LibraryStore::restore_orientations`] puts either back exactly: that
//! is how a rotation is undone and redone.

use std::{collections::HashMap, rc::Rc};

use glister_domain::{MediaItemId, Orientation, QuarterTurn, RelativePath};
use rusqlite::{params, types::Value};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{id_from_db, orientation_from_db, path_from_db},
};

/// A photo's orientation and the mark saying who set it: what undoing or
/// redoing a rotation puts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrientationState {
    pub id: MediaItemId,
    pub orientation: Orientation,
    /// Only [`EditedFacts::ORIENTATION`] counts.
    pub edited: EditedFacts,
}

/// A photo rotated, as it was and as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrientationChanged {
    pub before: OrientationState,
    pub after: OrientationState,
}

/// `orientation`, in SQL, once turned `turn`'s way.
fn turned_sql(turn: QuarterTurn) -> String {
    let cases: String = (1..=8)
        .filter_map(Orientation::from_exif)
        .map(|orientation| {
            format!(
                " WHEN {} THEN {}",
                orientation.exif(),
                orientation.turned(turn).exif()
            )
        })
        .collect();
    format!("CASE orientation{cases} END")
}

/// The orientation and orientation mark of each photo among `ids`.
pub(crate) fn photo_states(
    transaction: &rusqlite::Transaction<'_>,
    ids: &Rc<Vec<Value>>,
) -> StoreResult<HashMap<MediaItemId, OrientationState>> {
    let mut read = transaction.prepare_cached(
        "SELECT id, orientation, edited FROM media_items WHERE id IN rarray(?1) AND kind = 0",
    )?;
    let mut rows = read.query([Rc::clone(ids)])?;
    let mut states = HashMap::new();
    while let Some(row) = rows.next()? {
        let id = id_from_db(row, 0, MediaItemId::new)?;
        let state = OrientationState {
            id,
            orientation: orientation_from_db(row, 1)?,
            edited: EditedFacts::from_bits(row.get(2)?).intersection(EditedFacts::ORIENTATION),
        };
        states.insert(id, state);
    }
    Ok(states)
}

impl LibraryStore {
    /// The photos among `ids` shown as their files say although the
    /// library holds another orientation for them, with their paths:
    /// those from Shotwell without edits made there, not rotated nor
    /// edited in Glister yet.
    pub fn shown_as_their_files(
        &self,
        ids: &[MediaItemId],
    ) -> StoreResult<Vec<(MediaItemId, RelativePath)>> {
        let ids: Rc<Vec<Value>> = Rc::new(ids.iter().map(|id| Value::from(id.get())).collect());
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id, m.relative_path FROM media_items m \
             JOIN shotwell_items s ON s.item_id = m.id AND s.shotwell_kind = 0 \
             WHERE m.id IN rarray(?1) AND m.kind = 0 AND m.edited & ?2 = 0 \
               AND coalesce(trim(s.transformations, char(32, 9, 10, 13)), '') = '' \
               AND NOT EXISTS (SELECT 1 FROM photo_edits g \
                               WHERE g.item_id = m.id AND g.transformations IS NOT NULL)",
        )?;
        let photos = statement
            .query_map(params![ids, EditedFacts::ORIENTATION.bits()], |row| {
                Ok((id_from_db(row, 0, MediaItemId::new)?, path_from_db(row, 1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(photos)
    }

    /// Turns the photos among `ids` a quarter turn `turn`'s way, in one
    /// transaction, and marks their orientation set in Glister. Videos and
    /// ids of items that no longer exist are skipped. A photo of `shown`
    /// not rotated in Glister yet is turned from the orientation given
    /// there, the one it is shown in
    /// ([`LibraryStore::shown_as_their_files`]). Returns each photo
    /// rotated, in no particular order; `before` is what the library
    /// held, which undoing puts back.
    pub fn rotate(
        &mut self,
        ids: &[MediaItemId],
        turn: QuarterTurn,
        shown: &[(MediaItemId, Orientation)],
    ) -> StoreResult<Vec<OrientationChanged>> {
        let ids: Rc<Vec<Value>> = Rc::new(ids.iter().map(|id| Value::from(id.get())).collect());
        let mark = EditedFacts::ORIENTATION;
        let transaction = self.connection.transaction()?;
        let before = photo_states(&transaction, &ids)?;
        {
            let mut start = transaction.prepare_cached(
                "UPDATE media_items SET orientation = ?2 \
                 WHERE id = ?1 AND kind = 0 AND edited & ?3 = 0",
            )?;
            for (id, orientation) in shown {
                if before.contains_key(id) {
                    start.execute(params![id.get(), orientation.exif(), mark.bits()])?;
                }
            }
        }
        let mut changed = Vec::with_capacity(before.len());
        {
            let mut update = transaction.prepare(&format!(
                "UPDATE media_items SET orientation = {}, edited = edited | ?2, \
                    sidecar_mirror = 1 \
                 WHERE id IN rarray(?1) AND kind = 0 \
                 RETURNING id, orientation",
                turned_sql(turn)
            ))?;
            let mut rows = update.query(params![ids, mark.bits()])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                changed.push(OrientationChanged {
                    before: before[&id],
                    after: OrientationState {
                        id,
                        orientation: orientation_from_db(row, 1)?,
                        edited: mark,
                    },
                });
            }
        }
        transaction.commit()?;
        Ok(changed)
    }

    /// Gives each photo of `states` that still exists exactly that
    /// orientation and orientation mark; its other marks stay. Ids of
    /// items that no longer exist are skipped. One transaction, one
    /// write, however many photos. Returns each photo restored, as it
    /// was and as it is now, in no particular order.
    pub fn restore_orientations(
        &mut self,
        states: &[OrientationState],
    ) -> StoreResult<Vec<OrientationChanged>> {
        // The states go in as one JSON array of `[id, orientation,
        // edited]` rows, which `json_each` walks. Only numbers: nothing
        // needs escaping.
        let rows: Vec<String> = states
            .iter()
            .map(|state| {
                format!(
                    "[{},{},{}]",
                    state.id.get(),
                    state.orientation.exif(),
                    state.edited.bits()
                )
            })
            .collect();
        let mark = EditedFacts::ORIENTATION;
        let ids: Rc<Vec<Value>> = Rc::new(
            states
                .iter()
                .map(|state| Value::from(state.id.get()))
                .collect(),
        );
        let transaction = self.connection.transaction()?;
        let before = photo_states(&transaction, &ids)?;
        let restored = {
            let mut update = transaction.prepare_cached(
                "UPDATE media_items SET \
                    orientation = state.value ->> 1, \
                    edited = (edited & ~?2) | ((state.value ->> 2) & ?2), \
                    sidecar_mirror = 1 \
                 FROM json_each(?1) AS state \
                 WHERE media_items.id = state.value ->> 0 AND kind = 0 \
                 RETURNING media_items.id, orientation, edited",
            )?;
            update
                .query_map(
                    params![format!("[{}]", rows.join(",")), mark.bits()],
                    |row| {
                        let id = id_from_db(row, 0, MediaItemId::new)?;
                        Ok(OrientationChanged {
                            before: before[&id],
                            after: OrientationState {
                                id,
                                orientation: orientation_from_db(row, 1)?,
                                edited: EditedFacts::from_bits(row.get(2)?).intersection(mark),
                            },
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.commit()?;
        Ok(restored)
    }
}
