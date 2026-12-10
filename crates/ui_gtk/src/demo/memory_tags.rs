// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tags kept in memory, for one run: the demo's, and the tests'. They
//! follow the library's rules: a name unique beside its own, a page and a
//! count of a tag's own items, a deletion that takes the tags under it
//! too, and a move that takes away the tags it leaves empty. The Trash is
//! not left out of the counts.

use std::cell::{Cell, RefCell};

use crate::source::{DeletedTag, ItemId, LibraryChange, Tag, TagId, TagPlacement, TagsMoved};

#[derive(Default)]
pub(crate) struct MemoryTags {
    /// Every tag: its id, the tag it sits under, its name.
    tags: RefCell<Vec<(TagId, Option<TagId>, String)>>,
    /// Which items have which tag.
    links: RefCell<Vec<(TagId, ItemId)>>,
    last_id: Cell<u64>,
}

impl MemoryTags {
    /// A new tag named `name` under `parent`, on `items`.
    pub fn create(
        &self,
        name: &str,
        parent: Option<TagId>,
        items: &[ItemId],
    ) -> Result<TagId, String> {
        self.check_name(parent, name)?;
        let id = TagId(self.last_id.get() + 1);
        self.last_id.set(id.0);
        self.tags.borrow_mut().push((id, parent, name.to_owned()));
        self.links
            .borrow_mut()
            .extend(items.iter().map(|item| (id, *item)));
        Ok(id)
    }

    /// Every tag, as a tree: each after its parent, those beside each other
    /// by name.
    pub fn tags(&self) -> Vec<Tag> {
        let mut listed = Vec::new();
        self.list_under(None, &mut listed);
        listed
    }

    fn list_under(&self, parent: Option<TagId>, listed: &mut Vec<Tag>) {
        let mut children: Vec<Tag> = self
            .tags
            .borrow()
            .iter()
            .filter(|(_, above, _)| *above == parent)
            .map(|(id, _, name)| Tag {
                id: *id,
                parent,
                name: name.clone(),
                count: self.items(*id).len() as u32,
            })
            .collect();
        children.sort_by_key(|tag| (tag.name.to_lowercase(), tag.id));
        for tag in children {
            let id = tag.id;
            listed.push(tag);
            self.list_under(Some(id), listed);
        }
    }

    /// The items of `tag`, without its sub-tags'.
    pub fn items(&self, tag: TagId) -> Vec<ItemId> {
        self.links
            .borrow()
            .iter()
            .filter(|(known, _)| *known == tag)
            .map(|(_, item)| *item)
            .collect()
    }

    /// Every tag with its path from the top, its names in lower case and
    /// one per line: "places\nparis".
    pub fn lowercase_paths(&self) -> Vec<(TagId, String)> {
        let tags = self.tags.borrow();
        tags.iter()
            .map(|(id, parent, name)| {
                let mut path = vec![name.to_lowercase()];
                let mut parent = *parent;
                while let Some((_, above, name)) =
                    parent.and_then(|parent| tags.iter().find(|(id, _, _)| *id == parent))
                {
                    path.push(name.to_lowercase());
                    parent = *above;
                }
                path.reverse();
                (*id, path.join("\n"))
            })
            .collect()
    }

    /// How many items have `tag` or one under it.
    pub fn tagged_count(&self, tag: TagId) -> u32 {
        self.subtree_items(tag).len() as u32
    }

    /// The names of the tags of `item`, by name.
    pub fn names(&self, item: ItemId) -> Vec<String> {
        let tags = self.tags.borrow();
        let mut names: Vec<String> = self
            .links
            .borrow()
            .iter()
            .filter(|(_, known)| *known == item)
            .filter_map(|(tag, _)| tags.iter().find(|(id, _, _)| id == tag))
            .map(|(_, _, name)| name.clone())
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names
    }

    /// Deletes `tag` and those under it; returns what brings them back.
    pub fn delete(&self, tag: TagId) -> Result<Vec<DeletedTag>, String> {
        let subtree = self.subtree(tag);
        if subtree.is_empty() {
            return Err("The tag no longer exists.".to_owned());
        }
        let deleted = subtree
            .iter()
            .map(|(id, parent, name)| DeletedTag {
                id: *id,
                parent: *parent,
                name: name.clone(),
                items: self.items(*id),
            })
            .collect();
        let gone: Vec<TagId> = subtree.iter().map(|(id, _, _)| *id).collect();
        self.tags
            .borrow_mut()
            .retain(|(id, _, _)| !gone.contains(id));
        self.links.borrow_mut().retain(|(id, _)| !gone.contains(id));
        Ok(deleted)
    }

