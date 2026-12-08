// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Adding a library described by another program.
//!
//! Whoever reads the other program's library hands the result here as one
//! [`LibraryImport`], in Glister's own terms, added in one transaction.
//! Nothing is kept of where it came from: what it adds is the library's,
//! as if made in Glister.
//!
//! - An item whose path the library already holds is left as it is, with
//!   everything about it: importing again adds only what is new.
//! - An item's values are the other program's, until its file is read
//!   (`crate::file_facts`): the file's then replace those that describe
//!   the file (size, type, pixel size, duration), and the others stay
//!   where they differ from the file's, as the user's corrections.
//! - A photo's edits are Glister's from then on, and so is the
//!   orientation of a photo the user rotated there: both are mirrored to
//!   its sidecar, as after a change made in Glister.
//! - An event or a tag is added with the first of its items that is, a
//!   tag with the levels above it, and each is given to the items added
//!   only: one without any item added is left out.

use std::path::Path;

use glister_domain::{EventId, MediaItem, MediaItemId, MediaKind};
use rusqlite::{Transaction, params};

use crate::{
    EditedFacts, LibraryStore, StoreResult,
    codec::{insert_item, path_to_db},
    file_facts::ensure_library_root,
    photo_edits::write_edits,
};

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedItem {
    /// The item as the other program describes it. Its `event` is
    /// ignored: [`Self::event`] decides it.
    pub item: MediaItem,
    /// Its event, among [`LibraryImport::events`].
    pub event: Option<usize>,
    /// A photo's edits, as Glister's text (`glister_edits`), if any.
    pub edits: Option<String>,
    /// Whether the user rotated the photo there: its orientation is then
    /// not its file's, and stays once the file is read.
    pub rotated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedEvent {
    pub name: Option<String>,
    /// Its key item, among [`LibraryImport::items`].
    pub key: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedTag {
    /// Its name, under those of the tags above it, from the top.
    pub path: Vec<String>,
    /// Its items, among [`LibraryImport::items`].
    pub members: Vec<usize>,
}

/// Everything one import adds. Events, key items and members that are
/// not among `events` and `items` are ignored.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryImport {
    pub items: Vec<ImportedItem>,
    pub events: Vec<ImportedEvent>,
    pub tags: Vec<ImportedTag>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImportCounts {
    pub items_added: u32,
    /// Not added: the library already holds the path.
    pub items_already_there: u32,
    pub events_added: u32,
    pub tags_created: u32,
    pub tag_links_added: u32,
}

impl LibraryStore {
    /// Adds `import`, its paths relative to `root`, in one transaction.
    /// The first import to add items records the root their paths resolve
    /// against.
    pub fn import_library(
        &mut self,
        import: &LibraryImport,
        root: &Path,
    ) -> StoreResult<ImportCounts> {
        let mut counts = ImportCounts::default();
        let transaction = self.connection.transaction()?;
        let added = add_items(&transaction, import, &mut counts)?;
        add_tags(&transaction, &import.tags, &added, &mut counts)?;
        ensure_library_root(&transaction, root, counts.items_added > 0)?;
        transaction.commit()?;
        Ok(counts)
    }
}

/// Adds the items the library does not hold, each with its event, edits
/// and rotation. The item added for each of `import.items`, if it was.
fn add_items(
    transaction: &Transaction<'_>,
    import: &LibraryImport,
    counts: &mut ImportCounts,
) -> StoreResult<Vec<Option<MediaItemId>>> {
    let mut held = transaction
        .prepare("SELECT EXISTS (SELECT 1 FROM media_items WHERE relative_path = ?1)")?;
    let mut add_event = transaction.prepare("INSERT INTO events (name) VALUES (?1)")?;
    let mut rotated = transaction
        .prepare("UPDATE media_items SET edited = edited | ?2, sidecar_mirror = 1 WHERE id = ?1")?;
    let mut set_key = transaction.prepare("UPDATE events SET key_item_id = ?2 WHERE id = ?1")?;
    let mut events: Vec<Option<EventId>> = vec![None; import.events.len()];
    let mut added = Vec::with_capacity(import.items.len());
    for imported in &import.items {
        if held.query_row([path_to_db(&imported.item.path)], |row| row.get(0))? {
            counts.items_already_there += 1;
            added.push(None);
            continue;
        }
        let event = match imported
            .event
            .and_then(|index| Some((events.get_mut(index)?, import.events.get(index)?)))
        {
            Some((Some(event), _)) => Some(*event),
            Some((made, event)) => {
                add_event.execute([&event.name])?;
                counts.events_added += 1;
                *made = EventId::new(transaction.last_insert_rowid());
                *made
            }
            None => None,
        };
        let id = insert_item(
            transaction,
            &MediaItem {
                event,
                ..imported.item.clone()
            },
        )?;
        if imported.item.kind == MediaKind::Photo {
            if let Some(edits) = imported.edits.as_deref().filter(|edits| !edits.is_empty()) {
                write_edits(transaction, id, Some(edits))?;
            }
            if imported.rotated {
                rotated.execute(params![id.get(), EditedFacts::ORIENTATION.bits()])?;
            }
        }
        counts.items_added += 1;
        added.push(Some(id));
    }
    for (event, id) in import.events.iter().zip(&events) {
        let key = event.key.and_then(|key| added.get(key).copied().flatten());
        if let (Some(id), Some(key)) = (id, key) {
            set_key.execute(params![id.get(), key.get()])?;
        }
    }
    Ok(added)
}

/// Finds or makes each tag one of its members was added with, level by
/// level, and gives it to those members.
fn add_tags(
    transaction: &Transaction<'_>,
    tags: &[ImportedTag],
    added: &[Option<MediaItemId>],
    counts: &mut ImportCounts,
) -> rusqlite::Result<()> {
    let mut create = transaction
        .prepare("INSERT INTO tags (parent_id, name) VALUES (?1, ?2) ON CONFLICT DO NOTHING")?;
    let mut find =
        transaction.prepare("SELECT id FROM tags WHERE parent_id IS ?1 AND name = ?2")?;
    let mut link = transaction.prepare(
        "INSERT INTO item_tags (tag_id, item_id) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
    )?;
    for tag in tags {
        let members: Vec<MediaItemId> = tag
            .members
            .iter()
            .filter_map(|member| added.get(*member).copied().flatten())
            .collect();
        // A tag without a name is none here: the rest is imported.
        if members.is_empty() || tag.path.is_empty() || tag.path.iter().any(String::is_empty) {
            continue;
        }
        let mut id: Option<i64> = None;
        for level in &tag.path {
            counts.tags_created += create.execute(params![id, level])? as u32;
            id = Some(find.query_row(params![id, level], |row| row.get(0))?);
        }
        for item in members {
            counts.tag_links_added += link.execute(params![id, item.get()])? as u32;
        }
    }
    Ok(())
}
