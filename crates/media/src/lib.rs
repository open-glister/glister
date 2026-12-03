// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Decoding, metadata reading, thumbnails.
//!
//! - [`metadata::read_photo_metadata`]: EXIF/XMP facts and provable capture
//!   modes of one photo, without decoding pixels.
//! - [`read_video_metadata`]: a video's duration, size and rotation.
//! - [`ThumbnailPool`]: bounded, cancellable background thumbnailing of
//!   photos (JPEG in process, the rest in glycin's sandbox) and video
//!   poster frames (GStreamer), backed by the on-disk [`ThumbnailCache`].
//!
//! Nothing here touches GTK: thumbnails are RGB8 buffers, handed out padded
//! to RGBX8 for the UI to turn into textures.

mod cache;
mod jpeg;
pub mod metadata;
mod pool;
mod thumbnail;
mod video;

#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;

pub use cache::{SourceFingerprint, ThumbnailCache};
pub use pool::{MediaKind, PoolConfig, ThumbnailPool, ThumbnailResult, ThumbnailTicket};
pub use thumbnail::{
    PaddedThumbnail, Picture, PictureFormat, THUMBNAIL_SHORT_EDGE, Thumbnail, ThumbnailError,
    decode_photo, decode_picture, fit,
};
pub use video::{VideoMetadata, read_video_metadata};
