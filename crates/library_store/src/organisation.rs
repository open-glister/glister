// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events, with their memberships.
//!
//! The Events page lists an event by the items the timeline shows: those
//! out of the Trash and not hidden. Its counts, its date and its cover
//! cover only those, and an event without any is not listed, as an event
//! whose items all left it.
//!
//! Events are merged, and items moved to a new event, by moving items
//! between events: an event never goes, even once it holds nothing, so
//! that undoing puts every item back into the very event it left
//! ([`EventPlacement`]). An event's key item stays when the item leaves:
//! it no longer stands for the event, whose earliest item shown does
//! ([`LibraryStore::events`]), until it comes back.
//!
//! The items an import adds from a folder or a device go into new events
//! by capture time ([`LibraryStore::group_into_events`]); events already
//! there, Shotwell's among them, are never touched.

use std::{collections::HashSet, rc::Rc};

use glister_domain::{Event, EventId, LocalDateTime, MediaItemId};
use rusqlite::{params, types::Value, vtab::array::Array};

use crate::{
    LibraryStore, StoreError, StoreResult,
    codec::{id_from_db, optional_id_from_db},
    items::id_array,
};

/// Between two items an import adds, a gap in capture time longer than
/// this starts a new event: 4 hours, as the demo library uses. A day's
/// outing stays one event, and a night apart makes two.
pub const EVENT_GAP_SECONDS: i64 = 4 * 60 * 60;

/// Which event items are in, and how events are named: what merging
/// events or moving items to a new one changes, and so what undoes and
/// redoes it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EventPlacement {
    /// Each item with its event; `None` for no event.
    pub items: Vec<(MediaItemId, Option<EventId>)>,
    /// Each event renamed with its name; `None` for unnamed.
    pub names: Vec<(EventId, Option<String>)>,
}

/// Events merged, or items moved to a new event.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventsChanged {
    /// The event the items are in now: the merged one, or the new one.
    pub event: EventId,
    pub before: EventPlacement,
    pub after: EventPlacement,
}

/// `events` as one parameter, for `rarray(?)`.
fn event_array(events: &[EventId]) -> Array {
    Rc::new(
        events
            .iter()
            .map(|event| Value::from(event.get()))
            .collect(),
    )
}

