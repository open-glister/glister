// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tags: labels the user puts on items, in a tree. A tag sits at the top
//! or under another tag, and its name is unique among the tags beside it.
//! Deleting a tag never deletes its items.
//!
//! A change to an item's tags marks it changed by the user: its XMP
//! sidecar mirrors all its tags from then on, and its other edited values
//! (see [`crate::sidecars`]). Undoing the change takes what it added back
//! out of the sidecar; the item's other tags stay there.
//!
//! Each change is one call over a set of items, in one transaction, and
//! returns what it changed, so that it can be undone exactly. A deleted
//! tag comes back with its id, name, place, the tags under it and their
//! items ([`LibraryStore::restore_tags`]).
//!
//! A tag's page and count show the items that carry that tag itself: a
//! tag's items are not its sub-tags' (Shotwell gives the parent tags their
//! children's items itself).

use std::collections::HashMap;

use glister_domain::{MediaItemId, Tag, TagId};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    LibraryStore, SidecarKeywords, StoreError, StoreResult,
    codec::{id_from_db, optional_id_from_db},
    items::id_array,
    sidecars::mirror,
};

/// A tag as the sidebar lists it, with the number of items not in the
/// Trash that carry it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TagSummary {
    pub id: TagId,
    pub parent: Option<TagId>,
    pub name: String,
    pub item_count: u32,
}

/// A deleted tag as it was: what brings it back.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeletedTag {
    pub id: TagId,
    pub tag: Tag,
    /// The items that carried it, those in the Trash included.
    pub items: Vec<MediaItemId>,
    /// The Shotwell names that mapped to it, so a later import finds it
    /// again once it is back.
    pub shotwell_names: Vec<String>,
}

/// Fails with [`StoreError::UnknownTag`] unless `tag` exists.
fn check_tag(transaction: &Transaction<'_>, tag: TagId) -> StoreResult<()> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM tags WHERE id = ?1)",
        [tag.get()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::UnknownTag(tag))
    }
}

/// Fails unless `name` can name a tag under `parent` other than `tag`: it
/// must hold something, and no other tag beside it may have it. The user
/// interface refuses more in a name the user types (`|`, which other
/// programs read as a level); a name the library holds already, imported
/// or undone, needs only these.
fn check_name(
    transaction: &Transaction<'_>,
    parent: Option<TagId>,
    name: &str,
    tag: Option<TagId>,
) -> StoreResult<()> {
    if name.trim().is_empty() {
        return Err(StoreError::InvalidTagName(name.to_owned()));
    }
    let taken: Option<i64> = transaction
        .query_row(
            "SELECT id FROM tags WHERE parent_id IS ?1 AND name = ?2 AND id IS NOT ?3",
            params![parent.map(TagId::get), name, tag.map(TagId::get)],
            |row| row.get(0),
        )
        .optional()?;
    match taken {
        Some(_) => Err(StoreError::TagExists(name.to_owned())),
        None => Ok(()),
    }
}

