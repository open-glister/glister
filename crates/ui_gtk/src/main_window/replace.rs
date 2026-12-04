// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Replace with…", in a single photo's menu: the photo's file is replaced
//! with a copy of a picture the user chooses, once confirmed
//! ([`crate::source::LibrarySource::replace_file`]). The photo keeps its
//! albums, tags, date and faces' names; its file goes to the Trash. Undo,
//! like Restore on that file in the Trash, puts it back, and the
//! replacement in its place ([`LibraryChange::PutBack`]); redo swaps them
//! again.

use std::{path::Path, rc::Rc, time::Instant};

use gtk::{glib, prelude::*};

use super::Navigation;
use crate::{
    source::{ItemId, LibraryChange, LocalFuture, TimelineItem},
    undo::{Entry, Step},
};

impl Navigation {
    /// Asks for a picture, then, once confirmed, replaces the file of
    /// `item`, a photo, with a copy of it, and offers to undo it.
    pub(super) fn replace_with(self: &Rc<Self>, item: TimelineItem) {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let desktop = Rc::clone(&self.desktop);
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let file = match desktop.choose_picture(parent.clone()).await {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(error) => {
                    if let Some(navigation) = navigation.upgrade() {
                        navigation
                            .notifications
                            .show(&format!("Cannot choose a picture: {error}"));
                    }
                    return;
                }
            };
            if !confirm_replace(parent, &file).await {
                return;
            }
            let Some(asked) = navigation.upgrade() else {
                return;
            };
            let source = asked.source.clone();
            // After the changes asked before: the history's order is theirs.
            asked.write(async move {
                let started = Instant::now();
                let result = source.replace_file(item.id, file).await;
                let Some(navigation) = navigation.upgrade() else {
                    return;
                };
                let replaced = match result {
                    Ok(replaced) => replaced,
                    Err(error) => {
                        navigation.notifications.show(&error);
                        return;
                    }
                };
                // The timeline is read again by the source; the Trash
                // holds the original now.
                glib::spawn_future_local(navigation.read_trash());
                navigation.record(
                    Entry {
                        what: "replaced the photo's file".to_owned(),
                        undo: Step::Change(LibraryChange::PutBack(vec![replaced])),
                        redo: Step::Change(LibraryChange::PutBack(vec![replaced])),
                        items: vec![replaced],
                    },
                    true,
                );
                glister_profiler::profile!(
                    "replace: a photo's file replaced in {:.2}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
            });
        });
    }

    /// Restores `files`, in the Trash, that replacements took the place
    /// of: each becomes its item's file again, and the item's file takes
    /// its place in the Trash. Offers to undo it.
    pub(super) fn put_back(self: &Rc<Self>, files: Vec<ItemId>) {
        let started = Instant::now();
        let change = LibraryChange::PutBack(files);
        self.store(change.clone(), move |navigation, put| {
            if put.is_empty() {
                return;
            }
            navigation.show_change(&change, put.clone());
            let what = if put.len() == 1 {
                "put back the photo's original file".to_owned()
            } else {
                format!("put back the original files of {} photos", put.len())
            };
            navigation.record(
                Entry {
                    what,
                    undo: Step::Change(LibraryChange::PutBack(put.clone())),
                    redo: Step::Change(LibraryChange::PutBack(put.clone())),
                    items: put,
                },
                true,
            );
            glister_profiler::profile!(
                "replace: originals put back in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }
}

/// Asks, over `parent`, whether to replace the photo's file with a copy of
/// `file`. Cancel is the default. Completes with the answer.
fn confirm_replace(parent: Option<gtk::Window>, file: &Path) -> LocalFuture<bool> {
    let name = file.file_name().map_or_else(
        || file.display().to_string(),
        |name| name.display().to_string(),
    );
    let dialog = gtk::AlertDialog::builder()
        .message(format!("Replace the photo's file with {name}?"))
        .detail(
            "The photo keeps its albums, tags, date and people. The original goes to the Trash \
             and can be restored for 30 days.",
        )
        .buttons(["Cancel", "Replace"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}
