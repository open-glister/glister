// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Merging a Shotwell library into this one.
//!
//! The `glister_shotwell_import` crate reads the Shotwell database and hands
//! the result here as one [`ShotwellBatch`], merged in one transaction. A
//! merge is idempotent: each Shotwell item and event is remembered by its
//! Shotwell id, so merging again updates what an earlier merge added.
//!
//! On a new merge, Shotwell's values replace the ones stored, with these
//! exceptions:
//!
//! - the facts read from the file itself, once Glister has read it (see
//!   [`LibraryStore::record_file_facts`]): size, type, capture time, pixel
//!   size, duration, location. The orientation stays Shotwell's: it holds
//!   the rotations made there;
//! - the file path, which Glister owns once the item is in the library,
//!   so an item Glister has moved is still matched by its mapping. A
//!   Shotwell row whose Shotwell path differs from the one recorded at its
//!   import is a reused Shotwell id: it is imported as a new item and the
//!   old one is left untouched;
//! - capture facts Shotwell does not record (camera, lens, exposure), and
//!   the location when Shotwell has none;
//! - the time an item entered the Trash, kept while Shotwell still has it
//!   in its trash;
//! - tag memberships, only ever added, never removed;
//! - items and events deleted in Glister, which stay deleted.

use std::{collections::HashMap, os::unix::ffi::OsStrExt, path::PathBuf};

use glister_domain::{EventId, MediaItem, MediaItemId, MediaKind, PixelSize, UtcOffset};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    LibraryStore, StoreResult,
    codec::{insert_item, kind_to_db, path_to_db},
};