/// Puts `tag` on those of `items` still in the library that do not carry
/// it yet, whose sidecars then mirror their tags. Returns those.
fn add_items(
    transaction: &Transaction<'_>,
    tag: TagId,
    items: &[MediaItemId],
) -> StoreResult<Vec<MediaItemId>> {
    let mut statement = transaction.prepare_cached(
        "INSERT INTO item_tags (tag_id, item_id) \
         SELECT ?1, id FROM media_items WHERE id IN rarray(?2) \
         ON CONFLICT DO NOTHING \
         RETURNING item_id",
    )?;
    let added = statement
        .query_map(params![tag.get(), id_array(items)], |row| {
            id_from_db(row, 0, MediaItemId::new)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    mirror(transaction, &added)?;
    Ok(added)
}

impl LibraryStore {
    /// A new tag, carried by `items`, in one transaction. Its id is never
    /// used again once it is deleted.
    pub fn create_tag(&mut self, tag: &Tag, items: &[MediaItemId]) -> StoreResult<TagId> {
        let transaction = self.connection.transaction()?;
        if let Some(parent) = tag.parent {
            check_tag(&transaction, parent)?;
        }
        check_name(&transaction, tag.parent, &tag.name, None)?;
        transaction.execute(
            "INSERT INTO tags (parent_id, name) VALUES (?1, ?2)",
            params![tag.parent.map(TagId::get), tag.name],
        )?;
        let id = TagId::new(transaction.last_insert_rowid()).expect("SQLite rowids are positive");
        add_items(&transaction, id, items)?;
        transaction.commit()?;
        Ok(id)
    }

    /// Renames `tag`; it stays where it is, with its items, whose sidecars
    /// then mirror their tags.
    pub fn rename_tag(&mut self, tag: TagId, name: &str) -> StoreResult<()> {
        let transaction = self.connection.transaction()?;
        let parent: Option<Option<i64>> = transaction
            .query_row(
                "SELECT parent_id FROM tags WHERE id = ?1",
                [tag.get()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(parent) = parent else {
            return Err(StoreError::UnknownTag(tag));
        };
        check_name(&transaction, parent.and_then(TagId::new), name, Some(tag))?;
        transaction.execute(
            "UPDATE tags SET name = ?2 WHERE id = ?1",
            params![tag.get(), name],
        )?;
        // The paths of its items' tags change, and those of the items of
        // the tags under it.
        transaction.execute(
            "WITH RECURSIVE below (id) AS ( \
                 SELECT ?1 \
                 UNION ALL \
                 SELECT t.id FROM tags AS t JOIN below AS b ON t.parent_id = b.id) \
             UPDATE media_items SET sidecar_mirror = 1 \
             WHERE sidecar_mirror = 0 \
               AND id IN (SELECT item_id FROM item_tags WHERE tag_id IN below)",
            [tag.get()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Deletes `tag` and the tags under it. Their items stay in the
    /// library, and their sidecars mirror their tags. Returns them all as
    /// they were, each tag after the one it sits under.
    pub fn delete_tag(&mut self, tag: TagId) -> StoreResult<Vec<DeletedTag>> {
        let transaction = self.connection.transaction()?;
        check_tag(&transaction, tag)?;
        let mut deleted: Vec<DeletedTag> = {
            let mut statement = transaction.prepare_cached(
                "WITH RECURSIVE below (id, depth) AS ( \
                     SELECT ?1, 0 \
                     UNION ALL \
                     SELECT t.id, b.depth + 1 FROM tags AS t JOIN below AS b ON t.parent_id = b.id) \
                 SELECT t.id, t.parent_id, t.name FROM below AS b JOIN tags AS t ON t.id = b.id \
                 ORDER BY b.depth, t.id",
            )?;
            statement
                .query_map([tag.get()], |row| {
                    Ok(DeletedTag {
                        id: id_from_db(row, 0, TagId::new)?,
                        tag: Tag {
                            parent: optional_id_from_db(row, 1, TagId::new)?,
                            name: row.get(2)?,
                        },
                        items: Vec::new(),
                        shotwell_names: Vec::new(),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?
        };
        let index: HashMap<TagId, usize> = deleted
            .iter()
            .enumerate()
            .map(|(index, deleted)| (deleted.id, index))
            .collect();
        let ids = std::rc::Rc::new(
            deleted
                .iter()
                .map(|deleted| rusqlite::types::Value::from(deleted.id.get()))
                .collect::<Vec<_>>(),
        );
        {
            let mut statement = transaction.prepare_cached(
                "SELECT tag_id, item_id FROM item_tags WHERE tag_id IN rarray(?1) \
                 ORDER BY tag_id, item_id",
            )?;
            let mut rows = statement.query([std::rc::Rc::clone(&ids)])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, TagId::new)?;
                deleted[index[&id]]
                    .items
                    .push(id_from_db(row, 1, MediaItemId::new)?);
            }
            let mut statement = transaction.prepare_cached(
                "SELECT tag_id, name FROM shotwell_tags WHERE tag_id IN rarray(?1) \
                 ORDER BY tag_id, name",
            )?;
            let mut rows = statement.query([std::rc::Rc::clone(&ids)])?;
            while let Some(row) = rows.next()? {
                let id = id_from_db(row, 0, TagId::new)?;
                deleted[index[&id]].shotwell_names.push(row.get(1)?);
            }
        }
        for deleted in &deleted {
            mirror(&transaction, &deleted.items)?;
        }
        // The tags under it, and every membership, go with it; the
        // Shotwell names that mapped to them map to nothing.
        transaction.execute("DELETE FROM tags WHERE id = ?1", [tag.get()])?;
        transaction.commit()?;
        Ok(deleted)
    }

    /// Brings back the deleted `tags`, as [`LibraryStore::delete_tag`]
    /// returned them, each with its id, name and place, carried by those of
    /// its items still in the library, in one transaction: what undoes a
    /// deletion. Ids are never reused, so theirs are free unless the tags
    /// were restored already, which fails, as does a tag of the same name
    /// made beside one meanwhile. Returns the items that carry them again.
    pub fn restore_tags(&mut self, tags: &[DeletedTag]) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        let mut restored = Vec::new();
        for deleted in tags {
            check_name(
                &transaction,
                deleted.tag.parent,
                &deleted.tag.name,
                Some(deleted.id),
            )?;
            transaction.execute(
                "INSERT INTO tags (id, parent_id, name) VALUES (?1, ?2, ?3)",
                params![
                    deleted.id.get(),
                    deleted.tag.parent.map(TagId::get),
                    deleted.tag.name
                ],
            )?;
            restored.extend(add_items(&transaction, deleted.id, &deleted.items)?);
            // Unless an import made the tag again meanwhile.
            let mut map = transaction.prepare_cached(
                "UPDATE shotwell_tags SET tag_id = ?1 WHERE name = ?2 AND tag_id IS NULL",
            )?;
            for name in &deleted.shotwell_names {
                map.execute(params![deleted.id.get(), name])?;
            }
        }
        transaction.commit()?;
        restored.sort_unstable();
        restored.dedup();
        Ok(restored)
    }

    /// Puts `tag` on `items`. Returns those that did not carry it yet.
    pub fn add_tag(&mut self, tag: TagId, items: &[MediaItemId]) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        check_tag(&transaction, tag)?;
        let added = add_items(&transaction, tag, items)?;
        transaction.commit()?;
        Ok(added)
    }

    /// Takes `tag` off `items`; they stay in the library, and keep the
    /// tags under it. Returns those that carried it, whose sidecars then
    /// mirror their tags.
    pub fn remove_tag(
        &mut self,
        tag: TagId,
        items: &[MediaItemId],
    ) -> StoreResult<Vec<MediaItemId>> {
        let transaction = self.connection.transaction()?;
        check_tag(&transaction, tag)?;
        let removed = {
            let mut statement = transaction.prepare_cached(
                "DELETE FROM item_tags WHERE tag_id = ?1 AND item_id IN rarray(?2) \
                 RETURNING item_id",
            )?;
            statement
                .query_map(params![tag.get(), id_array(items)], |row| {
                    id_from_db(row, 0, MediaItemId::new)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        mirror(&transaction, &removed)?;
        transaction.commit()?;
        Ok(removed)
    }

    /// Every tag with its item count, as a tree read from the top: each
    /// tag followed by those under it, tags beside each other by name.
    pub fn tags(&self) -> StoreResult<Vec<TagSummary>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT t.id, t.parent_id, t.name, COUNT(m.id) \
             FROM tags AS t \
             LEFT JOIN item_tags AS it ON it.tag_id = t.id \
             LEFT JOIN media_items AS m ON m.id = it.item_id AND m.trashed_at_unix IS NULL \
             GROUP BY t.id",
        )?;
        let tags = statement
            .query_map([], |row| {
                Ok(TagSummary {
                    id: id_from_db(row, 0, TagId::new)?,
                    parent: optional_id_from_db(row, 1, TagId::new)?,
                    name: row.get(2)?,
                    item_count: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tree_order(tags))
    }

    /// The items carrying `tag` not in the Trash, in timeline order: newest
    /// first. Empty for a tag that does not exist.
    pub fn tag_items(&self, tag: TagId) -> StoreResult<Vec<MediaItemId>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT m.id FROM item_tags AS it \
             JOIN media_items AS m ON m.id = it.item_id \
             WHERE it.tag_id = ?1 AND m.trashed_at_unix IS NULL \
             ORDER BY COALESCE(m.captured_local, m.imported_at_unix) DESC, m.id DESC",
        )?;
        let items = statement
            .query_map([tag.get()], |row| id_from_db(row, 0, MediaItemId::new))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(items)
    }

    /// How many items carry `tag` or a tag under it, those in the Trash
    /// included: those deleting it takes it off.
    pub fn tagged_count(&self, tag: TagId) -> StoreResult<u32> {
        Ok(self.connection.query_row(
            "WITH RECURSIVE below (id) AS ( \
                 SELECT ?1 \
                 UNION ALL \
                 SELECT t.id FROM tags AS t JOIN below AS b ON t.parent_id = b.id) \
             SELECT COUNT(DISTINCT it.item_id) FROM below AS b \
             JOIN item_tags AS it ON it.tag_id = b.id",
            [tag.get()],
            |row| row.get(0),
        )?)
    }

    /// The names of the tags `item` carries, by name.
    pub fn item_tag_names(&self, item: MediaItemId) -> StoreResult<Vec<String>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT t.name FROM item_tags AS it JOIN tags AS t ON t.id = it.tag_id \
             WHERE it.item_id = ?1 \
             ORDER BY t.name COLLATE NOCASE, t.id",
        )?;
        let names = statement
            .query_map([item.get()], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(names)
    }

    /// The keywords of the tags of `items`, by item, in one query: each
    /// tag's name and its path from the top, as a sidecar holds them. An
    /// item without tags is left out.
    pub fn tag_keywords(
        &self,
        items: &[MediaItemId],
    ) -> StoreResult<HashMap<MediaItemId, SidecarKeywords>> {
        let mut statement = self.connection.prepare_cached(
            "WITH RECURSIVE \
             paths (id, path) AS ( \
                 SELECT id, name FROM tags WHERE parent_id IS NULL \
                 UNION ALL \
                 SELECT tags.id, paths.path || '|' || tags.name \
                 FROM tags JOIN paths ON tags.parent_id = paths.id) \
             SELECT item_tags.item_id, tags.name, paths.path \
             FROM item_tags \
             JOIN tags ON tags.id = item_tags.tag_id \
             JOIN paths ON paths.id = item_tags.tag_id \
             WHERE item_tags.item_id IN rarray(?1)",
        )?;
        let mut rows = statement.query([id_array(items)])?;
        let mut keywords: HashMap<MediaItemId, SidecarKeywords> = HashMap::new();
        while let Some(row) = rows.next()? {
            let item = keywords
                .entry(id_from_db(row, 0, MediaItemId::new)?)
                .or_default();
            item.names.push(row.get(1)?);
            item.paths.push(row.get(2)?);
        }
        for item in keywords.values_mut() {
            // Two tags in different places may share a name.
            item.names.sort();
            item.names.dedup();
            item.paths.sort();
        }
        Ok(keywords)
    }
}

/// `tags` as a tree read from the top: each tag followed by those under
/// it, tags beside each other by name, ignoring case.
fn tree_order(tags: Vec<TagSummary>) -> Vec<TagSummary> {
    let mut children: HashMap<Option<TagId>, Vec<TagSummary>> = HashMap::new();
    for tag in tags {
        children.entry(tag.parent).or_default().push(tag);
    }
    for siblings in children.values_mut() {
        siblings.sort_by_cached_key(|tag| (tag.name.to_lowercase(), tag.id));
    }
    let mut ordered = Vec::new();
    // The tags still to list, the next last: a depth-first walk.
    let mut pending: Vec<TagSummary> = children.remove(&None).unwrap_or_default();
    pending.reverse();
    while let Some(tag) = pending.pop() {
        if let Some(mut below) = children.remove(&Some(tag.id)) {
            below.reverse();
            pending.extend(below);
        }
        ordered.push(tag);
    }
    ordered
}

#[cfg(test)]
mod tests;
