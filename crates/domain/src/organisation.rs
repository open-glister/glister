// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events, albums and tags.
//!
//! Memberships: an item belongs to at most one event
//! ([`MediaItem::event`](crate::MediaItem::event)), and to any number of
//! albums and tags.

use crate::{MediaItemId, TagId};

/// A run of items taken close together, created at import from gaps in
/// time, or imported from Shotwell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// `None` for an event the user never named; it is shown by its date.
    pub name: Option<String>,
    /// The item whose thumbnail stands for the event.
    pub key_item: Option<MediaItemId>,
}

/// A collection the user assembles by hand, or a smart album: a saved
/// search, whose items are what the search finds each time it is read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Album {
    pub name: String,
    /// The search a smart album saves, as the user typed it; `None` for an
    /// album assembled by hand. A smart album holds no item by hand.
    pub query: Option<String>,
}

/// A label, at the top of the tags or under another tag: Shotwell's
/// `/Places/Paris` is the tag "Paris" under the tag "Places". A name is
/// unique among the tags beside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tag {
    pub name: String,
    /// The tag it sits under; `None` at the top.
    pub parent: Option<TagId>,
}
