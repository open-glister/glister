// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! On this day: the items captured on today's month and day in earlier
//! years.
//!
//! Capture times are wall-clock seconds, which `unixepoch` reads back as
//! the calendar date the camera's clock showed: no time zone applies. Items
//! without a capture time have no day, and those in the Trash are left out,
//! as everywhere out of the Trash's own page.
//!
//! 29 February comes back on 28 February in the years without one, so it
//! is seen every year, and on 29 February itself in leap years.
//!
//! One query walks the `media_items_month_day` index (schema version 19):
//! the cost follows the items found, not the library's size.

use glister_domain::{LocalDateTime, MediaItemId};
use jiff::{Timestamp, tz::Offset};
use rusqlite::params;

use crate::{LibraryStore, StoreResult, codec::id_from_db};

const SECONDS_PER_DAY: i64 = 86_400;

/// The items whose month and day, as `MM-DD`, lie from `?1` to `?2`,
/// captured before `?3`. The WHERE repeats the `media_items_month_day`
/// index exactly, so SQLite searches the index, then reads only the rows
/// it finds, never the whole table.
pub(crate) const ON_THIS_DAY_SQL: &str = "SELECT id FROM media_items \
     WHERE trashed_at_unix IS NULL AND captured_local IS NOT NULL \
       AND strftime('%m-%d', captured_local, 'unixepoch') BETWEEN ?1 AND ?2 \
       AND captured_local < ?3";

impl LibraryStore {
    /// The items out of the Trash captured on the month and day of
    /// `today`, any wall-clock time of that day, in an earlier year, in no
    /// particular order. On 28 February of a year without a 29th, those
    /// of 29 February come too.
    pub fn on_this_day(&self, today: LocalDateTime) -> StoreResult<Vec<MediaItemId>> {
        // Out of the range of calendar dates: no day to match.
        let Ok(now) = Timestamp::from_second(today.seconds()) else {
            return Ok(Vec::new());
        };
        let date = Offset::UTC.to_datetime(now).date();
        let first = format!("{:02}-{:02}", date.month(), date.day());
        let last = if (date.month(), date.day()) == (2, 28) && !date.in_leap_year() {
            "02-29".to_owned()
        } else {
            first.clone()
        };
        let start_of_today = today.seconds() - today.seconds().rem_euclid(SECONDS_PER_DAY);
        let mut statement = self.connection.prepare_cached(ON_THIS_DAY_SQL)?;
        let items = statement
            .query_map(params![first, last, start_of_today], |row| {
                id_from_db(row, 0, MediaItemId::new)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }
}

#[cfg(test)]
mod tests;
