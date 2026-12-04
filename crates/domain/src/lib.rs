// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Domain model: media items, events, albums, tags. No GTK, no I/O.
//!
//! The library owns its files: every item lives under one library root and
//! is known by its path relative to it.

#![forbid(unsafe_code)]

mod formats;
mod id;
mod item;
mod organisation;
mod rescaling;
mod time;

pub use formats::media_format;
pub use id::{AlbumId, EventId, MediaItemId, TagId};
pub use item::{
    CaptureFacts, CaptureModes, ContentHash, GeoPoint, MediaItem, MediaKind, Orientation,
    PixelSize, RelativePath, TRASH_RETENTION_SECONDS, displayed_aspect_ratio,
};
pub use organisation::{Album, Event, Tag};
pub use rescaling::{
    DEFAULT_LONG_EDGE, HeavyFormat, LONG_EDGE_STEP, MAX_LONG_EDGE, MIN_HEAVY_BYTES, MIN_LONG_EDGE,
    PhotoEncoding, PhotoRescaling,
};
pub use time::{CaptureTime, LocalDateTime, UtcOffset};
