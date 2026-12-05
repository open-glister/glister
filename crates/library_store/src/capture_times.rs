// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Changing the capture date and time of a set of items, often a batch:
//! old prints scanned years later carry the scan's date.
//!
//! A change starts from each item's timeline time: its capture time, or
//! its import time when it has none. A shift is read from one of them as
//! it is when the change is written, so that the item reading its file
//! meanwhile does not skew it. Every item gets a full wall-clock
//! date and time, marked as set in Glister ([`EditedFacts`]); its UTC
//! offset stays as it was, and an item without one keeps none. The whole
//! set is written in one transaction, by two statements however many
//! items it holds.
//!
//! Each change reports what every item held before and after it
//! ([`CaptureTimeChanged::before`], [`CaptureTimeChanged::after`]), and
//! [`LibraryStore::restore_capture_times`] puts either back exactly: that
//! is how a change is undone and redone.

use std::{collections::HashMap, rc::Rc};

use glister_domain::{CaptureTime, LocalDateTime, MediaItemId};
use rusqlite::{
    OptionalExtension, params,
    types::{Type, Value},
};

use crate::{
    EditedFacts, LibraryStore, StoreError, StoreResult,
    codec::{captured_from_db, id_from_db},
};

/// The marks a capture time set in Glister gets, and the only ones
/// [`LibraryStore::restore_capture_times`] restores.
const CAPTURE_TIME_MARKS: EditedFacts =
    EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);

/// How the capture times of a set of items change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureTimeChange {
    /// Every item gets this date and time.
    Set(LocalDateTime),
    /// The item `reference` takes the time `to`, and every item moves by
    /// as much, so the set keeps its order and spacing.
    Shift {
        reference: MediaItemId,
        to: LocalDateTime,
    },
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

impl CaptureTimeChanged {
    /// The item as it was before the change.
    pub fn before(&self) -> CaptureTimeState {
        CaptureTimeState {
            id: self.id,
            captured: self.previous,
            edited: self.previous_edited,
        }
    }

    /// The item as the change left it.
    pub fn after(&self) -> CaptureTimeState {
        CaptureTimeState {
            id: self.id,
            captured: Some(self.captured),
            edited: self.previous_edited.union(CAPTURE_TIME_MARKS),
        }
    }
}

/// An item's capture time and the marks saying who set it: what undoing
/// or redoing a change of capture time puts back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureTimeState {
    pub id: MediaItemId,
    /// `None`: no capture time; the item shows its import time.
    pub captured: Option<CaptureTime>,
    /// Only [`EditedFacts::CAPTURE_TIME`] and
    /// [`EditedFacts::CAPTURE_TIME_IN_GLISTER`] count.
    pub edited: EditedFacts,
}

/// The years SQLite's date functions handle.
const YEARS: std::ops::RangeInclusive<i32> = 1..=9999;

/// The wall-clock times of those years: from 0001-01-01 00:00:00 to
/// 9999-12-31 23:59:59.
const TIMES: std::ops::RangeInclusive<i64> = -62_135_596_800..=253_402_300_799;

