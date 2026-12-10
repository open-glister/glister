// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The session's undo history: favourites, events, albums, tags, the
//! Trash, dates, places, rotations, edits, originals found elsewhere and
//! replaced files.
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
//!
//! The changes the history follows, undo and redo included, run one at a
//! time in the order asked ([`Writes`]): the history's order is the
//! actions' order, and Ctrl+Z right after an action undoes that action,
//! once stored.

use std::{
    cell::{Cell, RefCell},
    collections::{HashSet, VecDeque},
    rc::Rc,
};

use gtk::glib;

use crate::source::{
    ItemId, LibraryChange, LocalFuture, StoredDate, StoredEdits, StoredOrientation, StoredPlace,
    TagPlacement,
};

/// A change to the library that undoes or redoes an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Change(LibraryChange),
    /// Puts these dates back.
    Dates(Vec<StoredDate>),
    /// Puts these places back, or none where there was none.
    Places(Vec<StoredPlace>),
    /// Shows these photos turned this way again.
    Orientations(Vec<StoredOrientation>),
    /// Gives these photos these edits again.
    Edits(Vec<StoredEdits>),
}

impl Step {
    /// Leaves `gone` out.
    fn forget(&mut self, gone: &HashSet<ItemId>) {
        let kept = |item: &ItemId| !gone.contains(item);
        match self {
            Step::Change(
                LibraryChange::Favourite { items, .. }
                | LibraryChange::Hidden { items, .. }
                | LibraryChange::AddToAlbum { items, .. }
                | LibraryChange::RemoveFromAlbum { items, .. }
                | LibraryChange::RestoreAlbum { items, .. }
                | LibraryChange::AddTag { items, .. }
                | LibraryChange::RemoveTag { items, .. }
                | LibraryChange::MoveToTrash(items)
                | LibraryChange::Restore(items)
                | LibraryChange::PutBack(items),
            ) => items.retain(kept),
            Step::Change(LibraryChange::Relink(moves)) => moves.retain(|(item, _)| kept(item)),
            Step::Change(LibraryChange::PlaceInEvents(placement)) => {
                placement.items.retain(|(item, _)| kept(item));
            }
            Step::Change(
                LibraryChange::RestoreTags(tags)
                | LibraryChange::PlaceTags(TagPlacement { restored: tags, .. }),
            ) => {
                for tag in tags {
                    tag.items.retain(kept);
                }
            }
            // A cover deleted for good is no longer one: the event falls
            // back to its first picture.
            Step::Change(LibraryChange::SetEventKey { item, .. }) => {
                if item.is_some_and(|item| !kept(&item)) {
                    *item = None;
                }
            }
            Step::Change(
                LibraryChange::RenameEvent { .. }
                | LibraryChange::RenameAlbum { .. }
                | LibraryChange::DeleteAlbum(_)
                | LibraryChange::PlaceAlbums(_)
                | LibraryChange::RenameTag { .. }
                | LibraryChange::DeleteTag(_),
            ) => {}
            Step::Dates(dates) => dates.retain(|date| kept(&date.id)),
            Step::Places(places) => places.retain(|place| kept(&place.id)),
            Step::Orientations(photos) => photos.retain(|photo| kept(&photo.id)),
            Step::Edits(photos) => photos.retain(|photo| kept(&photo.id)),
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
    /// The items the action changed. Empty for a change to an album or a
    /// tag itself, which always comes back.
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
    /// entry about items has some left; one about an album or a tag
    /// always has.
    fn forget(&mut self, gone: &HashSet<ItemId>) -> bool {
        let about_items = !self.items.is_empty();
        self.items.retain(|item| !gone.contains(item));
        self.undo.forget(gone);
        self.redo.forget(gone);
        !about_items || !self.items.is_empty()
    }
}

/// Which entry, as [`History::record`] numbered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryId(u64);

/// An entry taken out of the history to go one way.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken {
    id: EntryId,
    pub entry: Entry,
}

/// The actions done and undone this session.
#[derive(Default)]
pub struct History {
    /// The last one last.
    done: Vec<Taken>,
    /// The last one undone last; cleared by a new action.
    undone: Vec<Taken>,
    /// The last id given.
    last: u64,
}

impl History {
    /// Records an action just done: it is the next to undo, and nothing
    /// undone before it can be redone any more.
    pub fn record(&mut self, entry: Entry) -> EntryId {
        self.last += 1;
        let id = EntryId(self.last);
        self.done.push(Taken { id, entry });
        self.undone.clear();
        id
    }

