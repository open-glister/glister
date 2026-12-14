// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Media items: batched inserts, details, favourites, hidden items, the
//! timeline and its months.

use std::{rc::Rc, time::Duration};

use glister_domain::{
    LocalDateTime, MediaItem, MediaItemId, MediaKind, RelativePath, displayed_aspect_ratio,
};
use rusqlite::{OptionalExtension, params, types::Value, vtab::array::Array};

use crate::{
    LibraryStore, StoreResult,
    codec::{
        duration_from_db, id_from_db, insert_item, item_columns, item_from_row, kind_from_db,
        orientation_from_db, path_from_db, pixel_size_from_db,
    },
};

/// One thumbnail of the timeline: what the grid lays out and badges, and
/// the file its thumbnail is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineEntry {
    pub id: MediaItemId,
    pub path: RelativePath,
    /// [`MediaItem::timeline_time`]: the capture time, or the import time
    /// for an item without one.
    pub time: LocalDateTime,
    pub kind: MediaKind,
    /// [`MediaItem::displayed_aspect_ratio`].
    pub aspect_ratio: f32,
    pub video_duration: Option<Duration>,
    pub favourite: bool,
    /// [`MediaItem::hidden`]: the interface leaves it out of the timeline
    /// it shows.
    pub hidden: bool,
    /// Whether the item has a capture time; without one, `time` is its
    /// import time.
    pub dated: bool,
    /// [`MediaItem::import_batch`].
    pub import_batch: i64,
    /// Whether the item has a position: where it was taken.
    pub located: bool,
}

/// How many photos and videos the timeline holds for one month.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MonthCount {
    pub year: i32,
    /// 1 to 12.
    pub month: u8,
    pub photos: u32,
    pub videos: u32,
}

/// The ORDER BY and WHERE repeat the `media_items_timeline` index exactly,
/// so SQLite walks the index instead of sorting.
pub(crate) const TIMELINE_SQL: &str = "SELECT id, COALESCE(captured_local, imported_at_unix), kind, width, height, \
            orientation, video_duration_ms, favourite, relative_path, \
            captured_local IS NOT NULL, import_batch, hidden, latitude IS NOT NULL \
     FROM media_items \
     WHERE trashed_at_unix IS NULL \
     ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC";

/// A row of [`TIMELINE_SQL`], or of a query with the same columns.
pub(crate) fn timeline_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<TimelineEntry> {
    Ok(TimelineEntry {
        id: id_from_db(row, 0, MediaItemId::new)?,
        time: LocalDateTime::from_seconds(row.get(1)?),
        kind: kind_from_db(row, 2)?,
        aspect_ratio: displayed_aspect_ratio(
            pixel_size_from_db(row, 3)?,
            orientation_from_db(row, 5)?,
        ),
        video_duration: duration_from_db(row, 6)?,
        favourite: row.get(7)?,
        path: path_from_db(row, 8)?,
        dated: row.get(9)?,
        import_batch: row.get(10)?,
        hidden: row.get(11)?,
        located: row.get(12)?,
    })
}

/// `items` as one parameter, for `rarray(?)`: a statement over a set of
/// items runs once, however many there are.
pub(crate) fn id_array(items: &[MediaItemId]) -> Array {
    Rc::new(items.iter().map(|item| Value::from(item.get())).collect())
}

