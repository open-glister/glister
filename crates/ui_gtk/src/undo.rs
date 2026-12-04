// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The session's undo history: favourites, albums, the Trash and dates.
//! Ctrl+Z undoes the last action, Ctrl+Shift+Z redoes the last one undone,
//! and the note after an action offers to undo it (`main_window`).
//!
//! Each entry holds the exact inverse of what the action changed, built
//! from what the library reported changing, and the change that redoes
//! it: undoing never touches an item the action did not change. The
//! history lives in memory for the session only.
//!
//! Deleting for good and imports cannot be undone, and do not clear the
//! history. Items deleted for good leave every entry at once, as their ids
//! may be given to new items; an entry left with none of its items leaves
//! the history. The library never brings a deleted item back for it.

use std::collections::HashSet;

use crate::source::{ItemId, LibraryChange, StoredDate};

/// A change to the library that undoes or redoes an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Change(LibraryChange),
    /// Puts these dates back.
    Dates(Vec<StoredDate>),
}

impl Step {
    /// Leaves `gone` out.
    fn forget(&mut self, gone: &HashSet<ItemId>) {
        let kept = |item: &ItemId| !gone.contains(item);
        match self {
            Step::Change(
                LibraryChange::Favourite { items, .. }
                | LibraryChange::AddToAlbum { items, .. }
                | LibraryChange::RemoveFromAlbum { items, .. }
                | LibraryChange::RestoreAlbum { items, .. }
                | LibraryChange::MoveToTrash(items)
                | LibraryChange::Restore(items),
            ) => items.retain(kept),
            Step::Change(LibraryChange::RenameAlbum { .. } | LibraryChange::DeleteAlbum(_)) => {}
            Step::Dates(dates) => dates.retain(|date| kept(&date.id)),
        }
    }
}

/// One action, as the history keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// What the action did, as a sentence starting in lower case: "moved
    /// 3 photos to the Trash".
    pub what: String,
    pub undo: Step,
    pub redo: Step,
    /// The items the action changed. Empty for a change to an album
    /// itself, which always comes back.
    pub items: Vec<ItemId>,
}

/// Which way an entry is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Undo,
    Redo,
}

impl Entry {
    /// The change that takes it `direction`.
    pub fn step(&self, direction: Direction) -> &Step {
        match direction {
            Direction::Undo => &self.undo,
            Direction::Redo => &self.redo,
        }
    }

    /// Leaves `gone` out. Whether anything is left to undo or redo: an
    /// entry about items has some left; one about an album always has.
    fn forget(&mut self, gone: &HashSet<ItemId>) -> bool {
        let about_items = !self.items.is_empty();
        self.items.retain(|item| !gone.contains(item));
        self.undo.forget(gone);
        self.redo.forget(gone);
        !about_items || !self.items.is_empty()
    }
}

/// The actions done and undone this session.
#[derive(Default)]
pub struct History {
    /// The last one last.
    done: Vec<Entry>,
    /// The last one undone last; cleared by a new action.
    undone: Vec<Entry>,
}

impl History {
    /// Records an action just done: it is the next to undo, and nothing
    /// undone before it can be redone any more.
    pub fn record(&mut self, entry: Entry) {
        self.done.push(entry);
        self.undone.clear();
    }

    /// `gone` were deleted for good: no entry undoes or redoes anything
    /// to them any more, and those left with nothing to do leave.
    pub fn deleted(&mut self, gone: &HashSet<ItemId>) {
        self.done.retain_mut(|entry| entry.forget(gone));
        self.undone.retain_mut(|entry| entry.forget(gone));
    }

    /// The next entry to take `direction`, out of the history until
    /// [`History::finished`] or [`History::failed`] puts it back.
    pub fn take(&mut self, direction: Direction) -> Option<Entry> {
        match direction {
            Direction::Undo => self.done.pop(),
            Direction::Redo => self.undone.pop(),
        }
    }

    /// `entry` went `direction`: it is the next to go the other way.
    pub fn finished(&mut self, entry: Entry, direction: Direction) {
        match direction {
            Direction::Undo => self.undone.push(entry),
            Direction::Redo => self.done.push(entry),
        }
    }