    /// `gone` were deleted for good: no entry undoes or redoes anything
    /// to them any more, and those left with nothing to do leave.
    pub fn deleted(&mut self, gone: &HashSet<ItemId>) {
        self.done.retain_mut(|taken| taken.entry.forget(gone));
        self.undone.retain_mut(|taken| taken.entry.forget(gone));
    }

    /// The next entry to take `direction`, out of the history until
    /// [`History::finished`] or [`History::failed`] puts it back.
    pub fn take(&mut self, direction: Direction) -> Option<Taken> {
        match direction {
            Direction::Undo => self.done.pop(),
            Direction::Redo => self.undone.pop(),
        }
    }

    /// The entry `id`, to undo, if it is still the next to undo.
    pub fn take_to_undo(&mut self, id: EntryId) -> Option<Taken> {
        if self.done.last()?.id != id {
            return None;
        }
        self.done.pop()
    }

    /// `taken` went `direction`: it is the next to go the other way.
    pub fn finished(&mut self, taken: Taken, direction: Direction) {
        match direction {
            Direction::Undo => self.undone.push(taken),
            Direction::Redo => self.done.push(taken),
        }
    }

    /// `taken` could not go `direction`: it is back where it was.
    pub fn failed(&mut self, taken: Taken, direction: Direction) {
        match direction {
            Direction::Undo => self.done.push(taken),
            Direction::Redo => self.undone.push(taken),
        }
    }
}

/// The library changes the history follows, run one at a time in the
/// order asked, each waiting for the one before to be stored and shown.
#[derive(Default)]
pub struct Writes {
    waiting: RefCell<VecDeque<LocalFuture<()>>>,
    running: Cell<bool>,
}

impl Writes {
    /// Runs `write` once those asked before it ran.
    pub fn push(self: &Rc<Self>, write: LocalFuture<()>) {
        self.waiting.borrow_mut().push_back(write);
        if self.running.replace(true) {
            return;
        }
        let writes = Rc::clone(self);
        glib::spawn_future_local(async move {
            loop {
                let next = writes.waiting.borrow_mut().pop_front();
                let Some(write) = next else {
                    break;
                };
                write.await;
            }
            writes.running.set(false);
        });
    }

