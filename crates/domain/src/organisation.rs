// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events, albums and tags.
//!
//! Memberships: an item belongs to at most one event
//! ([`MediaItem::event`](crate::MediaItem::event)), and to any number of
//! albums and tags.

use crate::MediaItemId;

/// A run of items taken close together, created at import from gaps in
/// time, or imported from Shotwell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// `None` for an event the user never named; it is shown by its date.
    pub name: Option<String>,
    /// The item whose thumbnail stands for the event.
    pub key_item: Option<MediaItemId>,
}

/// A collection the user assembles by hand.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Album {
    pub name: String,
}

/// A label. Names are unique; Shotwell's hierarchical tags keep their
/// `/parent/child` path as the name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tag {
    pub name: String,
}
