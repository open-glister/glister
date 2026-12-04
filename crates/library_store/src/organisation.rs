// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events, with their memberships.
//!
//! The Events page lists an event by the items the timeline shows: those
//! out of the Trash and not hidden. Its counts, its date and its cover
//! cover only those, and an event without any is not listed, as an event
//! whose items all left it.

use glister_domain::{Event, EventId, LocalDateTime, MediaItemId};
use rusqlite::params;

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, optional_id_from_db},
};

/// An event as the Events page lists it, over the items the timeline
/// shows (out of the Trash, not hidden).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventSummary {
    pub id: EventId,
    pub name: Option<String>,
    /// The key item the event records, whether shown or not.
    pub key_item: Option<MediaItemId>,
    /// The item that stands for the event: its key item while the
    /// timeline shows it, else its earliest item shown.
    pub cover: MediaItemId,
    /// Its photos and videos shown.
    pub item_count: u32,
    pub videos: u32,
    /// The timeline time of its earliest item shown: its date, and the
    /// year it is listed under.
    pub first: LocalDateTime,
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

    /// Every event with an item the timeline shows, the newest first by
    /// its earliest such item, as the module says. One pass over the
    /// items, whatever the number of events.
    pub fn events(&self) -> StoreResult<Vec<EventSummary>> {
        // In `spans`, MIN() is the only min or max aggregate, so SQLite
        // takes the bare `id` from the row holding the minimum: the
        // event's earliest item shown (any of them on a tie).
        let mut statement = self.connection.prepare_cached(
            "WITH shown AS ( \
                 SELECT event_id, id, kind, COALESCE(captured_local, imported_at_unix) AS time \
                 FROM media_items \
                 WHERE event_id IS NOT NULL AND trashed_at_unix IS NULL AND hidden = 0), \
             spans AS ( \
                 SELECT event_id, id AS earliest, MIN(time) AS first, COUNT(*) AS items, \
                        SUM(kind = 1) AS videos \
                 FROM shown GROUP BY event_id) \
             SELECT e.id, e.name, e.key_item_id, COALESCE(k.id, s.earliest), s.items, \
                    s.videos, s.first \
             FROM spans AS s \
             JOIN events AS e ON e.id = s.event_id \
             LEFT JOIN media_items AS k ON k.id = e.key_item_id AND k.event_id = e.id \
                  AND k.trashed_at_unix IS NULL AND k.hidden = 0 \
             ORDER BY s.first DESC, e.id DESC",
        )?;
        let events = statement
            .query_map([], |row| {
                Ok(EventSummary {
                    id: id_from_db(row, 0, EventId::new)?,
                    name: row.get(1)?,
                    key_item: optional_id_from_db(row, 2, MediaItemId::new)?,
                    cover: id_from_db(row, 3, MediaItemId::new)?,
                    item_count: row.get(4)?,
                    videos: row.get(5)?,
                    first: LocalDateTime::from_seconds(row.get(6)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(events)
    }

    /// The items of `event` the timeline shows (out of the Trash, not
    /// hidden), in timeline order, newest first. Empty for an event that
    /// does not exist.
    pub fn event_items(&self, event: EventId) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id FROM media_items \
             WHERE event_id = ?1 AND trashed_at_unix IS NULL AND hidden = 0 \
             ORDER BY COALESCE(captured_local, imported_at_unix) DESC, id DESC",
        )?;
        let items = statement
            .query_map([event.get()], |row| id_from_db(row, 0, MediaItemId::new))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// Names `event`, or makes it unnamed with `None`: it then shows its
    /// date.
    pub fn rename_event(&mut self, event: EventId, name: Option<&str>) -> StoreResult<()> {
        let changed = self.connection.execute(
            "UPDATE events SET name = ?2 WHERE id = ?1",
            params![event.get(), name],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownEvent(event));
        }
        Ok(())
    }

    /// Makes `item`, one of the event's, the key item of `event`, or
    /// clears it with `None`: the event's earliest item shown then stands
    /// for it ([`Self::events`]).
    pub fn set_event_key(&mut self, event: EventId, item: Option<MediaItemId>) -> StoreResult<()> {
        let changed = self.connection.execute(
            "UPDATE events SET key_item_id = ?2 WHERE id = ?1",
            params![event.get(), item.map(MediaItemId::get)],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownEvent(event));
        }
        Ok(())
    }
}
