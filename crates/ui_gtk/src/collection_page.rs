// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Favourites, the Trash, an event, an album, a tag, the pictures without a
//! date, every picture by import, what a search found, what was captured
//! on this day in earlier years, what was taken near a picture or at a
//! marker of the map, or the hidden pictures: some of the library's pictures in the timeline layout,
//! newest first. One page serves them all, as the person page serves every
//! person; while the collection is empty, it says how to fill it instead.
//!
//! Hidden items stay out of the views made from the timeline (Favourites,
//! an event, No date, Recently imported, On this day, Nearby, a marker of
//! the map, Missing files), as out of the timeline; those the user asks for by name (an
//! album, a tag, a search, a smart album) show them, and so do Hidden and
//! the Trash.
//!
//! "No date" and "Recently imported" gather their pictures by import,
//! newest import first, so a scanned set is selected with a click on its
//! header and dated in one go (Ctrl+Shift+D).
//!
//! "On this day" keeps the timeline's months: all its pictures share one
//! month, so each section is one year, the latest first.
//!
//! "Heavy pictures" and "Heavy videos" list the photos and the videos
//! worth shrinking in one section, largest file first. "Shrink…" runs
//! one job at a time, its progress in the notifications.
//!
//! A smart album shows what its saved search finds, found again each time
//! it opens; nothing is added to or removed from it by hand.
//!
//! An album's or a tag's own actions, Rename and Delete, an event's,
//! Rename, the Trash's, Empty Trash, and the search's, Save as smart
//! album, sit in the header after the selection's
//! ([`CollectionPage::header_items`]); the main window does what they ask.
//! Nearby's distance is a view control at the header's right
//! ([`CollectionPage::view_controls`]).

use std::rc::Rc;

use gtk::prelude::*;

use crate::{
    header_actions::{HeaderItem, fitting_icon_button, icon_button, linked},
    layout::Grouping,
    nearby::DistanceSlider,
    source::{LibrarySource, MediaKind, TimelineItem},
    timeline_view::TimelineView,
};

/// Which collection the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Collection {
    Favourites,
    /// Every video, as the timeline.
    Videos,
    /// The items deleted, until the Trash is emptied.
    Trash,
    /// The event's items the timeline shows.
    Event(crate::source::EventId),
    Album(crate::source::AlbumId),
    /// What the album's saved search finds, out of the Trash.
    SmartAlbum(crate::source::AlbumId),
    /// The items with the tag, not counting the tags under it.
    Tag(crate::source::TagId),
    /// The photos that look like the tag's, most alike first.
    TagSuggestions(crate::source::TagId),
    /// The items without a capture time, which the timeline places at
    /// their import time.
    NoDate,
    /// The items whose original is missing: moved or deleted outside
    /// Glister.
    Missing,
    /// The photos worth shrinking, largest file first.
    HeavyPictures,
    /// The videos worth re-encoding, largest file first.
    HeavyVideos,
    /// Every item, by import.
    RecentlyImported,
    /// The items the header's search finds, out of the Trash.
    Search,
    /// The items captured on today's month and day in earlier years.
    OnThisDay,
    /// The items taken within the distance chosen of where the item was.
    Nearby(crate::source::ItemId),
    /// The items of a marker of the map no closer zoom separates, known
    /// by the first of them.
    Spot(crate::source::ItemId),
    /// The items the user hid.
    Hidden,
}