    /// Moves `tags` under `parent`, or under a new tag named `folder` made
    /// there; returns what undoes and redoes it. A failed move changes
    /// nothing.
    pub fn move_tags(
        &self,
        tags: &[TagId],
        parent: Option<TagId>,
        folder: Option<&str>,
    ) -> Result<TagsMoved, String> {
        let saved = self.tags.borrow().clone();
        let moved = (|| {
            let mut after = TagPlacement::default();
            let mut under = parent;
            if let Some(name) = folder {
                if let Some(parent) = parent {
                    self.check_tag(parent)?;
                }
                let id = self.create(name, parent, &[])?;
                after.restored.push(DeletedTag {
                    id,
                    parent,
                    name: name.to_owned(),
                    items: Vec::new(),
                });
                under = Some(id);
            }
            after.parents = tags.iter().map(|tag| (*tag, under)).collect();
            let before = self.place(&after.parents)?;
            Ok(TagsMoved { before, after })
        })();
        if moved.is_err() {
            self.tags.replace(saved);
        }
        moved
    }

    /// Puts each tag under the tag beside it, then takes away the tags
    /// they left that hold nothing any more. Returns where the tags moved
    /// were, and the tags taken away, each after the one it sat under.
    fn place(&self, parents: &[(TagId, Option<TagId>)]) -> Result<TagPlacement, String> {
        let mut before = TagPlacement::default();
        for &(tag, parent) in parents {
            let name = self
                .name_of(tag)
                .ok_or_else(|| "The tag no longer exists.".to_owned())?;
            let old = self.parent(tag);
            if old == parent {
                continue;
            }
            if let Some(parent) = parent {
                self.check_tag(parent)?;
                if self.subtree(tag).iter().any(|(id, _, _)| *id == parent) {
                    return Err("A tag cannot go under itself.".to_owned());
                }
            }
            self.check_name(parent, &name)?;
            for (id, above, _) in self.tags.borrow_mut().iter_mut() {
                if *id == tag {
                    *above = parent;
                }
            }
            before.parents.push((tag, old));
        }
        let mut left: Vec<Option<TagId>> = before.parents.iter().map(|(_, old)| *old).collect();
        while let Some(tag) = left.pop() {
            let Some((tag, name)) = tag.and_then(|tag| Some((tag, self.name_of(tag)?))) else {
                continue;
            };
            let holds = self
                .tags
                .borrow()
                .iter()
                .any(|(_, above, _)| *above == Some(tag));
            if holds || !self.items(tag).is_empty() {
                continue;
            }
            let parent = self.parent(tag);
            self.tags.borrow_mut().retain(|(id, _, _)| *id != tag);
            before.restored.push(DeletedTag {
                id: tag,
                parent,
                name,
                items: Vec::new(),
            });
            left.push(parent);
        }
        before.restored.reverse();
        Ok(before)
    }