impl LibraryStore {
    /// Insert `items` in one transaction: all of them, or none if one
    /// fails. Returns their ids in the same order.
    pub fn insert_items(&mut self, items: &[MediaItem]) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let ids = items
            .iter()
            .map(|item| insert_item(&transaction, item))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        transaction.commit()?;
        Ok(ids)
    }

    /// Everything the library knows about one item, trashed or not.
    pub fn item(&self, id: MediaItemId) -> StoreResult<Option<MediaItem>> {
        Ok(self
            .connection
            .prepare_cached(concat!(
                "SELECT ",
                item_columns!(),
                " FROM media_items WHERE id = ?1"
            ))?
            .query_row([id.get()], item_from_row)
            .optional()?)
    }

    /// Everything the library knows about each of `ids` that exists,
    /// trashed or not, in one query and in no particular order.
    pub fn items(&self, ids: &[MediaItemId]) -> StoreResult<Vec<(MediaItemId, MediaItem)>> {
        let mut statement = self.connection.prepare_cached(concat!(
            "SELECT ",
            item_columns!(),
            ", id FROM media_items WHERE id IN rarray(?1)"
        ))?;
        let items = statement
            .query_map([id_array(ids)], |row| {
                Ok((id_from_db(row, 29, MediaItemId::new)?, item_from_row(row)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Whether the library holds no item, not even in the Trash.
    pub fn is_empty(&self) -> StoreResult<bool> {
        Ok(self
            .connection
            .prepare_cached("SELECT NOT EXISTS (SELECT 1 FROM media_items)")?
            .query_row([], |row| row.get(0))?)
    }

    /// Marks `items` as favourites, or not. Favourites stay in the
    /// database: they are never written to files. Returns the items that
    /// changed.
    pub fn set_favourite(
        &mut self,
        items: &[MediaItemId],
        favourite: bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "UPDATE media_items SET favourite = ?1 \
             WHERE favourite <> ?1 AND id IN rarray(?2) \
             RETURNING id",
        )?;
        let changed = statement
            .query_map(params![favourite, id_array(items)], |row| {
                id_from_db(row, 0, MediaItemId::new)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(changed)
    }

    /// Hides `items`, or shows them again. Like favourites, it stays in
    /// the database. Returns the items that changed.
    pub fn set_hidden(
        &mut self,
        items: &[MediaItemId],
        hidden: bool,
    ) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "UPDATE media_items SET hidden = ?1 \
             WHERE hidden <> ?1 AND id IN rarray(?2) \
             RETURNING id",
        )?;
        let changed = statement
            .query_map(params![hidden, id_array(items)], |row| {
                id_from_db(row, 0, MediaItemId::new)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(changed)
    }

    /// Every item not in the Trash, hidden ones included, newest first:
    /// by timeline time, then by id, so items taken the same second keep a
    /// stable order.
    pub fn timeline(&self) -> StoreResult<Vec<TimelineEntry>> {
        let mut statement = self.connection.prepare_cached(TIMELINE_SQL)?;
        let entries = statement
            .query_map([], timeline_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(entries)
    }

    /// `id` as [`Self::timeline`] lists it, if it is out of the Trash.
    pub fn timeline_entry(&self, id: MediaItemId) -> StoreResult<Option<TimelineEntry>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, COALESCE(captured_local, imported_at_unix), kind, width, height, \
                    orientation, video_duration_ms, favourite, relative_path, \
                    captured_local IS NOT NULL, import_batch, hidden, latitude IS NOT NULL \
             FROM media_items \
             WHERE id = ?1 AND trashed_at_unix IS NULL",
        )?;
        Ok(statement
            .query_row(params![id.get()], timeline_entry)
            .optional()?)
    }

    /// Photo and video counts per month of the timeline, newest first.
    /// Months without items are absent.
    pub fn month_counts(&self) -> StoreResult<Vec<MonthCount>> {
        // Timeline times are wall-clock seconds, which `unixepoch` reads
        // back as the same calendar date.
        let mut statement = self.connection.prepare_cached(
            "SELECT CAST(strftime('%Y%m', COALESCE(captured_local, imported_at_unix), \
                                 'unixepoch') AS INTEGER) AS year_month, \
                    SUM(kind = 0), SUM(kind = 1) \
             FROM media_items \
             WHERE trashed_at_unix IS NULL \
             GROUP BY year_month \
             ORDER BY year_month DESC",
        )?;
        let counts = statement
            .query_map(params![], |row| {
                let year_month: i32 = row.get(0)?;
                Ok(MonthCount {
                    year: year_month / 100,
                    month: (year_month % 100) as u8,
                    photos: row.get(1)?,
                    videos: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(counts)
    }
}
