// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing, moved or deleted outside Glister.
//! They stay in the library: their tiles and the viewer say so. When the
//! window comes back to the front, the timelines ask again for the
//! thumbnails they had none of, so a file put back meanwhile shows.
//!
//! Activating a missing item (a double click, Enter) offers to locate its
//! original, as Sustain does for a missing track: once the user finds the
//! file, the library points at it, and at the originals of the other
//! items missing from the same folder found in the same place under the
//! new one ([`crate::source::LibrarySource::relink`]). Only the library's
//! paths change, and the history can undo it.
//!
//! "Missing files", in the sidebar while it holds any, lists them: their
//! originals are looked for at startup, when items come or go, when it is
//! opened and after a relink. "Remove from library…" forgets them there,
//! once confirmed with their count; the library looks for each file again
//! and keeps those found. No file is touched. It cannot be undone: the
//! items go with their tags, albums, faces and edits.

use std::{collections::HashSet, path::PathBuf, rc::Rc};

use gtk::{gio, glib, prelude::*};

use super::{Navigation, Page};
use crate::{
    albums::items_text,
    source::{ItemId, LibraryChange, LocalFuture, MediaKind, TimelineItem},
    timeline_view::TimelineView,
    undo::{Entry, Step},
};

/// Follows the window's return to the front for `navigation`.
pub(super) fn follow(window: &gtk::ApplicationWindow, navigation: &Rc<Navigation>) {
    let navigation = Rc::downgrade(navigation);
    window.connect_is_active_notify(move |window| {
        if let Some(navigation) = navigation.upgrade()
            && window.is_active()
        {
            navigation.photos.ask_again();
            navigation.collection.timeline.ask_again();
        }
    });
}

