// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates, in the sidebar while there are groups of copies
//! ([`crate::duplicates_page`]). The groups are read again, away from the
//! main loop, when the page opens, after the user's choices, when more
//! photos were signed, when the timeline is read again (imports, dates,
//! relinks) and when items go to the Trash or leave it. While the page
//! shows, those found meanwhile are offered rather than shown.
//!
//! "Move marked to Trash…" takes exactly what the page shows marked when
//! clicked, says how many copies in how many groups, and asks first. Once confirmed, the library
//! merges each group's copies' albums, tags and favourite mark into the
//! photo kept, then moves those copies, and only those, to the Trash
//! (`LibrarySource::remove_duplicates`). The note offers to undo it, as
//! for the Trash: undoing restores the copies; what the kept photos gained
//! stays theirs.

use std::{collections::HashSet, rc::Rc};

use gtk::{glib, prelude::*};

use super::{Navigation, Page};
use crate::{
    albums::items_text,
    source::{DuplicateRemoval, ItemId, LibraryChange, LocalFuture},
    undo::{Entry, Step},
};

/// Connects `navigation`'s Duplicates page: the user's choices are
/// stored, and "Move marked to Trash…" moves what is marked.
pub(super) fn follow(navigation: &Rc<Navigation>) {
    // More photos signed: read again, the timeline unchanged.
    let weak = Rc::downgrade(navigation);
    let source = navigation.source.clone();
    glib::spawn_future_local(async move {
        loop {
            source.duplicates_changed().await;
            match weak.upgrade() {
                Some(navigation) => navigation.look_for_duplicates(false),
                None => break,
            }
        }
    });
    let weak = Rc::downgrade(navigation);
    navigation.duplicates.connect_chosen(move |group, keep| {
        if let Some(navigation) = weak.upgrade() {
            navigation.store_choice(group, keep);
        }
    });
    let weak = Rc::downgrade(navigation);
    navigation.duplicates.move_marked.connect_clicked(move |_| {
        if let Some(navigation) = weak.upgrade() {
            navigation.move_marked_duplicates();
        }
    });
}

/// Asks, over `parent`, whether to move `count` copies, from `groups`
/// groups, to the Trash. Cancel is the default. Completes with the answer.
fn confirm_move(parent: Option<gtk::Window>, count: usize, groups: usize) -> LocalFuture<bool> {
    let copies = if count == 1 {
        "1 copy".to_owned()
    } else {
        format!("{count} copies")
    };
    let groups = if groups == 1 {
        "1 group".to_owned()
    } else {
        format!("{groups} groups")
    };
    let dialog = gtk::AlertDialog::builder()
        .message(format!("Move {copies} marked in {groups} to the Trash?"))
        .detail(
            "Only the copies marked Remove in the groups shown move. Their albums, tags, \
             favourite mark, rotation and named faces go to the photo kept in their group \
             first; titles and comments do not. They stay in the Trash for 30 days, and can be \
             restored.",
        )
        .buttons(["Cancel", "Move to Trash"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

impl Navigation {
    /// Reads the groups of copies again, away from the main loop;
    /// Duplicates and its count follow. Unless `asked` by the user, the
    /// page, while shown, keeps its list and offers the new groups.
    pub(super) fn look_for_duplicates(self: &Rc<Self>, asked: bool) {
        let reading = self.source.duplicates();
        let choices = self.duplicates.choices();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = reading.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                // A read the user's latest choice may not have reached is
                // left: the one after it shows.
                Ok(groups) => {
                    let replace = asked || navigation.current.get() != Page::Duplicates;
                    if navigation.duplicates.set_groups(groups, choices, replace) {
                        navigation.duplicates_changed();
                    }
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// The groups found changed: the sidebar counts them.
    fn duplicates_changed(&self) {
        self.sidebar
            .set_duplicates_count(self.duplicates.found_count());
    }

    /// Stores the user's choice in `group`: the photo kept, or `None`,
    /// not duplicates; then reads the groups again.
    fn store_choice(self: &Rc<Self>, group: Vec<ItemId>, keep: Option<ItemId>) {
        self.duplicates_changed();
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        // After the changes asked before, and before the next ones.
        self.write(async move {
            let result = match keep {
                Some(keep) => source.keep_duplicate(group, keep).await,
                None => source.dismiss_duplicates(group).await,
            };
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            navigation.duplicates.stored();
            if let Err(error) = result {
                navigation.notifications.show(&error);
            }
            navigation.look_for_duplicates(true);
        });
    }

    /// Moves the copies marked, exactly those the page shows marked now,
    /// to the Trash once confirmed.
    fn move_marked_duplicates(self: &Rc<Self>) {
        let removals: Vec<DuplicateRemoval> = self.duplicates.marked();
        let count: usize = removals.iter().map(|removal| removal.remove.len()).sum();
        if count == 0 {
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm_move(parent, count, removals.len()).await {
                return;
            }
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            asked.write(async move {
                let started = std::time::Instant::now();
                let result = source.remove_duplicates(removals).await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                let removed = match result {
                    Ok(removed) => removed,
                    Err(error) => {
                        navigation.notifications.show(&error);
                        navigation.look_for_duplicates(true);
                        return;
                    }
                };
                let moved: HashSet<ItemId> = removed.moved.iter().copied().collect();
                navigation.duplicates.moved(&moved);
                navigation.duplicates_changed();
                if !removed.favourites.is_empty() {
                    navigation
                        .favourites_changed(&removed.favourites.iter().copied().collect(), true);
                }
                if !removed.tagged.is_empty() {
                    navigation.tags_changed();
                }
                if !removed.turned.is_empty() {
                    navigation.turned(&removed.turned);
                }
                let items = navigation.trashed(&moved);
                if items.is_empty() {
                    navigation
                        .notifications
                        .show("No copy was moved: the photos kept are no longer in the library.");
                    return;
                }
                let merged = !(removed.favourites.is_empty()
                    && removed.tagged.is_empty()
                    && removed.in_albums.is_empty()
                    && removed.turned.is_empty()
                    && removed.faces.is_empty());
                let what = format!("moved {} to the Trash", items_text(&items));
                navigation.record(
                    Entry {
                        what: if merged {
                            format!(
                                "{what}; the photos kept got their albums, tags, favourites, \
                                 rotations and faces"
                            )
                        } else {
                            what
                        },
                        undo: Step::Change(LibraryChange::Restore(removed.moved.clone())),
                        redo: Step::Change(LibraryChange::MoveToTrash(removed.moved.clone())),
                        items: removed.moved,
                    },
                    true,
                );
                glister_profiler::profile!(
                    "duplicates: {} copies moved in {:.2}ms",
                    items.len(),
                    started.elapsed().as_secs_f64() * 1000.0
                );
            });
        });
    }

    /// Opens Duplicates, with the groups read again.
    pub(super) fn open_duplicates(self: &Rc<Self>) {
        self.go_top(Page::Duplicates);
        self.look_for_duplicates(true);
    }
}
