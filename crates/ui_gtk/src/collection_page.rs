// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Favourites, the Trash, or an album: some of the library's pictures in
//! the timeline layout, newest first. One page serves them all, as the
//! person page serves every person; while the collection is empty, it says
//! how to fill it instead.
//!
//! An album's own actions, Rename and Delete, and the Trash's, Empty
//! Trash, sit in the header after the selection's
//! ([`CollectionPage::header_items`]); the main window does what they ask.

use std::rc::Rc;

use gtk::prelude::*;

use crate::{
    header_actions::HeaderItem,
    source::{LibrarySource, TimelineItem},
    timeline_view::TimelineView,
};

/// Which collection the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Collection {
    Favourites,
    /// The items deleted, until the Trash is emptied.
    Trash,
    Album(crate::source::AlbumId),
}

pub struct CollectionPage {
    /// The pictures, or the hint while there are none.
    pub widget: gtk::Stack,
    pub timeline: TimelineView,
    scroller: gtk::ScrolledWindow,
    empty_title: gtk::Label,
    empty_hint: gtk::Label,
    pub rename: gtk::Button,
    pub delete: gtk::Button,
    pub empty_trash: gtk::Button,
    shown: std::cell::Cell<Option<Collection>>,
}

impl CollectionPage {
    pub fn new(source: Rc<dyn LibrarySource>, top_inset: f32) -> Self {
        let timeline = TimelineView::new(source, top_inset, None);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_child(Some(&timeline));

        let empty_title = gtk::Label::new(None);
        empty_title.add_css_class("empty-title");
        let empty_hint = gtk::Label::new(None);
        empty_hint.add_css_class("empty-hint");
        empty_hint.set_wrap(true);
        empty_hint.set_justify(gtk::Justification::Center);
        empty_hint.set_max_width_chars(48);
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.add_css_class("empty-page");
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        empty.append(&empty_title);
        empty.append(&empty_hint);

        let widget = gtk::Stack::new();
        widget.set_hexpand(true);
        widget.add_named(&scroller, Some("pictures"));
        widget.add_named(&empty, Some("empty"));
        Self {
            widget,
            timeline,
            scroller,
            empty_title,
            empty_hint,
            rename: gtk::Button::with_label("Rename…"),
            delete: gtk::Button::with_label("Delete album…"),
            empty_trash: gtk::Button::with_label("Empty Trash…"),
            shown: std::cell::Cell::new(None),
        }
    }

    /// Opens on `collection`, scrolled to its top and without a selection
    /// if it is another one than shown; its pictures follow with
    /// [`Self::show`].
    pub fn open(&self, collection: Collection) {
        if self.shown.replace(Some(collection)) != Some(collection) {
            self.timeline.set_items(Vec::new());
            self.scroller.vadjustment().set_value(0.0);
            self.widget.set_visible_child_name("pictures");
        }
    }

    /// Shows `items`, the collection's pictures, or how to add some.
    pub fn show(&self, items: Vec<TimelineItem>) {
        if items.is_empty() {
            let (title, hint) = match self.shown.get() {
                Some(Collection::Album(_)) => (
                    "This album is empty",
                    "Select photos or videos in Photos, then choose “Add to album…”.",
                ),
                Some(Collection::Trash) => (
                    "The Trash is empty",
                    "Photos and videos you delete wait here for 30 days, then are deleted \
                     for good.",
                ),
                _ => (
                    "No favourites yet",
                    "Select photos or videos and click the heart, or press Ctrl+D, \
                     to find them here.",
                ),
            };
            self.empty_title.set_label(title);
            self.empty_hint.set_label(hint);
        }
        self.empty_trash.set_sensitive(!items.is_empty());
        self.widget.set_visible_child_name(if items.is_empty() {
            "empty"
        } else {
            "pictures"
        });
        self.timeline.set_items(items);
    }

    /// The page's actions, for the header: `selection`'s, then an album's
    /// or the Trash's own.
    pub fn header_items(&self, selection: Vec<HeaderItem>) -> Vec<HeaderItem> {
        let own = match self.shown.get() {
            Some(Collection::Album(_)) => vec![&self.rename, &self.delete],
            Some(Collection::Trash) => vec![&self.empty_trash],
            _ => Vec::new(),
        };
        let mut items = selection;
        items.extend(
            own.into_iter()
                .map(|button| HeaderItem::Button(button.clone())),
        );
        items
    }
}