/// The proleptic Gregorian year of a wall-clock time, however far out of
/// [`TIMES`] it is (Howard Hinnant's `civil_from_days`).
fn year_of(seconds: i64) -> i32 {
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Counted from March: January and February belong to the next year.
    let from_march = (5 * day_of_year + 2) / 153;
    let year = era * 400 + year_of_era + i64::from(from_march >= 10);
    year.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The new `captured_local` of a row, in SQL, from `?2`: the time set,
/// the seconds a shift moves by, or the year. `COALESCE(...)`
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
    /// importing from Shotwell again never replaces it. The items' sidecars
    /// mirror all their edited values from then on (`crate::sidecars`).
    /// Ids of items that no longer exist are skipped, but a shift whose
    /// reference no longer exists changes nothing. If any item would leave the years 1 to
    /// 9999, nothing changes. Returns each item changed, in no particular
    /// order.
    pub fn change_capture_times(
        &mut self,
        ids: &[MediaItemId],
        change: CaptureTimeChange,
    ) -> StoreResult<Vec<CaptureTimeChanged>> {
        if let CaptureTimeChange::Year(year) = change
            && !YEARS.contains(&year)
        {
            return Err(StoreError::YearOutOfRange(year));
        }
        let ids: Rc<Vec<Value>> = Rc::new(ids.iter().map(|id| Value::from(id.get())).collect());
        let marks = CAPTURE_TIME_MARKS;
        let transaction = self.connection.transaction()?;
        let parameter = match change {
            CaptureTimeChange::Set(time) => time.seconds(),
            CaptureTimeChange::Shift { reference, to } => {
                let from: Option<i64> = transaction
                    .query_row(
                        "SELECT COALESCE(captured_local, imported_at_unix) \
                         FROM media_items WHERE id = ?1",
                        [reference.get()],
                        |row| row.get(0),
                    )
                    .optional()?;
                let from = from.ok_or(StoreError::UnknownItem(reference.get()))?;
                to.seconds() - from
            }
            CaptureTimeChange::Year(year) => i64::from(year),
        };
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
                "UPDATE media_items SET captured_local = {}, edited = edited | ?3, \
                    sidecar_mirror = 1 \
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
                if !TIMES.contains(&captured.local.seconds()) {
                    // Dropping the transaction rolls the whole set back.
                    return Err(StoreError::YearOutOfRange(year_of(
                        captured.local.seconds(),
                    )));
                }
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

    /// Gives each item of `states` that still exists exactly that capture
    /// time, UTC offset and capture-time marks; its other marks stay, and
    /// its sidecar mirrors all its edited values from then on. Ids
    /// of items that no longer exist are skipped: nothing is recreated.
    /// One transaction, one statement, however many items. Returns each
    /// item restored with its time on the timeline, in no particular
    /// order.
    pub fn restore_capture_times(
        &mut self,
        states: &[CaptureTimeState],
    ) -> StoreResult<Vec<(MediaItemId, LocalDateTime)>> {
        let transaction = self.connection.transaction()?;
        let restored = {
            // The states go in as one JSON array of
            // `[id, captured_local, captured_utc_offset, edited]` rows,
            // which `json_each` walks: one statement for the whole set.
            let mut update = transaction.prepare(
                "UPDATE media_items SET \
                    captured_local = state.value ->> 1, \
                    captured_utc_offset = state.value ->> 2, \
                    edited = (edited & ~?2) | ((state.value ->> 3) & ?2), \
                    sidecar_mirror = 1 \
                 FROM json_each(?1) AS state \
                 WHERE media_items.id = state.value ->> 0 \
                 RETURNING media_items.id, COALESCE(captured_local, imported_at_unix)",
            )?;
            update
                .query_map(
                    params![states_json(states), CAPTURE_TIME_MARKS.bits()],
                    |row| {
                        Ok((
                            id_from_db(row, 0, MediaItemId::new)?,
                            LocalDateTime::from_seconds(row.get(1)?),
                        ))
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.commit()?;
        Ok(restored)
    }
}

/// `states` as a JSON array of `[id, captured_local, captured_utc_offset,
/// edited]` rows, `null` where there is no value. Only numbers: nothing
/// needs escaping.
fn states_json(states: &[CaptureTimeState]) -> String {
    let number = |value: Option<i64>| value.map_or("null".to_owned(), |value| value.to_string());
    let rows: Vec<String> = states
        .iter()
        .map(|state| {
            let local = state.captured.map(|captured| captured.local.seconds());
            let offset = state
                .captured
                .and_then(|captured| captured.utc_offset)
                .map(|offset| i64::from(offset.seconds()));
            format!(
                "[{},{},{},{}]",
                state.id.get(),
                number(local),
                number(offset),
                state.edited.bits()
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}
