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

use std::{path::PathBuf, rc::Rc};

use gtk::{gio, glib, prelude::*};

use super::Navigation;
use crate::{
    source::{ItemId, LibraryChange, MediaKind, TimelineItem},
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

impl Navigation {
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
        });
    }
}
