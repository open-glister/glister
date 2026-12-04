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
//! history. An entry whose items were all deleted for good since can no
//! longer be undone or redone: it says so and leaves the history. The
//! library never brings a deleted item back for it.

use std::collections::HashSet;

use crate::source::{ItemId, LibraryChange, StoredDate};

/// A change to the library that undoes or redoes an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Change(LibraryChange),
    /// Puts these dates back.
    Dates(Vec<StoredDate>),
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
}

/// The actions done and undone this session.
#[derive(Default)]
pub struct History {
    /// The last one last.
    done: Vec<Entry>,
    /// The last one undone last; cleared by a new action.
    undone: Vec<Entry>,
    /// The items deleted for good this session.
    deleted: HashSet<ItemId>,
}

impl History {
    /// Records an action just done: it is the next to undo, and nothing
    /// undone before it can be redone any more.
    pub fn record(&mut self, entry: Entry) {
        self.done.push(entry);
        self.undone.clear();
    }

    /// `items` were deleted for good: entries about them alone cannot be
    /// undone or redone any more.
    pub fn deleted(&mut self, items: impl IntoIterator<Item = ItemId>) {
        self.deleted.extend(items);
    }

    /// The next entry to take `direction`, out of the history until
    /// [`History::finished`] or [`History::failed`] puts it back.
    pub fn take(&mut self, direction: Direction) -> Option<Entry> {
        match direction {
            Direction::Undo => self.done.pop(),
            Direction::Redo => self.undone.pop(),
        }
    }

    /// Whether all the items `entry` changed were deleted for good since:
    /// it can no longer go either way.
    pub fn all_deleted(&self, entry: &Entry) -> bool {
        !entry.items.is_empty() && entry.items.iter().all(|item| self.deleted.contains(item))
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
    fn an_entry_whose_items_were_all_deleted_cannot_be_undone() {
        let mut history = History::default();
        history.record(entry("album", &[]));
        history.record(entry("some", &[1, 2]));
        history.record(entry("all", &[3, 4]));
        history.deleted([ItemId(2), ItemId(3), ItemId(4)]);

        let all = take(&mut history, Direction::Undo);
        assert!(history.all_deleted(&all));
        // Those left are undone; an album's change always comes back.
        let some = take(&mut history, Direction::Undo);
        assert!(!history.all_deleted(&some));
        let album = take(&mut history, Direction::Undo);
        assert!(!history.all_deleted(&album));
        assert_eq!(history.take(Direction::Undo), None);
    }
}