/// The file chooser to locate the original of `item`, expected at
/// `expected`: it opens in the folder the original was in.
fn chooser(item: &TimelineItem, expected: &std::path::Path) -> gtk::FileDialog {
    let what = match item.kind {
        MediaKind::Photo => "Photo",
        MediaKind::Video { .. } => "Video",
    };
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Photos and videos"));
    filter.add_mime_type("image/*");
    filter.add_mime_type("video/*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let chooser = gtk::FileDialog::builder()
        .title(format!("Locate Missing {what}"))
        .accept_label("Locate")
        .modal(true)
        .filters(&filters)
        .build();
    // Gone too, the chooser opens where it would.
    if let Some(folder) = expected.parent() {
        chooser.set_initial_folder(Some(&gio::File::for_path(folder)));
    }
    chooser
}

/// Asks, over `parent`, whether to remove `items` from the library.
/// Cancel is the default. Completes with the answer.
fn confirm_removal(parent: Option<gtk::Window>, items: &[TimelineItem]) -> LocalFuture<bool> {
    let dialog = gtk::AlertDialog::builder()
        .message(format!("Remove {} from the library?", items_text(items)))
        .detail(
            "Glister forgets them, with their tags, albums, faces and edits. This cannot be \
             undone. No file is touched: any found on disk now stays in the library.",
        )
        .buttons(["Cancel", "Remove from Library"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What removing from the library did: `removed` went, `kept` were found.
fn removed_note(removed: &[TimelineItem], kept: &[TimelineItem]) -> String {
    let kept_note = (!kept.is_empty()).then(|| {
        format!(
            "{} {} in the library: found on disk.",
            items_text(kept),
            if kept.len() == 1 { "stays" } else { "stay" }
        )
    });
    match (removed.is_empty(), kept_note) {
        (false, None) => format!("Removed {} from the library.", items_text(removed)),
        (false, Some(kept)) => format!("Removed {} from the library. {kept}", items_text(removed)),
        (true, Some(kept)) => kept,
        (true, None) => String::new(),
    }
}

impl Navigation {
    /// The timeline's items whose original was missing when last looked
    /// for, in its order; hidden ones stay out, as on the timeline.
    pub(super) fn missing_items(&self) -> Vec<TimelineItem> {
        let missing = self.missing.borrow();
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.hidden && missing.contains(&item.id))
            .cloned()
            .collect()
    }

    /// Looks for every original, away from the main loop; Missing files
    /// and its count follow.
    pub(super) fn look_for_missing(self: &Rc<Self>) {
        let looking = self.source.missing_originals();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = looking.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(missing) => {
                    navigation.missing.replace(missing.into_iter().collect());
                    navigation.missing_changed();
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// The items missing changed: Missing files and its count follow.
    fn missing_changed(self: &Rc<Self>) {
        self.sidebar.set_missing_count(self.missing_items().len());
        // Sharing waits for every original.
        self.update_selection();
        if self.current.get() == Page::Missing {
            self.refresh_collection();
        }
    }

    /// Removes `items` from the library once confirmed, those whose
    /// original is still missing; the note says what stayed.
    pub(super) fn remove_from_library(self: &Rc<Self>, items: Vec<TimelineItem>) {
        if items.is_empty() {
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm_removal(parent, &items).await {
                return;
            }
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            // After the changes asked before: the history then holds
            // none of them in flight.
            asked.write(async move {
                let result = source
                    .remove_from_library(items.iter().map(|item| item.id).collect())
                    .await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                let removed: HashSet<ItemId> = match result {
                    Ok(removed) => removed.into_iter().collect(),
                    Err(error) => {
                        navigation.notifications.show(&error);
                        return;
                    }
                };
                let (gone, kept): (Vec<TimelineItem>, Vec<TimelineItem>) = items
                    .into_iter()
                    .partition(|item| removed.contains(&item.id));
                navigation.removed(&removed);
                navigation.notifications.show(&removed_note(&gone, &kept));
                // Those found on disk leave Missing files.
                navigation.look_for_missing();
            });
        });
    }

    /// `gone` left the library: every view follows, and undo can no
    /// longer reach them, nor new items given their ids.
    fn removed(self: &Rc<Self>, gone: &HashSet<ItemId>) {
        self.undo_history.borrow_mut().deleted(gone);
        self.items
            .borrow_mut()
            .retain(|item| !gone.contains(&item.id));
        self.missing
            .borrow_mut()
            .retain(|item| !gone.contains(item));
        self.timeline_changed();
        self.look_for_duplicates(false);
        glib::spawn_future_local(self.read_tags());
        if let Some(people) = &self.people {
            let person = &people.person.timeline;
            let theirs = person.items();
            if theirs.iter().any(|item| gone.contains(&item.id)) {
                person.set_items(
                    theirs
                        .into_iter()
                        .filter(|item| !gone.contains(&item.id))
                        .collect(),
                );
            }
        }
        self.viewer.remove(gone);
        self.update_selection();
    }

    /// Offers to locate the original of `items[index]`, shown by `view`,
    /// if it is missing. Whether it is.
    pub(super) fn locate(
        self: &Rc<Self>,
        items: &[TimelineItem],
        index: usize,
        view: &TimelineView,
    ) -> bool {
        let Some((item, expected)) = items
            .get(index)
            .and_then(|item| Some((item.clone(), view.missing_original(item.id)?)))
        else {
            return false;
        };
        let chooser = chooser(&item, &expected);
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(file) = chooser.open_future(parent.as_ref()).await else {
                return;
            };
            if let (Some(file), Some(navigation)) = (file.path(), navigation.upgrade()) {
                navigation.relink(item.id, file);
            }
        });
        true
    }

    /// Points `item` at `file`, and the others missing from its folder at
    /// theirs, then offers to undo it.
    fn relink(self: &Rc<Self>, item: ItemId, file: PathBuf) {
        let source = self.source.clone();
        let navigation = Rc::downgrade(self);
        self.write(async move {
            let result = source.relink(item, file).await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let relinked = match result {
                Ok(relinked) => relinked,
                Err(error) => {
                    navigation.notifications.show(&error);
                    return;
                }
            };
            let ids: Vec<ItemId> = relinked.after.iter().map(|(id, _)| *id).collect();
            let what = navigation.items_text(&ids);
            navigation.record(
                Entry {
                    what: if ids.len() == 1 {
                        format!("found the original of {what}")
                    } else {
                        format!("found the originals of {what}")
                    },
                    undo: Step::Change(LibraryChange::Relink(relinked.before)),
                    redo: Step::Change(LibraryChange::Relink(relinked.after)),
                    items: ids,
                },
                true,
            );
            navigation.look_for_missing();
        });
    }
}
