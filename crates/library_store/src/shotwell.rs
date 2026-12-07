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
//!   [`LibraryStore::record_file_facts`]): size, type, pixel size,
//!   duration. A photo's orientation stays Shotwell's: it holds the
//!   rotations made there, until the photo is rotated or edited in
//!   Glister, which is newer than anything Shotwell holds (see
//!   `crate::orientations` and `crate::photo_edits`).
//!   Shotwell does not rotate videos: a video's comes from its file;
//! - the capture time, location, title and comment, once the file was
//!   read: Shotwell's replaces the stored one only where they disagree, and
//!   is then marked as the user's edit (see [`crate::edits`]). A value
//!   Shotwell no longer has is kept;
//! - a capture time set in Glister, which no re-import replaces;
//! - the favourite mark, the hidden state and the Trash, which Glister's
//!   user may change: replaced only where Shotwell's changed since the last
//!   import. An item
//!   newly in Shotwell's trash enters the Trash at the import's time;
//! - the file path, which Glister owns once the item is in the library,
//!   so an item Glister has moved is still matched by its mapping. A
//!   Shotwell row whose Shotwell path differs from the one recorded at its
//!   import is a reused Shotwell id: it is imported as a new item and the
//!   old one is left untouched;
//! - capture facts Shotwell does not record (camera, lens, exposure), and
//!   the location when Shotwell has none;
//! - the time an item entered the Trash, kept while it stays there;
//! - tag memberships: those new in Shotwell since the last import are
//!   added, and none is removed. One the user took off in Glister stays
//!   off. Shotwell's tag paths (`/Places/Paris`) become a tree of tags,
//!   each remembered by its Shotwell name, so a tag renamed in Glister is
//!   still the one a new import finds;
//! - items and events deleted in Glister, which stay deleted.

use std::{
    collections::HashMap,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use glister_domain::{EventId, GeoPoint, MediaItem, MediaItemId, MediaKind, PixelSize};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{
        described_columns, described_from_row, insert_item, kind_to_db, path_to_db, write_described,
    },
    edits::{Described, ShotwellFacts, apply_shotwell},
    file_facts::ensure_library_root,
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
    /// Shotwell's `exposure_time`, verbatim: a later import compares it,
    /// not `item`'s wall-clock time, which depends on the zone it was
    /// read in.
    pub exposure_time: Option<i64>,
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
#[derive(Clone, Debug, PartialEq)]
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
    /// Merge `batch` relative to `root` in one transaction. The first
    /// batch to insert or update items records the root their paths resolve against.
    pub fn merge_shotwell(
        &mut self,
        batch: &ShotwellBatch,
        root: &Path,
    ) -> StoreResult<ShotwellMergeCounts> {
        let mut counts = ShotwellMergeCounts::default();
        let transaction = self.connection.transaction()?;
        let events = merge_events(&transaction, &batch.events, &mut counts)?;
        let items = merge_items(&transaction, batch, &events, &mut counts)?;
        set_event_keys(&transaction, &batch.events, &events, &items)?;
        merge_tags(&transaction, &batch.tags, &items, &mut counts)?;
        ensure_library_root(&transaction, root, !items.is_empty())?;
        transaction.commit()?;
        Ok(counts)
    }
}

/// What the mapping table says about a Shotwell item or event: `None` if it was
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

/// What an earlier import recorded of a Shotwell item.
struct LastImport {
    /// The mapped item, or `None` once Glister deleted it.
    item_id: Option<i64>,
    /// Whether Shotwell marked it a favourite, had it in its trash, and
    /// hid it.
    favourite: bool,
    trashed: bool,
    hidden: bool,
    /// Its describing facts, unless imported before they were recorded.
    facts: Option<ShotwellFacts>,
}

fn last_import(row: &rusqlite::Row<'_>) -> rusqlite::Result<LastImport> {
    let described: bool = row.get(3)?;
    let facts = if described {
        let latitude: Option<f64> = row.get(5)?;
        let longitude: Option<f64> = row.get(6)?;
        Some(ShotwellFacts {
            exposure_time: row.get(4)?,
            location: latitude
                .zip(longitude)
                .and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
            title: row.get(7)?,
            comment: row.get(8)?,
        })
    } else {
        None
    };
    Ok(LastImport {
        item_id: row.get(0)?,
        favourite: row.get(1)?,
        trashed: row.get(2)?,
        hidden: row.get(9)?,
        facts,
    })
}