/// The items of `placement` as a JSON array of `[item, event]` pairs,
/// `null` for no event, which `json_each` walks. Only numbers: nothing
/// needs escaping.
fn placement_json(items: &[(MediaItemId, Option<EventId>)]) -> String {
    let pairs: Vec<String> = items
        .iter()
        .map(|(item, event)| {
            let event = event.map_or("null".to_owned(), |event| event.get().to_string());
            format!("[{},{event}]", item.get())
        })
        .collect();
    format!("[{}]", pairs.join(","))
}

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

    /// Merges `events` into the earliest of them, the one whose earliest
    /// item shown comes first (the Events page's date): it takes every
    /// item of the others, the hidden and the trashed included, keeps its
    /// key item, and takes the name of the earliest event named, if it has
    /// none. The others are left empty, unlisted. `None` without events.
    /// One transaction of four statements at most, whatever the number of
    /// items.
    pub fn merge_events(&mut self, events: &[EventId]) -> StoreResult<Option<EventsChanged>> {
        let transaction = self.connection.transaction()?;
        let ordered: Vec<(EventId, Option<String>)> = {
            let mut statement = transaction.prepare_cached(
                "WITH asked AS ( \
                     SELECT e.id, e.name, \
                            (SELECT MIN(COALESCE(m.captured_local, m.imported_at_unix)) \
                             FROM media_items AS m \
                             WHERE m.event_id = e.id AND m.trashed_at_unix IS NULL \
                                   AND m.hidden = 0) AS first \
                     FROM events AS e WHERE e.id IN rarray(?1)) \
                 SELECT id, name FROM asked ORDER BY first IS NULL, first, id",
            )?;
            statement
                .query_map([event_array(events)], |row| {
                    Ok((id_from_db(row, 0, EventId::new)?, row.get(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if let Some(missing) = events
            .iter()
            .find(|event| !ordered.iter().any(|(known, _)| known == *event))
        {
            return Err(StoreError::UnknownEvent(*missing));
        }
        let Some(((into, name), others)) = ordered.split_first() else {
            return Ok(None);
        };
        let others: Vec<EventId> = others.iter().map(|(event, _)| *event).collect();
        let moved: Vec<(MediaItemId, Option<EventId>)> = transaction
            .prepare_cached("SELECT id, event_id FROM media_items WHERE event_id IN rarray(?1)")?
            .query_map([event_array(&others)], |row| {
                Ok((
                    id_from_db(row, 0, MediaItemId::new)?,
                    optional_id_from_db(row, 1, EventId::new)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        transaction.execute(
            "UPDATE media_items SET event_id = ?2 WHERE event_id IN rarray(?1)",
            params![event_array(&others), into.get()],
        )?;
        let named = ordered.iter().find_map(|(_, name)| name.clone());
        let mut before = EventPlacement {
            items: moved.clone(),
            names: Vec::new(),
        };
        let mut after = EventPlacement {
            items: moved
                .into_iter()
                .map(|(item, _)| (item, Some(*into)))
                .collect(),
            names: Vec::new(),
        };
        if *name != named {
            transaction.execute(
                "UPDATE events SET name = ?2 WHERE id = ?1",
                params![into.get(), named],
            )?;
            before.names.push((*into, name.clone()));
            after.names.push((*into, named));
        }
        transaction.commit()?;
        Ok(Some(EventsChanged {
            event: *into,
            before,
            after,
        }))
    }

    /// Moves `items` into a new event, unnamed and without a key item; the
    /// events they leave keep the rest. One transaction, two statements.
    pub fn move_to_new_event(&mut self, items: &[MediaItemId]) -> StoreResult<EventsChanged> {
        let transaction = self.connection.transaction()?;
        let before: Vec<(MediaItemId, Option<EventId>)> = transaction
            .prepare_cached("SELECT id, event_id FROM media_items WHERE id IN rarray(?1)")?
            .query_map([id_array(items)], |row| {
                Ok((
                    id_from_db(row, 0, MediaItemId::new)?,
                    optional_id_from_db(row, 1, EventId::new)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // A set: a selection may be the whole library.
        let known: HashSet<MediaItemId> = before.iter().map(|(item, _)| *item).collect();
        if let Some(missing) = items.iter().find(|item| !known.contains(item)) {
            return Err(StoreError::UnknownItem(missing.get()));
        }
        transaction.execute(
            "INSERT INTO events (name, key_item_id) VALUES (NULL, NULL)",
            [],
        )?;
        let event =
            EventId::new(transaction.last_insert_rowid()).expect("SQLite rowids are positive");
        transaction.execute(
            "UPDATE media_items SET event_id = ?1 WHERE id IN rarray(?2)",
            params![event.get(), id_array(items)],
        )?;
        transaction.commit()?;
        let after = before
            .iter()
            .map(|(item, _)| (*item, Some(event)))
            .collect();
        Ok(EventsChanged {
            event,
            before: EventPlacement {
                items: before,
                names: Vec::new(),
            },
            after: EventPlacement {
                items: after,
                names: Vec::new(),
            },
        })
    }

    /// Puts each item of `placement` into its event and gives each event
    /// its name: what undoes or redoes a merge or a move. Items that no
    /// longer exist are skipped; an event that no longer exists is an
    /// error, and nothing is stored. One transaction, one statement for
    /// the items, one per event renamed.
    pub fn place_in_events(&mut self, placement: &EventPlacement) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        {
            let wanted: Vec<EventId> = placement
                .items
                .iter()
                .filter_map(|(_, event)| *event)
                .chain(placement.names.iter().map(|(event, _)| *event))
                .collect();
            let known: Vec<EventId> = transaction
                .prepare_cached("SELECT id FROM events WHERE id IN rarray(?1)")?
                .query_map([event_array(&wanted)], |row| {
                    id_from_db(row, 0, EventId::new)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if let Some(missing) = wanted.iter().find(|event| !known.contains(event)) {
                return Err(StoreError::UnknownEvent(*missing));
            }
            transaction
                .prepare_cached(
                    "UPDATE media_items SET event_id = placed.value ->> 1 \
                     FROM json_each(?1) AS placed \
                     WHERE media_items.id = placed.value ->> 0",
                )?
                .execute([placement_json(&placement.items)])?;
            let mut rename =
                transaction.prepare_cached("UPDATE events SET name = ?2 WHERE id = ?1")?;
            for (event, name) in &placement.names {
                rename.execute(params![event.get(), name])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// Puts those of `items` without an event and with a capture time
    /// into new events, unnamed: in capture time order, a new event
    /// starts wherever more than [`EVENT_GAP_SECONDS`] pass from one item
    /// to the next. Items without a capture time join none; no other item
    /// or event changes. Returns the events made, the earliest first. One
    /// transaction; a statement per event made, none per item.
    pub fn group_into_events(&mut self, items: &[MediaItemId]) -> StoreResult<Vec<EventId>> {
        let transaction = self.connection.transaction()?;
        let mut runs: Vec<Vec<Value>> = Vec::new();
        {
            // The first item has no gap before it: NULL starts a run.
            let mut statement = transaction.prepare_cached(
                "SELECT id, captured_local - LAG(captured_local) \
                            OVER (ORDER BY captured_local, id) > ?2 \
                 FROM media_items \
                 WHERE id IN rarray(?1) AND event_id IS NULL AND captured_local IS NOT NULL \
                 ORDER BY captured_local, id",
            )?;
            let mut rows = statement.query(params![id_array(items), EVENT_GAP_SECONDS])?;
            while let Some(row) = rows.next()? {
                let (item, starts): (i64, Option<bool>) = (row.get(0)?, row.get(1)?);
                match runs.last_mut() {
                    Some(run) if starts == Some(false) => run.push(Value::from(item)),
                    _ => runs.push(vec![Value::from(item)]),
                }
            }
        }
        let mut made = Vec::with_capacity(runs.len());
        {
            let mut insert = transaction
                .prepare_cached("INSERT INTO events (name, key_item_id) VALUES (NULL, NULL)")?;
            let mut fill = transaction
                .prepare_cached("UPDATE media_items SET event_id = ?1 WHERE id IN rarray(?2)")?;
            for run in runs {
                insert.execute([])?;
                let event = EventId::new(transaction.last_insert_rowid())
                    .expect("SQLite rowids are positive");
                fill.execute(params![event.get(), Rc::new(run)])?;
                made.push(event);
            }
        }
        transaction.commit()?;
        Ok(made)
    }
}

#[cfg(test)]
mod tests;