/// A row of Shotwell's `PhotoTable` (kind [`MediaKind::Photo`]) or
/// `VideoTable` (kind [`MediaKind::Video`]).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ShotwellSourceId {
    pub kind: MediaKind,
    pub id: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShotwellItem {
    pub source: ShotwellSourceId,
    /// The item as Shotwell describes it. Its `event` is ignored:
    /// `shotwell_event` decides it.
    pub item: MediaItem,
    /// The Shotwell `EventTable` id of its event.
    pub shotwell_event: Option<i64>,
    /// The absolute path Shotwell records for the file (`filename`).
    pub shotwell_path: PathBuf,
    /// Shotwell's `flags`, `rating` and `transformations`, kept verbatim.
    pub flags: i64,
    pub rating: i64,
    pub transformations: Option<String>,
    /// The absolute path of the copy Shotwell keeps when the photo was
    /// edited in an external editor (`BackingPhotoTable.filepath` of its
    /// `editable_id`), kept verbatim.
    pub editable_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShotwellEvent {
    pub id: i64,
    pub name: Option<String>,
    pub key: Option<ShotwellSourceId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShotwellTag {
    pub name: String,
    pub members: Vec<ShotwellSourceId>,
}

/// Everything one Shotwell import merges. Event keys and tag members
/// that are not among `items` are ignored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShotwellBatch {
    pub items: Vec<ShotwellItem>,
    pub events: Vec<ShotwellEvent>,
    pub tags: Vec<ShotwellTag>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShotwellMergeCounts {
    pub items_inserted: u32,
    pub items_updated: u32,
    /// Imported before, then deleted in Glister: left deleted.
    pub items_deleted_in_glister: u32,
    /// Not imported: another library item already has the path.
    pub items_path_taken: u32,
    pub events_inserted: u32,
    pub events_updated: u32,
    pub events_deleted_in_glister: u32,
    pub tags_created: u32,
    pub tag_links_added: u32,
}

impl LibraryStore {
    /// Merge `batch` in one transaction: all of it, or nothing.
    pub fn merge_shotwell(&mut self, batch: &ShotwellBatch) -> StoreResult<ShotwellMergeCounts> {
        let mut counts = ShotwellMergeCounts::default();
        let transaction = self.connection.transaction()?;
        let events = merge_events(&transaction, &batch.events, &mut counts)?;
        let items = merge_items(&transaction, &batch.items, &events, &mut counts)?;
        set_event_keys(&transaction, &batch.events, &events, &items)?;
        merge_tags(&transaction, &batch.tags, &items, &mut counts)?;
        transaction.commit()?;
        Ok(counts)
    }
}

/// What the mapping table says about a Shotwell event: `None` if it was
/// never imported, `Some(None)` if it was and Glister has deleted it since.
type Mapped = Option<Option<i64>>;

fn merge_events(
    transaction: &Transaction<'_>,
    events: &[ShotwellEvent],
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<HashMap<i64, EventId>> {
    let mut lookup =
        transaction.prepare("SELECT event_id FROM shotwell_events WHERE shotwell_id = ?1")?;
    let mut update = transaction.prepare("UPDATE events SET name = ?2 WHERE id = ?1")?;
    let mut insert = transaction.prepare("INSERT INTO events (name) VALUES (?1)")?;
    let mut remember = transaction
        .prepare("INSERT INTO shotwell_events (shotwell_id, event_id) VALUES (?1, ?2)")?;
    let mut merged = HashMap::with_capacity(events.len());
    for event in events {
        let mapped: Mapped = lookup.query_row([event.id], |row| row.get(0)).optional()?;
        let id = match mapped {
            Some(Some(id)) => {
                update.execute(params![id, event.name])?;
                counts.events_updated += 1;
                id
            }
            Some(None) => {
                counts.events_deleted_in_glister += 1;
                continue;
            }
            None => {
                insert.execute([&event.name])?;
                let id = transaction.last_insert_rowid();
                remember.execute([event.id, id])?;
                counts.events_inserted += 1;
                id
            }
        };
        merged.insert(
            event.id,
            EventId::new(id).expect("SQLite rowids are positive"),
        );
    }
    Ok(merged)
}

fn merge_items(
    transaction: &Transaction<'_>,
    items: &[ShotwellItem],
    events: &HashMap<i64, EventId>,
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<HashMap<ShotwellSourceId, MediaItemId>> {
    // The mapped item (NULL once Glister deleted it) and the Shotwell path
    // recorded when the row was imported.
    let mut lookup = transaction.prepare(
        "SELECT item_id, shotwell_path FROM shotwell_items \
         WHERE shotwell_kind = ?1 AND shotwell_id = ?2",
    )?;
    let mut path_taken = transaction
        .prepare("SELECT EXISTS (SELECT 1 FROM media_items WHERE relative_path = ?1)")?;
    let mut update_item = transaction.prepare(
        "UPDATE media_items SET \
            imported_at_unix = ?2, favourite = ?3, \
            trashed_at_unix = CASE WHEN ?4 IS NULL THEN NULL \
                                   ELSE COALESCE(trashed_at_unix, ?4) END, \
            title = ?5, comment = ?6, event_id = ?7, orientation = ?8 \
         WHERE id = ?1",
    )?;
    // Shotwell's view of the file, until Glister has read the file itself.
    let mut update_file_facts = transaction.prepare(
        "UPDATE media_items SET \
            file_size = ?2, mime_type = ?3, captured_local = ?4, captured_utc_offset = ?5, \
            width = ?6, height = ?7, video_duration_ms = ?8, \
            latitude = COALESCE(?9, latitude), longitude = COALESCE(?10, longitude) \
         WHERE id = ?1 AND file_facts_read = 0",
    )?;
    let mut remember = transaction.prepare(
        "INSERT INTO shotwell_items \
            (shotwell_kind, shotwell_id, item_id, shotwell_path, flags, rating, \
             transformations, editable_path) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (shotwell_kind, shotwell_id) DO UPDATE SET \
            item_id = excluded.item_id, shotwell_path = excluded.shotwell_path, \
            flags = excluded.flags, rating = excluded.rating, \
            transformations = excluded.transformations, \
            editable_path = excluded.editable_path",
    )?;
    let mut merged = HashMap::with_capacity(items.len());
    for shotwell in items {
        let source = shotwell.source;
        let event = shotwell
            .shotwell_event
            .and_then(|shotwell_event| events.get(&shotwell_event).copied());
        let shotwell_path = shotwell.shotwell_path.as_os_str().as_bytes();
        let mapped: Option<(Option<i64>, Vec<u8>)> = lookup
            .query_row(params![kind_to_db(source.kind), source.id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        // A recorded path that differs means Shotwell reused the id for
        // another file: that row is new.
        let mapped = mapped
            .filter(|(_, recorded)| recorded == shotwell_path)
            .map(|(item_id, _)| item_id);
        let id = match mapped {
            Some(Some(id)) => {
                let item = &shotwell.item;
                let location = item.facts.location;
                update_item.execute(params![
                    id,
                    item.imported_at_unix,
                    item.favourite,
                    item.trashed_at_unix,
                    item.title,
                    item.comment,
                    event.map(EventId::get),
                    item.orientation.exif(),
                ])?;
                update_file_facts.execute(params![
                    id,
                    item.file_size as i64,
                    item.mime_type,
                    item.captured.map(|captured| captured.local.seconds()),
                    item.captured
                        .and_then(|captured| captured.utc_offset)
                        .map(UtcOffset::seconds),
                    item.pixel_size.map(PixelSize::width),
                    item.pixel_size.map(PixelSize::height),
                    item.video_duration
                        .map(|duration| duration.as_millis() as i64),
                    location.map(|location| location.latitude),
                    location.map(|location| location.longitude),
                ])?;
                counts.items_updated += 1;
                MediaItemId::new(id).expect("SQLite rowids are positive")
            }
            Some(None) => {
                counts.items_deleted_in_glister += 1;
                continue;
            }
            None => {
                if path_taken.query_row([path_to_db(&shotwell.item.path)], |row| row.get(0))? {
                    counts.items_path_taken += 1;
                    continue;
                }
                let item = MediaItem {
                    event,
                    ..shotwell.item.clone()
                };
                counts.items_inserted += 1;
                insert_item(transaction, &item)?
            }
        };
        remember.execute(params![
            kind_to_db(source.kind),
            source.id,
            id.get(),
            shotwell_path,
            shotwell.flags,
            shotwell.rating,
            shotwell.transformations,
            shotwell
                .editable_path
                .as_ref()
                .map(|path| path.as_os_str().as_bytes()),
        ])?;
        merged.insert(source, id);
    }
    Ok(merged)
}

fn set_event_keys(
    transaction: &Transaction<'_>,
    events: &[ShotwellEvent],
    merged_events: &HashMap<i64, EventId>,
    items: &HashMap<ShotwellSourceId, MediaItemId>,
) -> rusqlite::Result<()> {
    let mut update = transaction.prepare("UPDATE events SET key_item_id = ?2 WHERE id = ?1")?;
    for event in events {
        if let Some(id) = merged_events.get(&event.id) {
            let key = event.key.and_then(|key| items.get(&key).copied());
            update.execute(params![id.get(), key.map(MediaItemId::get)])?;
        }
    }
    Ok(())
}

fn merge_tags(
    transaction: &Transaction<'_>,
    tags: &[ShotwellTag],
    items: &HashMap<ShotwellSourceId, MediaItemId>,
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<()> {
    let mut create =
        transaction.prepare("INSERT INTO tags (name) VALUES (?1) ON CONFLICT (name) DO NOTHING")?;
    let mut lookup = transaction.prepare("SELECT id FROM tags WHERE name = ?1")?;
    let mut link = transaction.prepare(
        "INSERT INTO item_tags (tag_id, item_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
    )?;
    for tag in tags {
        counts.tags_created += create.execute([&tag.name])? as u32;
        let id: i64 = lookup.query_row([&tag.name], |row| row.get(0))?;
        for member in &tag.members {
            if let Some(item) = items.get(member) {
                counts.tag_links_added += link.execute([id, item.get()])? as u32;
            }
        }
    }
    Ok(())
}
