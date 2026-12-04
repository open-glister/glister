// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events, with their memberships.

use glister_domain::{Event, EventId, LocalDateTime, MediaItemId};
use rusqlite::params;

use crate::{
    LibraryStore, StoreResult,
    codec::{id_from_db, optional_id_from_db},
};

/// An event as the Events view lists it. Counts and times cover the items
/// not in the Trash.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventSummary {
    pub id: EventId,
    pub name: Option<String>,
    pub key_item: Option<MediaItemId>,
    pub item_count: u32,
    /// The earliest and latest timeline time of its items; `None` for an
    /// event whose items are all in the Trash.
    pub first: Option<LocalDateTime>,
    pub last: Option<LocalDateTime>,
}

impl LibraryStore {
    pub fn insert_event(&mut self, event: &Event) -> StoreResult<EventId> {
        self.connection.execute(
            "INSERT INTO events (name, key_item_id) VALUES (?1, ?2)",
            params![event.name, event.key_item.map(MediaItemId::get)],
        )?;
        Ok(EventId::new(self.connection.last_insert_rowid()).expect("SQLite rowids are positive"))
    }

    /// Move `items` into `event`, or out of any event with `None`. An item
    /// belongs to at most one event, so this takes it out of its previous
    /// one; if it was that event's key item, the event's earliest remaining
    /// item becomes its key (none if it has no item left).
    pub fn set_items_event(
        &mut self,
        event: Option<EventId>,
        items: &[MediaItemId],
    ) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut move_item =
                transaction.prepare_cached("UPDATE media_items SET event_id = ?1 WHERE id = ?2")?;
            let mut replace_key = transaction.prepare_cached(
                "UPDATE events SET key_item_id = ( \
                     SELECT m.id FROM media_items AS m WHERE m.event_id = events.id \
                     ORDER BY COALESCE(m.captured_local, m.imported_at_unix), m.id LIMIT 1) \
                 WHERE key_item_id = ?1 AND id IS NOT ?2",
            )?;
            for item in items {
                let event = event.map(EventId::get);
                move_item.execute(params![event, item.get()])?;
                replace_key.execute(params![item.get(), event])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Every event, the most recent first (by its latest item); events
    /// with no item outside the Trash come last.
    pub fn events(&self) -> StoreResult<Vec<EventSummary>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT e.id, e.name, e.key_item_id, COUNT(m.id), \
                    MIN(COALESCE(m.captured_local, m.imported_at_unix)), \
                    MAX(COALESCE(m.captured_local, m.imported_at_unix)) AS last \
             FROM events AS e \
             LEFT JOIN media_items AS m ON m.event_id = e.id AND m.trashed_at_unix IS NULL \
             GROUP BY e.id \
             ORDER BY last IS NULL, last DESC, e.id DESC",
        )?;
        let events = statement
            .query_map([], |row| {
                Ok(EventSummary {
                    id: id_from_db(row, 0, EventId::new)?,
                    name: row.get(1)?,
                    key_item: optional_id_from_db(row, 2, MediaItemId::new)?,
                    item_count: row.get(3)?,
                    first: row
                        .get::<_, Option<i64>>(4)?
                        .map(LocalDateTime::from_seconds),
                    last: row
                        .get::<_, Option<i64>>(5)?
                        .map(LocalDateTime::from_seconds),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(events)
    }
}