fn merge_items(
    transaction: &Transaction<'_>,
    batch: &ShotwellBatch,
    events: &HashMap<i64, EventId>,
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<HashMap<ShotwellSourceId, MediaItemId>> {
    let items = &batch.items;
    let mut lookup = transaction.prepare(
        "SELECT item_id, favourite, trashed, described, exposure_time, latitude, longitude, \
                title, comment, hidden \
         FROM shotwell_items \
         WHERE shotwell_kind = ?1 AND shotwell_id = ?2 AND shotwell_path = ?3",
    )?;
    let mut path_taken = transaction
        .prepare("SELECT EXISTS (SELECT 1 FROM media_items WHERE relative_path = ?1)")?;
    let mut update_item = transaction.prepare(
        "UPDATE media_items SET \
            imported_at_unix = ?2, \
            favourite = CASE WHEN ?3 = ?7 THEN favourite ELSE ?3 END, \
            trashed_at_unix = CASE WHEN (?4 IS NOT NULL) = ?8 THEN trashed_at_unix \
                                   WHEN ?4 IS NULL THEN NULL \
                                   ELSE COALESCE(trashed_at_unix, ?4) END, \
            hidden = CASE WHEN ?10 = ?11 THEN hidden ELSE ?10 END, \
            event_id = ?5, import_batch = ?9, \
            orientation = CASE WHEN kind = 0 AND edited & ?12 = 0 \
                                    AND NOT EXISTS (SELECT 1 FROM photo_edits g \
                                        WHERE g.item_id = ?1 AND g.transformations IS NOT NULL) \
                               THEN ?6 ELSE orientation END \
         WHERE id = ?1",
    )?;
    let mut stored = transaction.prepare(concat!(
        "SELECT file_facts_read, ",
        described_columns!(),
        " FROM media_items WHERE id = ?1"
    ))?;
    // Shotwell's view of the file, until Glister has read the file itself.
    let mut update_file_facts = transaction.prepare(
        "UPDATE media_items SET \
            file_size = ?2, mime_type = ?3, width = ?4, height = ?5, video_duration_ms = ?6 \
         WHERE id = ?1",
    )?;
    let mut compare_again =
        transaction.prepare("UPDATE media_items SET file_facts_read = 0 WHERE id = ?1")?;
    let mut remember = transaction.prepare(
        "INSERT INTO shotwell_items \
            (shotwell_kind, shotwell_id, item_id, shotwell_path, flags, rating, \
             transformations, editable_path, favourite, trashed, described, exposure_time, \
             latitude, longitude, title, comment, hidden) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?12, ?13, ?14, ?15, ?16) \
         ON CONFLICT (shotwell_kind, shotwell_id, shotwell_path) DO UPDATE SET \
            flags = excluded.flags, rating = excluded.rating, \
            transformations = excluded.transformations, \
            editable_path = excluded.editable_path, favourite = excluded.favourite, \
            trashed = excluded.trashed, described = 1, \
            exposure_time = excluded.exposure_time, latitude = excluded.latitude, \
            longitude = excluded.longitude, title = excluded.title, \
            comment = excluded.comment, hidden = excluded.hidden",
    )?;
    let mut merged = HashMap::with_capacity(items.len());
    for shotwell in items {
        let source = shotwell.source;
        let event = shotwell
            .shotwell_event
            .and_then(|shotwell_event| events.get(&shotwell_event).copied());
        let shotwell_path = shotwell.shotwell_path.as_os_str().as_bytes();
        let item = &shotwell.item;
        let now = ShotwellFacts {
            exposure_time: shotwell.exposure_time,
            location: item.facts.location,
            title: item.title.clone(),
            comment: item.comment.clone(),
        };
        let mapped = lookup
            .query_row(
                params![kind_to_db(source.kind), source.id, shotwell_path],
                last_import,
            )
            .optional()?;
        let id = match mapped {
            Some(LastImport {
                item_id: Some(id),
                favourite: was_favourite,
                trashed: was_trashed,
                hidden: was_hidden,
                facts: last,
            }) => {
                update_item.execute(params![
                    id,
                    item.imported_at_unix,
                    item.favourite,
                    item.trashed_at_unix,
                    event.map(EventId::get),
                    item.orientation.exif(),
                    was_favourite,
                    was_trashed,
                    item.import_batch,
                    item.hidden,
                    was_hidden,
                    EditedFacts::ORIENTATION.bits(),
                ])?;
                let (read, described, edited) = stored.query_row([id], |row| {
                    let (described, edited) = described_from_row(row, 1)?;
                    Ok((row.get::<_, bool>(0)?, described, edited))
                })?;
                let id = MediaItemId::new(id).expect("SQLite rowids are positive");
                let incoming = Described {
                    captured: item.captured,
                    location: item.facts.location,
                    title: item.title.clone(),
                    comment: item.comment.clone(),
                };
                let (described, edited, again) =
                    apply_shotwell(described, edited, incoming, &now, last.as_ref());
                write_described(transaction, id, &described, edited)?;
                if !read {
                    update_file_facts.execute(params![
                        id.get(),
                        item.file_size as i64,
                        item.mime_type,
                        item.pixel_size.map(PixelSize::width),
                        item.pixel_size.map(PixelSize::height),
                        item.video_duration
                            .map(|duration| duration.as_millis() as i64),
                    ])?;
                } else if again {
                    // The file's next read compares it with Shotwell's new
                    // values, as after the first import.
                    compare_again.execute([id.get()])?;
                }
                counts.items_updated += 1;
                id
            }
            Some(LastImport { item_id: None, .. }) => {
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
            shotwell.item.favourite,
            shotwell.item.trashed_at_unix.is_some(),
            now.exposure_time,
            now.location.map(|location| location.latitude),
            now.location.map(|location| location.longitude),
            now.title,
            now.comment,
            shotwell.item.hidden,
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

/// Adds each tag's members to it. A membership new in Shotwell since the
/// last import is added to the item too; one imported before is not again,
/// so a tag the user took off an item in Glister stays off. A tag the user
/// deleted is made again with all its members, as a tag new in Shotwell.
fn merge_tags(
    transaction: &Transaction<'_>,
    tags: &[ShotwellTag],
    items: &HashMap<ShotwellSourceId, MediaItemId>,
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<()> {
    let mut imported = transaction.prepare(
        "INSERT INTO shotwell_item_tags (item_id, name) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
    )?;
    let mut link = transaction.prepare(
        "INSERT INTO item_tags (tag_id, item_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
    )?;
    for tag in tags {
        // A tag without a name is none here: the rest is imported.
        if tag.name.is_empty() {
            continue;
        }
        let (id, made) = shotwell_tag(transaction, &tag.name, counts)?;
        for member in &tag.members {
            if let Some(item) = items.get(member)
                && (imported.execute(params![item.get(), tag.name])? > 0 || made)
            {
                counts.tag_links_added += link.execute([id, item.get()])? as u32;
            }
        }
    }
    Ok(())
}

/// The levels of the tag Shotwell names `name`. Shotwell names a tag in a
/// tree by its path (`/Places/Paris`): it is the tag "Paris" under the tag
/// "Places". Empty levels are skipped; a name with no level (`/`), or not
/// starting with `/`, is one level, the name itself.
pub(crate) fn shotwell_levels(name: &str) -> Vec<&str> {
    match name.strip_prefix('/') {
        Some(path) if path.split('/').any(|level| !level.is_empty()) => {
            path.split('/').filter(|level| !level.is_empty()).collect()
        }
        _ => vec![name],
    }
}

/// The tag Shotwell names `name`, and whether it was made or found by name
/// rather than by its mapping (`shotwell_tags`). Each level is the tag
/// mapped to its Shotwell name, even renamed in Glister; one never mapped,
/// or whose tag was deleted, is found by name under the level above, or
/// created, and mapped.
fn shotwell_tag(
    transaction: &Transaction<'_>,
    name: &str,
    counts: &mut ShotwellMergeCounts,
) -> rusqlite::Result<(i64, bool)> {
    let levels = shotwell_levels(name);
    let mut mapped =
        transaction.prepare_cached("SELECT tag_id FROM shotwell_tags WHERE name = ?1")?;
    let mut create = transaction.prepare_cached(
        "INSERT INTO tags (parent_id, name) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
    )?;
    let mut find =
        transaction.prepare_cached("SELECT id FROM tags WHERE parent_id IS ?1 AND name = ?2")?;
    let mut map = transaction.prepare_cached(
        "INSERT INTO shotwell_tags (name, path, tag_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT DO UPDATE SET tag_id = excluded.tag_id",
    )?;
    // The tag of the level reached: in the end, the one named.
    let mut tag: Option<i64> = None;
    let mut made = false;
    for (depth, level) in levels.iter().enumerate() {
        let above = &levels[..=depth];
        // The last level is the tag Shotwell names; the others, its path
        // that far.
        let key = if depth + 1 == levels.len() {
            name.to_owned()
        } else {
            format!("/{}", above.join("/"))
        };
        let known: Option<i64> = mapped
            .query_row([&key], |row| row.get(0))
            .optional()?
            .flatten();
        made = known.is_none();
        tag = Some(match known {
            Some(known) => known,
            None => {
                counts.tags_created += create.execute(params![tag, level])? as u32;
                let found = find.query_row(params![tag, level], |row| row.get(0))?;
                map.execute(params![key, above.join("|"), found])?;
                found
            }
        });
    }
    // `levels` is never empty.
    Ok((tag.ok_or(rusqlite::Error::QueryReturnedNoRows)?, made))
}