    /// `entry` could not go `direction`: it is back where it was.
    pub fn failed(&mut self, entry: Entry, direction: Direction) {
        match direction {
            Direction::Undo => self.done.push(entry),
            Direction::Redo => self.undone.push(entry),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::AlbumId;

    fn entry(what: &str, items: &[u64]) -> Entry {
        let items: Vec<ItemId> = items.iter().copied().map(ItemId).collect();
        Entry {
            what: what.to_owned(),
            undo: Step::Change(LibraryChange::Restore(items.clone())),
            redo: Step::Change(LibraryChange::MoveToTrash(items.clone())),
            items,
        }
    }

    fn take(history: &mut History, direction: Direction) -> Entry {
        history.take(direction).expect("an entry")
    }

    #[test]
    fn undo_goes_back_one_action_at_a_time_and_redo_forward() {
        let mut history = History::default();
        assert_eq!(history.take(Direction::Undo), None);
        history.record(entry("first", &[1]));
        history.record(entry("second", &[2]));

        let second = take(&mut history, Direction::Undo);
        assert_eq!(second.what, "second");
        history.finished(second, Direction::Undo);
        let first = take(&mut history, Direction::Undo);
        history.finished(first, Direction::Undo);
        assert_eq!(history.take(Direction::Undo), None);

        let first = take(&mut history, Direction::Redo);
        assert_eq!(first.what, "first");
        history.finished(first, Direction::Redo);
        // A new action ends what could be redone.
        history.record(entry("third", &[3]));
        assert_eq!(history.take(Direction::Redo), None);
        assert_eq!(take(&mut history, Direction::Undo).what, "third");
    }

    #[test]
    fn a_failed_step_stays_next() {
        let mut history = History::default();
        history.record(entry("first", &[1]));
        let first = take(&mut history, Direction::Undo);
        history.failed(first, Direction::Undo);
        assert_eq!(take(&mut history, Direction::Undo).what, "first");
    }

    #[test]
    fn items_deleted_for_good_leave_every_entry() {
        let mut history = History::default();
        let album = Entry {
            what: "deleted the album".to_owned(),
            undo: Step::Change(LibraryChange::RestoreAlbum {
                album: AlbumId(1),
                name: "Trip".to_owned(),
                items: vec![ItemId(1), ItemId(2)],
            }),
            redo: Step::Change(LibraryChange::DeleteAlbum(AlbumId(1))),
            items: Vec::new(),
        };
        history.record(album);
        history.record(entry("some", &[1, 2]));
        history.record(entry("all", &[3, 4]));
        history.record(entry("undone", &[2]));
        let undone = take(&mut history, Direction::Undo);
        history.finished(undone, Direction::Undo);

        history.deleted(&[ItemId(2), ItemId(3), ItemId(4)].into_iter().collect());

        // Nothing is left to redo, and "all" is gone.
        assert_eq!(history.take(Direction::Redo), None);
        let some = take(&mut history, Direction::Undo);
        assert_eq!(some, entry("some", &[1]));
        // The album comes back without the deleted picture, whose id a
        // new one may have since.
        let album = take(&mut history, Direction::Undo);
        assert_eq!(
            album.undo,
            Step::Change(LibraryChange::RestoreAlbum {
                album: AlbumId(1),
                name: "Trip".to_owned(),
                items: vec![ItemId(1)],
            })
        );
        assert_eq!(history.take(Direction::Undo), None);
    }

    #[test]
    fn deleted_dates_leave_too() {
        let mut history = History::default();
        let date = |id| StoredDate {
            id: ItemId(id),
            captured: None,
            marks: 0,
        };
        history.record(Entry {
            what: "changed the date".to_owned(),
            undo: Step::Dates(vec![date(1), date(2)]),
            redo: Step::Dates(vec![date(1), date(2)]),
            items: vec![ItemId(1), ItemId(2)],
        });

        history.deleted(&[ItemId(1)].into_iter().collect());

        let entry = take(&mut history, Direction::Undo);
        assert_eq!(entry.undo, Step::Dates(vec![date(2)]));
        assert_eq!(entry.redo, Step::Dates(vec![date(2)]));
    }
}
