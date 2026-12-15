// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Where every located item was taken: what the map of photos shows.
//!
//! One query reads the whole table in order: no index covers the
//! positions, and through the timeline's, which holds only the items out
//! of the Trash, SQLite would look each row up instead.

use glister_domain::{GeoPoint, MediaItemId};

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, location_from_db},
};

const LOCATED_SQL: &str = "SELECT id, latitude, longitude FROM media_items NOT INDEXED \
     WHERE trashed_at_unix IS NULL AND latitude IS NOT NULL";

impl LibraryStore {
    /// Every item out of the Trash that has a position, hidden ones
    /// included, with it, in no particular order.
    pub fn located_items(&self) -> StoreResult<Vec<(MediaItemId, GeoPoint)>> {
        let mut statement = self.connection.prepare_cached(LOCATED_SQL)?;
        let mut rows = statement.query([])?;
        let mut located = Vec::new();
        while let Some(row) = rows.next()? {
            if let Some(position) = location_from_db(row, 1)? {
                located.push((id_from_db(row, 0, MediaItemId::new)?, position));
            }
        }
        Ok(located)
    }
}

#[cfg(test)]
mod tests;
