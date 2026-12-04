// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tags kept in memory, for one run: the demo's, and the tests'. They
//! follow the library's rules: a name unique beside its own, a page and a
//! count of a tag's own items, and a deletion that takes the tags under it
//! too. The Trash is not left out of the counts.

use std::cell::{Cell, RefCell};

use crate::source::{DeletedTag, ItemId, LibraryChange, Tag, TagId};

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
                shotwell_names: Vec::new(),
            })
            .collect();
        let gone: Vec<TagId> = subtree.iter().map(|(id, _, _)| *id).collect();
        self.tags
            .borrow_mut()
            .retain(|(id, _, _)| !gone.contains(id));
        self.links.borrow_mut().retain(|(id, _)| !gone.contains(id));
        Ok(deleted)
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
            LibraryChange::Favourite { .. }
            | LibraryChange::Hidden { .. }
            | LibraryChange::AddToAlbum { .. }
            | LibraryChange::RemoveFromAlbum { .. }
            | LibraryChange::RenameAlbum { .. }
            | LibraryChange::DeleteAlbum(_)
            | LibraryChange::RestoreAlbum { .. }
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