impl Collection {
    /// The collection's name in the profile's landmarks.
    pub fn name(self) -> &'static str {
        match self {
            Collection::Favourites => "favourites",
            Collection::Videos => "videos",
            Collection::Trash => "trash",
            Collection::Event(_) => "event",
            Collection::Album(_) => "album",
            Collection::SmartAlbum(_) => "smart album",
            Collection::Tag(_) => "tag",
            Collection::TagSuggestions(_) => "tag suggestions",
            Collection::NoDate => "no date",
            Collection::Missing => "missing files",
            Collection::HeavyPictures => "heavy pictures",
            Collection::HeavyVideos => "heavy videos",
            Collection::RecentlyImported => "recently imported",
            Collection::Search => "search",
            Collection::OnThisDay => "on this day",
            Collection::Nearby(_) => "nearby",
            Collection::Spot(_) => "map spot",
            Collection::Hidden => "hidden",
        }
    }

    fn grouping(self) -> Grouping {
        match self {
            Collection::NoDate | Collection::RecentlyImported => Grouping::Import,
            Collection::HeavyPictures | Collection::HeavyVideos => Grouping::Largest,
            Collection::TagSuggestions(_) => Grouping::MostAlike,
            Collection::Favourites
            | Collection::Videos
            | Collection::Trash
            | Collection::Event(_)
            | Collection::Album(_)
            | Collection::SmartAlbum(_)
            | Collection::Tag(_)
            | Collection::Search
            | Collection::Missing
            | Collection::OnThisDay
            | Collection::Nearby(_)
            | Collection::Spot(_)
            | Collection::Hidden => Grouping::Month,
        }
    }

    /// The collection's items, in its order, if it is made of the
    /// timeline's `items`: Favourites, Videos, No date and Recently imported,
    /// without the hidden items, as the timeline, and Hidden.
    pub fn items_among(self, items: &[TimelineItem]) -> Option<Vec<TimelineItem>> {
        let shown = || items.iter().filter(|item| !item.hidden);
        match self {
            Collection::Favourites => {
                Some(shown().filter(|item| item.favourite).cloned().collect())
            }
            Collection::Videos => Some(
                shown()
                    .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
                    .cloned()
                    .collect(),
            ),
            Collection::NoDate => Some(by_import(shown().filter(|item| !item.dated))),
            Collection::RecentlyImported => Some(by_import(shown())),
            Collection::Hidden => Some(items.iter().filter(|item| item.hidden).cloned().collect()),
            Collection::Trash
            | Collection::Event(_)
            | Collection::Album(_)
            | Collection::SmartAlbum(_)
            | Collection::Tag(_)
            | Collection::TagSuggestions(_)
            | Collection::Search
            | Collection::Missing
            | Collection::HeavyPictures
            | Collection::HeavyVideos
            | Collection::OnThisDay
            | Collection::Nearby(_)
            | Collection::Spot(_) => None,
        }
    }
}

/// `items`, from the timeline, newest import first, and each import's in
/// the timeline's order.
fn by_import<'a>(items: impl Iterator<Item = &'a TimelineItem>) -> Vec<TimelineItem> {
    let mut items: Vec<TimelineItem> = items.cloned().collect();
    // A stable sort: it keeps the timeline's order within an import.
    items.sort_by_key(|item| std::cmp::Reverse(item.import));
    items
}

/// What a tag says in place of its suggestions while they are off.
pub const SUGGESTIONS_OFF: &str = "Tag suggestions are off. Turn them on in Settings.";

