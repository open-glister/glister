// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Decoding, metadata reading, thumbnails.
//!
//! - [`metadata::read_photo_metadata`]: EXIF/XMP facts and provable capture
//!   modes of one photo, without decoding pixels;
//!   [`metadata::read_motion_video`]: where a Motion Photo's video lies in
//!   its file.
//! - [`read_video_metadata`]: a video's duration, size and rotation.
//! - [`ThumbnailPool`]: bounded, cancellable background thumbnailing of
//!   photos (JPEG in process, the rest in glycin's sandbox) and video
//!   poster frames (GStreamer), backed by the on-disk [`ThumbnailCache`].
//! - [`export`]: exported copies, decoded as thumbnails are and encoded as
//!   JPEG with only the metadata given; videos copied as they are or
//!   smaller with `ffmpeg`.
//! - [`picture_signature`]: what Duplicates compares to find copies of a
//!   picture, resized or recompressed.
//! - [`reencode`]: heavy videos re-encoded as HEVC or AV1 with `ffmpeg`,
//!   their audio and metadata carried, and the result checked.
//! - [`Edited`]: photos shown with their edits, in thumbnails, the viewer
//!   and exported copies.
//!
//! Nothing here touches GTK: thumbnails are RGB8 buffers, handed out padded
//! to RGBX8 for the UI to turn into textures.

mod cache;
mod edited;
pub mod export;
mod jpeg;
pub mod metadata;
mod perceptual;
mod pool;
pub mod reencode;
pub mod shrink;
mod thumbnail;
mod video;
pub mod video_edit;

#[cfg(any(test, feature = "synthetic"))]
pub mod synthetic;
#[cfg(test)]
mod tests;

pub use cache::{SourceFingerprint, ThumbnailCache};
pub use edited::{Edited, EditingPhoto, FaceFrames, Fractions, to_stored, to_upright};
pub use perceptual::{
    MAX_CELL_DIFFERENCE, SIGNATURE_BYTES, Signature, photo_signature, picture_signature,
    signature_of, signatures_match,
};
pub use pool::{MediaKind, PoolConfig, ThumbnailPool, ThumbnailResult, ThumbnailTicket};
pub use thumbnail::{
    PaddedThumbnail, Picture, PictureFormat, THUMBNAIL_SHORT_EDGE, Thumbnail, ThumbnailError,
    decode_exif_thumbnail, decode_photo, decode_photo_reduced, decode_picture, fit, fit_long_edge,
    start_decoders,
};
pub use video::{
    VideoMetadata, decode_video_poster, decode_video_thumbnail, read_video_metadata, video_frames,
    video_strip,
};
