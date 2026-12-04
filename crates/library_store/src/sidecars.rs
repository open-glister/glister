// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Which items' XMP sidecars need writing.
//!
//! The library database stays the source of truth. Each edited value is
//! mirrored to the item's sidecar, written after the change is committed,
//! off the user interface's thread. An item records what its sidecar was
//! last written with: an item whose edited capture time differs is due.
//! So nothing has to remember to ask for a write, and a change Glister
//! had no time to write (it stopped, or the write failed) is written at
//! the next start.
//!
//! Only edited values go there: a value still equal to the file's own
//! needs no sidecar. Favourites, albums and People are never written.
//!
//! An item whose capture time is no longer an edit (its change was
//! undone) while its sidecar holds the one Glister wrote is due too: that
//! date comes back out of the sidecar.

use glister_domain::{CaptureTime, MediaItemId, RelativePath};
use rusqlite::{params, types::Type};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{captured_from_db, id_from_db, path_from_db},
};

/// What an item's sidecar is due.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SidecarChange {
    /// Writing the item's edited capture time.
    Write(CaptureTime),
    /// Taking out the capture time Glister wrote there: the item no
    /// longer has an edited one.
    Remove(CaptureTime),
}

/// An item whose sidecar does not hold what the library says yet.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SidecarDue {
    pub id: MediaItemId,
    pub path: RelativePath,
    pub change: SidecarChange,
}

/// The capture time at `index` and the UTC offset after it, which must
/// not be NULL.
fn capture_time(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<CaptureTime> {
    captured_from_db(row, index)?.ok_or_else(|| {
        rusqlite::Error::InvalidColumnType(index, "a capture time".to_owned(), Type::Null)
    })
}

impl LibraryStore {
    /// Every item whose sidecar is due a change, in one query: those with
    /// an edited capture time it does not hold yet, and those without one
    /// whose sidecar holds a capture time Glister wrote. An item waiting to
    /// be read again (after a Shotwell import) waits for it: reading it may
    /// bring an edit back.
    pub fn sidecars_due(&self) -> StoreResult<Vec<SidecarDue>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, relative_path, \
                    edited & ?1 <> 0 AND captured_local IS NOT NULL AS has_edit, \
                    captured_local, captured_utc_offset, \
                    sidecar_captured_local, sidecar_captured_utc_offset \
             FROM media_items \
             WHERE CASE WHEN edited & ?1 <> 0 AND captured_local IS NOT NULL \
                        THEN sidecar_captured_local IS NOT captured_local \
                             OR sidecar_captured_utc_offset IS NOT captured_utc_offset \
                        ELSE sidecar_captured_local IS NOT NULL AND file_facts_read = 1 END \
             ORDER BY id",
        )?;
        let due = statement
            .query_map([EditedFacts::CAPTURE_TIME.bits()], |row| {
                let has_edit: bool = row.get(2)?;
                Ok(SidecarDue {
                    id: id_from_db(row, 0, MediaItemId::new)?,
                    path: path_from_db(row, 1)?,
                    change: if has_edit {
                        SidecarChange::Write(capture_time(row, 3)?)
                    } else {
                        SidecarChange::Remove(capture_time(row, 5)?)
                    },
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(due)
    }

    /// Records that the sidecars of `written` hold these capture times
    /// (`None`: none Glister wrote), in one transaction. An item changed
    /// again meanwhile stays due.
    pub fn record_sidecars(
        &mut self,
        written: &[(MediaItemId, Option<CaptureTime>)],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut record = transaction.prepare_cached(
                "UPDATE media_items \
                 SET sidecar_captured_local = ?2, sidecar_captured_utc_offset = ?3 \
                 WHERE id = ?1",
            )?;
            for (id, captured) in written {
                record.execute(params![
                    id.get(),
                    captured.map(|captured| captured.local.seconds()),
                    captured
                        .and_then(|captured| captured.utc_offset)
                        .map(|offset| offset.seconds()),
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}