pub struct CollectionPage {
    /// The pictures, or the hint while there are none.
    pub widget: gtk::Stack,
    pub timeline: TimelineView,
    scroller: gtk::ScrolledWindow,
    empty_title: gtk::Label,
    empty_hint: gtk::Label,
    /// Renames the event, the album or the tag shown.
    pub rename: gtk::Button,
    pub delete: gtk::Button,
    pub delete_tag: gtk::Button,
    /// Opens the tag's suggestions.
    pub suggest: gtk::Button,
    /// In its place while tag suggestions are off: says so.
    pub suggest_off: gtk::Button,
    /// Adds the selected suggestions to their tag.
    pub accept_suggestions: gtk::Button,
    pub empty_trash: gtk::Button,
    /// Saves the search shown as a smart album.
    pub save_search: gtk::Button,
    /// How far from its picture Nearby looks.
    pub distance: DistanceSlider,
    shown: std::cell::Cell<Option<Collection>>,
    suggestions_on: std::cell::Cell<bool>,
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
            delete: destructive_button(Some("user-trash-symbolic"), "Delete album…"),
            delete_tag: destructive_button(Some("user-trash-symbolic"), "Delete tag…"),
            suggest: fitting_icon_button(
                "glister-sparkles-symbolic",
                "Find suggestions",
                "Suggestions",
            ),
            suggest_off: {
                let notice =
                    fitting_icon_button("glister-sparkles-symbolic", "Suggestions are off", "Off");
                notice.add_css_class("feature-off");
                notice.set_tooltip_text(Some(SUGGESTIONS_OFF));
                notice
            },
            accept_suggestions: {
                let add = gtk::Button::with_label("Add to tag");
                add.add_css_class("suggested-action");
                add
            },
            empty_trash: destructive_button(None, "Empty Trash…"),
            save_search: gtk::Button::with_label("Save as smart album…"),
            distance: DistanceSlider::new(),
            shown: std::cell::Cell::new(None),
            suggestions_on: std::cell::Cell::new(false),
        }
    }

    /// Opens on `collection`, scrolled to its top and without a selection
    /// if it is another one than shown; its pictures follow with
    /// [`Self::show`].
    pub fn open(&self, collection: Collection) {
        if self.shown.replace(Some(collection)) != Some(collection) {
            self.timeline
                .set_plays_videos(collection != Collection::Trash);
            self.timeline.set_grouping(collection.grouping());
            self.start_over();
        }
    }

    /// Empties the page and scrolls it to its top, for pictures of another
    /// kind than shown: another collection, or another search.
    pub fn start_over(&self) {
        self.timeline.set_items(Vec::new());
        self.scroller.vadjustment().set_value(0.0);
        self.widget.set_visible_child_name("pictures");
    }

    /// Shows `items`, the collection's pictures, or how to add some.
    pub fn show(&self, items: Vec<TimelineItem>) {
        if items.is_empty() {
            let (title, hint) = match self.shown.get() {
                Some(Collection::Event(_)) => (
                    "Nothing left in this event",
                    "Its photos and videos are hidden or in the Trash.",
                ),
                Some(Collection::Album(_)) => (
                    "This album is empty",
                    "Select photos or videos in Photos, then choose “Add to album…”.",
                ),
                Some(Collection::SmartAlbum(_)) => (
                    "Nothing found",
                    "This smart album shows what its search finds each time it opens: \
                     photos and videos appear here once they match.",
                ),
                Some(Collection::Tag(_)) => (
                    "Nothing has this tag",
                    "Select photos or videos, then choose “Add tag…” or press Ctrl+T.",
                ),
                Some(Collection::TagSuggestions(_)) => (
                    "No suggestions",
                    "Glister suggests photos and videos that look like at least three with \
                     this tag. It looks at new ones in the background, at the pace set in \
                     Settings → Background work.",
                ),
                Some(Collection::Trash) => (
                    "The Trash is empty",
                    "Photos and videos you delete wait here for 30 days, then are deleted \
                     for good.",
                ),
                Some(Collection::NoDate) => (
                    "Every photo and video has a date",
                    "Those without a capture date wait here, by import, to be dated: \
                     select them, then press Ctrl+Shift+D.",
                ),
                Some(Collection::HeavyPictures) => (
                    "No heavy pictures",
                    "Photos worth shrinking under Settings → Rescaling wait here, largest \
                     first: select them, then choose “Shrink…”.",
                ),
                Some(Collection::HeavyVideos) => (
                    "No heavy videos",
                    "Videos worth re-encoding under Settings → Rescaling wait here, largest \
                     first: select them, then choose “Shrink…”.",
                ),
                Some(Collection::Missing) => (
                    "No missing files",
                    "Photos and videos whose original was moved or deleted outside Glister \
                     wait here: double-click one to locate it, or select them and choose \
                     “Remove from library…”.",
                ),
                Some(Collection::Videos) => (
                    "No videos yet",
                    "Videos you import appear here, newest first.",
                ),
                Some(Collection::RecentlyImported) => (
                    "Nothing imported yet",
                    "Photos and videos you import appear here, newest import first.",
                ),
                Some(Collection::OnThisDay) => (
                    "Nothing from this day",
                    "Photos and videos captured on this day in earlier years appear here.",
                ),
                Some(Collection::Nearby(_)) => (
                    "Nothing nearby",
                    "Photos and videos taken within the distance chosen above appear here.",
                ),
                Some(Collection::Spot(_)) => (
                    "Nothing left here",
                    "The photos and videos taken here are hidden or in the Trash.",
                ),
                Some(Collection::Hidden) => (
                    "Nothing is hidden",
                    "Hide screenshots, receipts and the like to keep them off the timeline: \
                     select them, then choose “Hide” in their menu. Search still finds them.",
                ),
                Some(Collection::Search) => (
                    "Nothing found",
                    "Search finds words in titles, comments, tags, albums, events, \
                     cameras and file names, and dates such as 2019, 2019-07 or 2019-07-14.",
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

    /// Says on "Empty Trash…" how much emptying it frees: `bytes`.
    pub fn set_trash_size(&self, bytes: u64) {
        self.empty_trash.set_label(&if bytes == 0 {
            "Empty Trash…".to_owned()
        } else {
            format!("Empty Trash ({})…", crate::format::file_size(bytes))
        });
    }

    /// Tag suggestions were turned on or off: a tag offers them, or says
    /// they are off ([`Self::header_items`]).
    pub fn set_suggestions_enabled(&self, on: bool) {
        self.suggestions_on.set(on);
    }

    /// The page's own view controls, for the header's right, before the
    /// thumbnails': Nearby's distance.
    pub fn view_controls(&self) -> Option<gtk::Widget> {
        matches!(self.shown.get(), Some(Collection::Nearby(_)))
            .then(|| self.distance.widget.clone().upcast())
    }

    /// The page's actions, for the header: `selection`'s, then an event's,
    /// an album's, a tag's, the Trash's or the search's own.
    pub fn header_items(&self, selection: Vec<HeaderItem>) -> Vec<HeaderItem> {
        let own = match self.shown.get() {
            Some(Collection::Album(_) | Collection::SmartAlbum(_)) => {
                vec![&self.rename, &self.delete]
            }
            Some(Collection::Event(_)) => vec![&self.rename],
            Some(Collection::Search) => vec![&self.save_search],
            Some(Collection::Tag(_)) if self.suggestions_on.get() => {
                vec![&self.suggest, &self.rename, &self.delete_tag]
            }
            Some(Collection::Tag(_)) => vec![&self.suggest_off, &self.rename, &self.delete_tag],
            Some(Collection::TagSuggestions(_)) => vec![&self.accept_suggestions],
            Some(Collection::Trash) => vec![&self.empty_trash],
            _ => Vec::new(),
        };
        let mut items = selection;
        // Apart from the selection's: they act on the page itself, linked
        // when there are several.
        items.push(HeaderItem::separator());
        // Taken from where the previous page's header had them: a group,
        // or the header itself, which keeps them no longer.
        for button in &own {
            button.unparent();
        }
        match own.as_slice() {
            [] => {}
            [button] => items.push(HeaderItem::Button((*button).clone())),
            buttons => items.push(HeaderItem::Group(linked(buttons))),
        }
        items
    }
}

/// A button for what deletes, in the danger colour, `icon` before its
/// label.
fn destructive_button(icon: Option<&str>, label: &str) -> gtk::Button {
    let button = match icon {
        Some(icon) => icon_button(icon, label),
        None => gtk::Button::with_label(label),
    };
    button.add_css_class("destructive-action");
    button
}