    /// Whether no write waits for its turn (the one running aside).
    pub fn none_waiting(&self) -> bool {
        self.waiting.borrow().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{AlbumId, DeletedTag, TagId};

    fn entry(what: &str, items: &[u64]) -> Entry {
        let items: Vec<ItemId> = items.iter().copied().map(ItemId).collect();
        Entry {
            what: what.to_owned(),
            undo: Step::Change(LibraryChange::Restore(items.clone())),
            redo: Step::Change(LibraryChange::MoveToTrash(items.clone())),
            items,
        }
    }

    /// What the next entry to go `direction` did.
    fn next(history: &mut History, direction: Direction) -> Option<String> {
        history.take(direction).map(|taken| taken.entry.what)
    }

    fn take(history: &mut History, direction: Direction) -> Taken {
        history.take(direction).expect("an entry")
    }

    #[test]
    fn undo_goes_back_one_action_at_a_time_and_redo_forward() {
        let mut history = History::default();
        assert_eq!(next(&mut history, Direction::Undo), None);
        history.record(entry("first", &[1]));
        history.record(entry("second", &[2]));

        let second = take(&mut history, Direction::Undo);
        assert_eq!(second.entry.what, "second");
        history.finished(second, Direction::Undo);
        let first = take(&mut history, Direction::Undo);
        history.finished(first, Direction::Undo);
        assert_eq!(next(&mut history, Direction::Undo), None);

        let first = take(&mut history, Direction::Redo);
        assert_eq!(first.entry.what, "first");
        history.finished(first, Direction::Redo);
        // A new action ends what could be redone.
        history.record(entry("third", &[3]));
        assert_eq!(next(&mut history, Direction::Redo), None);
        assert_eq!(
            next(&mut history, Direction::Undo).as_deref(),
            Some("third")
        );
    }

    #[test]
    fn a_failed_step_stays_next() {
        let mut history = History::default();
        history.record(entry("first", &[1]));
        let first = take(&mut history, Direction::Undo);
        history.failed(first, Direction::Undo);
        assert_eq!(
            next(&mut history, Direction::Undo).as_deref(),
            Some("first")
        );
    }

    #[test]
    fn a_notes_undo_reaches_its_own_entry_only() {
        let mut history = History::default();
        let first = history.record(entry("first", &[1]));
        let second = history.record(entry("second", &[2]));
        // Not the next to undo: nothing.
        assert_eq!(history.take_to_undo(first), None);

        let taken = history.take_to_undo(second).expect("second");
        assert_eq!(taken.entry.what, "second");
        history.finished(taken, Direction::Undo);
        // Undone already: nothing, though "first" is next now.
        assert_eq!(history.take_to_undo(second), None);
        assert_eq!(
            next(&mut history, Direction::Undo).as_deref(),
            Some("first")
        );
    }

    #[test]
    fn items_deleted_for_good_leave_every_entry() {
        let mut history = History::default();
        let album = Entry {
            what: "deleted the album".to_owned(),
            undo: Step::Change(LibraryChange::RestoreAlbum {
                album: AlbumId(1),
                name: "Trip".to_owned(),
                query: None,
                folder: None,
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
        assert_eq!(next(&mut history, Direction::Redo), None);
        let some = take(&mut history, Direction::Undo);
        assert_eq!(some.entry, entry("some", &[1]));
        // The album comes back without the deleted picture, whose id a
        // new one may have since.
        let album = take(&mut history, Direction::Undo);
        assert_eq!(
            album.entry.undo,
            Step::Change(LibraryChange::RestoreAlbum {
                album: AlbumId(1),
                name: "Trip".to_owned(),
                query: None,
                folder: None,
                items: vec![ItemId(1)],
            })
        );
        assert_eq!(next(&mut history, Direction::Undo), None);
    }

    #[test]
    fn a_deleted_tag_comes_back_without_the_items_deleted_for_good() {
        let mut history = History::default();
        let deleted = |items: Vec<ItemId>| DeletedTag {
            id: TagId(1),
            parent: None,
            name: "Trip".to_owned(),
            items,
        };
        history.record(Entry {
            what: "deleted the tag".to_owned(),
            undo: Step::Change(LibraryChange::RestoreTags(vec![deleted(vec![
                ItemId(1),
                ItemId(2),
            ])])),
            redo: Step::Change(LibraryChange::DeleteTag(TagId(1))),
            items: Vec::new(),
        });
        history.record(Entry {
            what: "added a tag".to_owned(),
            undo: Step::Change(LibraryChange::RemoveTag {
                tag: TagId(1),
                items: vec![ItemId(2)],
            }),
            redo: Step::Change(LibraryChange::AddTag {
                tag: TagId(1),
                items: vec![ItemId(2)],
            }),
            items: vec![ItemId(2)],
        });

        history.deleted(&[ItemId(2)].into_iter().collect());

        // Nothing is left of the second; the tag comes back still.
        let taken = take(&mut history, Direction::Undo);
        assert_eq!(
            taken.entry.undo,
            Step::Change(LibraryChange::RestoreTags(vec![deleted(vec![ItemId(1)])]))
        );
        assert_eq!(next(&mut history, Direction::Undo), None);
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

        let taken = take(&mut history, Direction::Undo);
        assert_eq!(taken.entry.undo, Step::Dates(vec![date(2)]));
        assert_eq!(taken.entry.redo, Step::Dates(vec![date(2)]));
    }

    #[test]
    fn deleted_places_leave_too() {
        let mut history = History::default();
        let place = |id| StoredPlace {
            id: ItemId(id),
            position: None,
            marks: 0,
        };
        history.record(Entry {
            what: "set the place".to_owned(),
            undo: Step::Places(vec![place(1), place(2)]),
            redo: Step::Places(vec![place(1), place(2)]),
            items: vec![ItemId(1), ItemId(2)],
        });

        history.deleted(&[ItemId(1)].into_iter().collect());

        let taken = take(&mut history, Direction::Undo);
        assert_eq!(taken.entry.undo, Step::Places(vec![place(2)]));
        assert_eq!(taken.entry.redo, Step::Places(vec![place(2)]));
    }

    #[test]
    fn writes_run_one_at_a_time_in_the_order_asked() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let writes = Rc::new(Writes::default());
                let order = Rc::new(RefCell::new(Vec::new()));
                let (open, gate) = async_channel::bounded::<()>(1);
                let first = Rc::clone(&order);
                writes.push(Box::pin(async move {
                    // Stored late.
                    let _ = gate.recv().await;
                    first.borrow_mut().push("first");
                }));
                let second = Rc::clone(&order);
                writes.push(Box::pin(async move {
                    second.borrow_mut().push("second");
                }));
                assert!(!writes.none_waiting());
                while context.iteration(false) {}
                assert!(order.borrow().is_empty(), "the second waits");

                open.try_send(()).expect("open");
                while context.iteration(false) {}

                assert_eq!(*order.borrow(), ["first", "second"]);
                assert!(writes.none_waiting());
            })
            .expect("thread default context");
    }
}
