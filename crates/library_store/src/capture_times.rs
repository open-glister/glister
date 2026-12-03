// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Changing the capture date and time of a set of items, often a batch:
//! old prints scanned years later carry the scan's date.
//!
//! A change starts from each item's timeline time: its capture time, or
//! its import time when it has none. Every item gets a full wall-clock
//! date and time, marked as set in Glister ([`EditedFacts`]); its UTC
//! offset stays as it was, and an item without one keeps none. The whole
//! set is written in one transaction, by two statements however many
//! items it holds.

use std::{collections::HashMap, rc::Rc};

use glister_domain::{CaptureTime, LocalDateTime, MediaItemId};
use rusqlite::{
    params,
    types::{Type, Value},
};

use crate::{
    EditedFacts, LibraryStore, StoreError, StoreResult,
    codec::{captured_from_db, id_from_db},
};

/// How the capture times of a set of items change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureTimeChange {
    /// Every item gets this date and time.
    Set(LocalDateTime),
    /// Every item moves by this many seconds, so the set keeps its order
    /// and spacing.
    Shift { seconds: i64 },
    /// Every item gets this year, from 1 to 9999, and keeps its month, day
    /// and time of day. 29 February becomes 28 February in a common year.
    Year(i32),
}

/// An item whose capture time changed, with what it held before: enough
/// to restore it exactly.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureTimeChanged {
    pub id: MediaItemId,
    pub captured: CaptureTime,
    /// `None`: the item had no capture time, and showed its import time.
    pub previous: Option<CaptureTime>,
    pub previous_edited: EditedFacts,
}

/// The years SQLite's date functions handle.
const YEARS: std::ops::RangeInclusive<i32> = 1..=9999;

/// The new `captured_local` of a row, in SQL, from `?2`. `COALESCE(...)`
/// is the timeline time. A year is added to the date as SQLite counts
/// years, with `floor` turning a 29 February that does not exist into
/// the 28th rather than 1 March.
fn new_time_sql(change: CaptureTimeChange) -> &'static str {
    match change {
        CaptureTimeChange::Set(_) => "?2",
        CaptureTimeChange::Shift { .. } => "COALESCE(captured_local, imported_at_unix) + ?2",
        CaptureTimeChange::Year(_) => {
            "unixepoch(COALESCE(captured_local, imported_at_unix), 'unixepoch', \
                       format('%+d years', ?2 - CAST(strftime('%Y', \
                           COALESCE(captured_local, imported_at_unix), 'unixepoch') AS INTEGER)), \
                       'floor')"
        }
    }
}

impl LibraryStore {
    /// Changes the capture time of the items `ids` as `change` says, in
    /// one transaction, and marks it set in Glister: reading the file or
    /// importing from Shotwell again never replaces it. Ids of items that
    /// no longer exist are skipped. Returns each item changed, in no
    /// particular order.
    pub fn change_capture_times(
        &mut self,
        ids: &[MediaItemId],
        change: CaptureTimeChange,
    ) -> StoreResult<Vec<CaptureTimeChanged>> {
        let parameter = match change {
            CaptureTimeChange::Set(time) => time.seconds(),
            CaptureTimeChange::Shift { seconds } => seconds,
            CaptureTimeChange::Year(year) if YEARS.contains(&year) => i64::from(year),
            CaptureTimeChange::Year(year) => return Err(StoreError::YearOutOfRange(year)),
        };
        let ids: Rc<Vec<Value>> = Rc::new(ids.iter().map(|id| Value::from(id.get())).collect());
        let marks = EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);
        let transaction = self.connection.transaction()?;
        let mut previous = HashMap::new();
        {
            let mut before = transaction.prepare(
                "SELECT id, captured_local, captured_utc_offset, edited \
                 FROM media_items WHERE id IN rarray(?1)",
            )?;
            let mut rows = before.query([Rc::clone(&ids)])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                let edited = EditedFacts::from_bits(row.get(3)?);
                previous.insert(id, (captured_from_db(row, 1)?, edited));
            }
        }
        let mut changed = Vec::with_capacity(previous.len());
        {
            let mut update = transaction.prepare(&format!(
                "UPDATE media_items SET captured_local = {}, edited = edited | ?3 \
                 WHERE id IN rarray(?1) \
                 RETURNING id, captured_local, captured_utc_offset",
                new_time_sql(change)
            ))?;
            let mut rows = update.query(params![ids, parameter, marks.bits()])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, MediaItemId::new)?;
                // Never NULL: SQLite gives NULL only for a date outside
                // its range, which fails here and rolls the change back.
                let captured = captured_from_db(row, 1)?.ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(1, "captured_local".to_owned(), Type::Null)
                })?;
                let (previous, previous_edited) = previous[&id];
                changed.push(CaptureTimeChanged {
                    id,
                    captured,
                    previous,
                    previous_edited,
                });
            }
        }
        transaction.commit()?;
        Ok(changed)
    }
}
