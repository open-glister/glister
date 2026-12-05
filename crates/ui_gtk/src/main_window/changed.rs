// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Files changed outside Glister, and thumbnails made again.
//!
//! When the library opens, the source looks in the background for the
//! files changed since it read them
//! ([`crate::source::LibrarySource::changed_files`]) and reads them again;
//! a note says how many there were, if any. "Rebuild thumbnails", in the
//! pictures' menu, makes the selected items' thumbnails again from their
//! files; a missing original's thumbnail is kept.

use std::rc::Rc;

use gtk::glib;

use super::Navigation;
use crate::{
    source::{ItemId, TimelineItem},
    thumbnails,
    timeline_view::TimelineView,
};

/// What the note says once `count` changed files were read again.
fn changed_note(count: usize) -> String {
    if count == 1 {
        "1 file changed outside Glister: its details and thumbnail were read again.".to_owned()
    } else {
        format!(
            "{count} files changed outside Glister: their details and thumbnails were read again."
        )
    }
}

impl Navigation {
    /// Has the source look for the files changed outside Glister, then
    /// says how many it read again.
    pub(super) fn look_for_changed_files(self: &Rc<Self>) {
        let looking = self.source.changed_files();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = looking.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(changed) if !changed.is_empty() => {
                    navigation.notifications.show(&changed_note(changed.len()));
                }
                Ok(_) => {}
                // A library folder that is not there: Missing files says so.
                Err(error) => eprintln!("glister: {error}"),
            }
        });
    }

    /// Makes the thumbnails of `items`, selected in `view`, again; the
    /// views then ask again for those they show.
    pub(super) fn rebuild_thumbnails(
        self: &Rc<Self>,
        items: Vec<TimelineItem>,
        view: &TimelineView,
    ) {
        // A missing original's cached thumbnail may be the last image of
        // it left: it stays.
        let items: Vec<ItemId> = {
            let missing = self.missing.borrow();
            items
                .iter()
                .map(|item| item.id)
                .filter(|id| !missing.contains(id))
                .collect()
        };
        if items.is_empty() {
            return;
        }
        let rebuilding = self.source.rebuild_thumbnails(items);
        let (navigation, view) = (Rc::downgrade(self), view.clone());
        glib::spawn_future_local(async move {
            let result = rebuilding.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(()) => {
                    thumbnails::forget_all();
                    navigation.timeline_changed();
                    // A person's photos, say, which that leaves as they are.
                    if view != navigation.photos && view != navigation.collection.timeline {
                        view.set_items(view.items());
                    }
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }
}
