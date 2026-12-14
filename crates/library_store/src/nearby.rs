// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The items taken near one item: within a distance of its position, on
//! the sphere, whatever their place's name.
//!
//! No index covers the positions. One query reads, in table order, the
//! located items out of the Trash inside the smallest box of latitudes
//! and longitudes around the distance; the great-circle distance
//! ([`glister_places::distance_km`]) then keeps those within it. The box
//! takes every longitude when the distance reaches a pole, and wraps when
//! it crosses the antimeridian.

use glister_domain::MediaItemId;
use glister_places::EARTH_RADIUS_KM;
use rusqlite::{OptionalExtension, params};

use crate::{LibraryStore, StoreResult, codec::id_from_db};

/// The located items out of the Trash between latitudes `?1` and `?2`
/// and longitudes `?3` and `?4`, the second below the first when the box
/// crosses the antimeridian. NOT INDEXED: through the timeline's index,
/// which holds only the items out of the Trash, SQLite would look each
/// row up instead of reading the table in order.
const IN_BOX_SQL: &str = "SELECT id, latitude, longitude FROM media_items NOT INDEXED \
     WHERE trashed_at_unix IS NULL AND latitude BETWEEN ?1 AND ?2 \
       AND (longitude BETWEEN ?3 AND ?4 OR (?3 > ?4 AND (longitude >= ?3 OR longitude <= ?4)))";

/// The smallest box of latitudes and longitudes, in degrees, around every
/// point within `km` of (`latitude`, `longitude`): south, north, west and
/// east. West lies east of east when the box crosses the antimeridian.
fn bounding_box(latitude: f64, longitude: f64, km: f64) -> [f64; 4] {
    let angle = km / EARTH_RADIUS_KM;
    let south = latitude - angle.to_degrees();
    let north = latitude + angle.to_degrees();
    if south <= -90.0 || north >= 90.0 {
        // A pole is within reach: every longitude is.
        return [south.max(-90.0), north.min(90.0), -180.0, 180.0];
    }
    // The widest the distance reaches east and west, at a latitude nearer
    // the pole than the position's.
    let half_width = (angle.sin() / latitude.to_radians().cos())
        .asin()
        .to_degrees();
    let wrap = |longitude: f64| {
        if longitude < -180.0 {
            longitude + 360.0
        } else if longitude > 180.0 {
            longitude - 360.0
        } else {
            longitude
        }
    };
    [
        south,
        north,
        wrap(longitude - half_width),
        wrap(longitude + half_width),
    ]
}

impl LibraryStore {
    /// The items out of the Trash, hidden ones included, taken within
    /// `km` of where `item` was taken, in no particular order: `item`
    /// among them unless it is in the Trash. None if `item` has no
    /// position.
    pub fn items_near(&self, item: MediaItemId, km: f64) -> StoreResult<Vec<MediaItemId>> {
        let centre: Option<(Option<f64>, Option<f64>)> = self
            .connection
            .prepare_cached("SELECT latitude, longitude FROM media_items WHERE id = ?1")?
            .query_row([item.get()], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((Some(latitude), Some(longitude))) = centre else {
            return Ok(Vec::new());
        };
        let [south, north, west, east] = bounding_box(latitude, longitude, km);
        let mut statement = self.connection.prepare_cached(IN_BOX_SQL)?;
        let mut rows = statement.query(params![south, north, west, east])?;
        let mut near = Vec::new();
        while let Some(row) = rows.next()? {
            let position: (f64, f64) = (row.get(1)?, row.get(2)?);
            if glister_places::distance_km((latitude, longitude), position) <= km {
                near.push(id_from_db(row, 0, MediaItemId::new)?);
            }
        }
        Ok(near)
    }
}

#[cfg(test)]
mod tests;
