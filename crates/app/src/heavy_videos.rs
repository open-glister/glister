// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Shrink…", in Heavy videos: the videos the user selected, one at a
//! time, re-encoded as the settings say ([`glister_media::reencode`]),
//! and each that passed every gate put in its original's place through
//! the replacement step heavy pictures use ([`crate::heavy`], then
//! [`crate::replace::replace_file_at`]), which sends the original to the
//! Trash for 30 days. Nothing runs unless asked.
//!
//! As for pictures: only the selected items are read, each again just
//! before it is made, and only those still heavy under the current
//! settings, by the store's rule; the result is made in the working
//! folder under the user's cache ([`glister_media::reencode::work_dir`]),
//! never beside the original; an original that changed meanwhile, or
//! whose item holds another file by then, is kept. Before each item, the
//! cache must have room for a result as large as the original, and the
//! item's folder for the largest result the size gate lets through, each
//! with [`FREE_SPACE_MARGIN`](crate::heavy::FREE_SPACE_MARGIN) to spare.
//! A result GStreamer cannot read at its size, with a duration, is
//! skipped: the library reads videos with it. A failure or a cancel keeps
//! the item as it is; those replaced before stay replaced.
//!
//! The caller runs this off the main loop at idle priority; `ffmpeg`
//! inherits it and its decoders use the threads "Settings → Background work" gives.

use std::{path::Path, sync::atomic::AtomicBool};

use glister_domain::{MediaItemId, VideoCodec, VideoRescaling};
use glister_library_store::HeavyVideo;
use glister_media::{
    ThumbnailCache, read_video_metadata,
    reencode::{self, Encoder, Kept, Request, SizeGate, TEMPORARY_PREFIX},
};

use crate::{
    folder_import::Storage,
    heavy::{
        Each, Made, NO_LONGER_HEAVY, Outcome, Progress, Report, background_threads, identity,
        put_in_place, room,
    },
    library::Library,
    organise::files::FileSystem,
};

/// How results are made and judged: the plan's, or the tests'.
#[derive(Clone, Copy)]
pub struct Encoding<'a> {
    /// The encoder for each codec.
    pub encoder: &'a dyn Fn(VideoCodec) -> Encoder,
    pub size_gate: SizeGate,
}

impl Encoding<'static> {
    /// The encoder this computer has for each codec, and the plan's size
    /// gate.
    pub fn here() -> Self {
        Self {
            encoder: &reencode::encoder_for,
            size_gate: SizeGate::PLAN,
        }
    }
}

/// Re-encodes `items`, in their order, as the module says, through
/// `files` and `disk`, making each in `work_dir` with `encoding`; forgets
/// their thumbnails in `cache`. `progress` hears before each item, as
/// each goes, and at the end.
#[allow(clippy::too_many_arguments)]
pub fn shrink(
    library: &Library,
    files: &dyn FileSystem,
    disk: &dyn Storage,
    cache: &ThumbnailCache,
    items: &[MediaItemId],
    work_dir: &Path,
    encoding: Encoding,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, String> {
    let threads = background_threads(library);
    let each = Each {
        library,
        work_dir,
        prefix: TEMPORARY_PREFIX,
        cancel,
        progress,
    };
    each.run(items, &mut |root, id, within| {
        // As it is now: the user may have replaced its file, undone a
        // replacement or changed the settings since the job started.
        let (rescaling, video) = match current(library, id) {
            Ok((rescaling, Some(video))) => (rescaling, video),
            Ok((_, None)) => return Outcome::Kept(NO_LONGER_HEAVY.to_owned()),
            Err(error) => return Outcome::Kept(error),
        };
        let source = video.path.resolve(root);
        let before = match identity(&source) {
            Ok(before) => before,
            Err(error) => return Outcome::Kept(format!("cannot read its file: {error}")),
        };
        let size = before.0;
        let largest = (size as f64 * encoding.size_gate.max_ratio).ceil() as u64;
        if let Err(why) = room(
            disk,
            &[
                (work_dir, size, "the cache"),
                (source.parent().unwrap_or(root), largest, "its folder"),
            ],
        ) {
            return Outcome::Kept(why);
        }
        let made = reencode::reencode(&Request {
            source: &source,
            rescaling,
            encoder: (encoding.encoder)(rescaling.codec),
            size_gate: encoding.size_gate,
            work_dir,
            cancel,
            threads,
            progress: within,
        });
        let reencoded = match made {
            Ok(reencoded) => reencoded,
            Err(Kept::Cancelled) => return Outcome::Cancelled,
            Err(Kept::TooSmall { .. }) => return Outcome::TooSmall,
            Err(kept) => return Outcome::Kept(kept.to_string()),
        };
        // The library reads the result with GStreamer, not ffmpeg: one it
        // cannot read would replace the original with no size or duration.
        if let Err(why) = readable(&reencoded.file, (reencoded.width, reencoded.height)) {
            return Outcome::Kept(why);
        }
        put_in_place(
            library,
            files,
            cache,
            &Made {
                id,
                path: &video.path,
                source: &source,
                before,
                file: &reencoded.file,
                picture: crate::replace::Picture::Same,
                saved: reencoded.original_size.saturating_sub(reencoded.size),
            },
        )
    })
}

/// Whether GStreamer, which the library reads videos with, reads `file`
/// as `size` frames (as stored) with a duration; why not otherwise.
fn readable(file: &Path, size: (u32, u32)) -> Result<(), String> {
    let video = read_video_metadata(file)
        .map_err(|error| format!("skipped: Glister cannot read the result ({error})"))?;
    if (video.width, video.height) != size || video.duration.is_none() {
        return Err(format!(
            "skipped: Glister reads the result as {} × {}{}, not {} × {}",
            video.width,
            video.height,
            if video.duration.is_none() {
                " without a duration"
            } else {
                ""
            },
            size.0,
            size.1
        ));
    }
    Ok(())
}

/// The settings, and `id` as the library records it now if it is still
/// worth re-encoding under them.
fn current(
    library: &Library,
    id: MediaItemId,
) -> Result<(VideoRescaling, Option<HeavyVideo>), String> {
    library
        .run(move |opened| {
            let rescaling = opened.store.video_rescaling()?;
            let video = opened.store.heavy_video(rescaling, id)?;
            Ok::<_, glister_library_store::StoreError>((rescaling, video))
        })
        .recv_blocking()
        .map_err(|_| "the library is not open".to_owned())?
        .map_err(|error| format!("cannot read it: {error}"))
}

#[cfg(test)]
mod tests;
