// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Domain model: media items, events, albums, tags. No GTK, no I/O.
//!
//! The library owns its files: every item lives under one library root and
//! is known by its path relative to it.

#![forbid(unsafe_code)]

mod background;
mod formats;
mod id;
mod item;
mod organisation;
mod rescaling;
mod time;
mod video_rescaling;

pub use background::{BackgroundUsage, processors_here};
pub use formats::media_format;
pub use id::{AlbumId, EventId, MediaItemId, TagId};
pub use item::{
    CaptureFacts, CaptureModes, ContentHash, GeoPoint, MediaItem, MediaKind, Orientation,
    PixelSize, QuarterTurn, RelativePath, TRASH_RETENTION_SECONDS, displayed_aspect_ratio,
};
pub use organisation::{Album, Event, Tag};
pub use rescaling::{
    DEFAULT_LONG_EDGE, DEFAULT_PHOTO_QUALITY, HeavyFormat, LONG_EDGE_STEP, MAX_LONG_EDGE,
    MAX_PHOTO_QUALITY, MIN_HEAVY_BYTES, MIN_LONG_EDGE, MIN_PHOTO_QUALITY, PhotoEncoding,
    PhotoRescaling,
};
pub use time::{CaptureTime, LocalDateTime, UtcOffset};
pub use video_rescaling::{
    BITS_PER_PIXEL_SECOND, DEFAULT_VIDEO_QUALITY, MAX_VIDEO_QUALITY, MAX_VIDEO_RESULT_RATIO,
    MIN_VIDEO_SAVING_BYTES, VIDEO_SHORT_SIDES, VideoCodec, VideoRescaling,
};
