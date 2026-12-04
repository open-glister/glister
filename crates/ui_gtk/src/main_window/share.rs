// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing the selection or the picture viewed ([`crate::share`]): what
//! the selection's actions, the viewer's Share menu, Ctrl+C and a drag out
//! of a timeline do. Each hands the originals the library knows; whether
//! sharing applies (out of the Trash, no original missing) is decided
//! before, where the actions are enabled.

use std::{path::PathBuf, rc::Rc};

use gtk::{gdk, glib, prelude::*};

use super::Navigation;
use crate::{
    albums::items_text,
    selection_actions::Action,
    share::{self, Share},
    source::{ItemId, TimelineItem},
    timeline_view::TimelineView,
};

impl Navigation {
    /// The originals of `items`, in their order; `None` unless the library
    /// knows the file of each.
    fn originals(&self, items: &[TimelineItem]) -> Option<Vec<PathBuf>> {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let files = self.source.originals(&ids);
        (!files.is_empty() && files.len() == ids.len()).then_some(files)
    }

    /// What a drag of the selection out of `view` offers: its originals,
    /// while the selection can be shared.
    pub(super) fn drag_content(&self, view: &TimelineView) -> Option<gdk::ContentProvider> {
        if !self.selection.is_enabled(Action::Share(Share::Copy)) {
            return None;
        }
        self.originals(&view.selected_items())
            .map(|files| share::content(&files))
    }

    /// Shares `items` as `share` says; the note says what went wrong.
    pub(super) fn share(self: &Rc<Self>, share: Share, items: Vec<TimelineItem>) {
        let Some(files) = self.originals(&items) else {
            self.notifications
                .show("The library does not know the files of these pictures.");
            return;
        };
        glister_profiler::profile!("share: {} for {} items", share.name(), items.len());
        if share == Share::Copy {
            let copied = share::content(&files);
            match self.stack.clipboard().set_content(Some(&copied)) {
                Ok(()) => self
                    .notifications
                    .show(&format!("Copied {}.", items_text(&items))),
                Err(error) => self.notifications.show(&format!("Cannot copy: {error}")),
            }
            return;
        }
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let first = files[0].clone();
        let (asked, failure) = match share {
            Share::Email => (self.desktop.email(parent, files), "Cannot write an email"),
            Share::OpenWith => (self.desktop.open_with(parent, first), "Cannot open it"),
            Share::Wallpaper => (
                self.desktop.set_wallpaper(parent, first),
                "Cannot set the wallpaper",
            ),
            Share::Copy => return,
        };
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let (Err(error), Some(navigation)) = (asked.await, navigation.upgrade()) {
                navigation
                    .notifications
                    .show(&format!("{failure}: {error}"));
            }
        });
    }
}