    /// Applies `change`, if it is about tags; returns the items it changed.
    pub fn change(&self, change: LibraryChange) -> Result<Vec<ItemId>, String> {
        match change {
            LibraryChange::AddTag { tag, items } => {
                self.check_tag(tag)?;
                let mut links = self.links.borrow_mut();
                let added: Vec<ItemId> = items
                    .into_iter()
                    .filter(|item| !links.contains(&(tag, *item)))
                    .collect();
                links.extend(added.iter().map(|item| (tag, *item)));
                Ok(added)
            }
            LibraryChange::RemoveTag { tag, items } => {
                self.check_tag(tag)?;
                let mut links = self.links.borrow_mut();
                let removed: Vec<ItemId> = items
                    .into_iter()
                    .filter(|item| links.contains(&(tag, *item)))
                    .collect();
                links.retain(|(known, item)| *known != tag || !removed.contains(item));
                Ok(removed)
            }
            LibraryChange::RenameTag { tag, name } => {
                self.check_tag(tag)?;
                let parent = self.parent(tag);
                if self.name_of(tag).as_deref() != Some(name.as_str()) {
                    self.check_name(parent, &name)?;
                }
                for (id, _, known) in self.tags.borrow_mut().iter_mut() {
                    if *id == tag {
                        *known = name.clone();
                    }
                }
                Ok(Vec::new())
            }
            LibraryChange::DeleteTag(tag) => {
                let items = self.subtree_items(tag);
                self.delete(tag)?;
                Ok(items)
            }
            LibraryChange::RestoreTags(deleted) => {
                let mut items = Vec::new();
                for tag in deleted {
                    if self.name_of(tag.id).is_some() {
                        return Err("The tag exists already.".to_owned());
                    }
                    self.check_name(tag.parent, &tag.name)?;
                    self.tags.borrow_mut().push((tag.id, tag.parent, tag.name));
                    for item in tag.items {
                        self.links.borrow_mut().push((tag.id, item));
                        if !items.contains(&item) {
                            items.push(item);
                        }
                    }
                }
                Ok(items)
            }
            LibraryChange::PlaceTags(placement) => {
                let saved = (self.tags.borrow().clone(), self.links.borrow().clone());
                let placed = self
                    .change(LibraryChange::RestoreTags(placement.restored))
                    .and_then(|_| self.place(&placement.parents));
                if placed.is_err() {
                    self.tags.replace(saved.0);
                    self.links.replace(saved.1);
                }
                placed.map(|_| Vec::new())
            }
            LibraryChange::Favourite { .. }
            | LibraryChange::Hidden { .. }
            | LibraryChange::AddToAlbum { .. }
            | LibraryChange::RemoveFromAlbum { .. }
            | LibraryChange::RenameAlbum { .. }
            | LibraryChange::DeleteAlbum(_)
            | LibraryChange::RestoreAlbum { .. }
            | LibraryChange::PlaceAlbums(_)
            | LibraryChange::MoveToTrash(_)
            | LibraryChange::Restore(_)
            | LibraryChange::Relink(_)
            | LibraryChange::PutBack(_)
            | LibraryChange::RenameEvent { .. }
            | LibraryChange::SetEventKey { .. }
            | LibraryChange::PlaceInEvents(_) => Ok(Vec::new()),
        }
    }

    fn check_tag(&self, tag: TagId) -> Result<(), String> {
        match self.name_of(tag) {
            Some(_) => Ok(()),
            None => Err("The tag no longer exists.".to_owned()),
        }
    }

    /// A name must say something, and be the only one beside it.
    fn check_name(&self, parent: Option<TagId>, name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err(format!("“{name}” cannot name a tag."));
        }
        let taken = self
            .tags
            .borrow()
            .iter()
            .any(|(_, above, known)| *above == parent && known == name);
        if taken {
            return Err(format!("A tag named “{name}” exists already there."));
        }
        Ok(())
    }

    fn name_of(&self, tag: TagId) -> Option<String> {
        self.tags
            .borrow()
            .iter()
            .find(|(id, _, _)| *id == tag)
            .map(|(_, _, name)| name.clone())
    }

    fn parent(&self, tag: TagId) -> Option<TagId> {
        self.tags
            .borrow()
            .iter()
            .find(|(id, _, _)| *id == tag)
            .and_then(|(_, parent, _)| *parent)
    }

    /// `tag` and the tags under it, each after its parent.
    fn subtree(&self, tag: TagId) -> Vec<(TagId, Option<TagId>, String)> {
        let tags = self.tags.borrow();
        let mut subtree: Vec<_> = tags
            .iter()
            .filter(|(id, _, _)| *id == tag)
            .cloned()
            .collect();
        let mut next = 0;
        while let Some((id, _, _)) = subtree.get(next).cloned() {
            subtree.extend(
                tags.iter()
                    .filter(|(_, parent, _)| *parent == Some(id))
                    .cloned(),
            );
            next += 1;
        }
        subtree
    }

    /// The items of `tag` and of the tags under it, each once.
    fn subtree_items(&self, tag: TagId) -> Vec<ItemId> {
        let mut items = Vec::new();
        for (id, _, _) in self.subtree(tag) {
            for item in self.items(id) {
                if !items.contains(&item) {
                    items.push(item);
                }
            }
        }
        items
    }
}
