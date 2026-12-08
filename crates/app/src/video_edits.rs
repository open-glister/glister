// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Videos edited without re-encoding ([`glister_media::video_edit`]):
//! the videos the user chose, one at a time, each edited in the working
//! folder under the user's cache, never beside the original, and put in
//! its original's place through the replacement step heavy items take
//! ([`crate::heavy`], then [`crate::replace::replace_file_at`]), which
//! sends the original to the Trash for 30 days.
//!
//! Each item is read again just before it is edited: one no longer a
//! video out of the Trash is kept, and so is one whose file changed while
//! it was edited, or whose item holds another file by then. Before each,
//! the cache and the item's folder must each have room for a copy of it,
//! with [`FREE_SPACE_MARGIN`](crate::heavy::FREE_SPACE_MARGIN) to spare.
//! A failure keeps the item as it is; those replaced before stay
//! replaced.
//!
//! Jobs run one after the other, as every job replacing files does
//! ([`crate::heavy`]): each cleans the working files a crash left before
//! it starts.

use std::{path::Path, sync::atomic::AtomicBool};

use glister_domain::{MediaItemId, MediaKind, QuarterTurn, RelativePath};
use glister_media::{
    ThumbnailCache,
    reencode::Kept,
    video_edit::{self, TEMPORARY_PREFIX},
};

use crate::{
    folder_import::Storage,
    heavy::{Each, Made, Outcome, Progress, Report, identity, put_in_place, room},
    library::Library,
    organise::files::FileSystem,
};

/// Turns the videos `items` a quarter `turn`, in their order, as the
/// module says, through `files` and `disk`, making each in `work_dir`;
/// forgets their thumbnails in `cache`. `progress` hears before each item
/// and at the end.
#[allow(clippy::too_many_arguments)]
pub fn turn(
    library: &Library,
    files: &dyn FileSystem,
    disk: &dyn Storage,
    cache: &ThumbnailCache,
    items: &[MediaItemId],
    turn: QuarterTurn,
    work_dir: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, String> {
    let each = Each {
        library,
        work_dir,
        prefix: TEMPORARY_PREFIX,
        cancel,
        progress,
    };
    each.run(items, &mut |root, id, _within| {
        let path = match video(library, id) {
            Ok(Some(path)) => path,
            Ok(None) => return Outcome::Kept("it is no longer a video in the library".to_owned()),
            Err(error) => return Outcome::Kept(error),
        };
        let source = path.resolve(root);
        let before = match identity(&source) {
            Ok(before) => before,
            Err(error) => return Outcome::Kept(format!("cannot read its file: {error}")),
        };
        if let Err(why) = room(
            disk,
            &[
                (work_dir, before.0, "the cache"),
                (source.parent().unwrap_or(root), before.0, "its folder"),
            ],
        ) {
            return Outcome::Kept(why);
        }
        let edited = match video_edit::turn(&source, turn, work_dir) {
            Ok(edited) => edited,
            Err(Kept::Cancelled) => return Outcome::Cancelled,
            Err(kept) => return Outcome::Kept(kept.to_string()),
        };
        put_in_place(
            library,
            files,
            cache,
            &Made {
                id,
                path: &path,
                source: &source,
                before,
                file: &edited.file,
                saved: 0,
            },
        )
    })
}

/// The file of `id`, if it is still a video out of the Trash.
fn video(library: &Library, id: MediaItemId) -> Result<Option<RelativePath>, String> {
    library
        .run(move |opened| opened.store.item(id))
        .recv_blocking()
        .map_err(|_| "the library is not open".to_owned())?
        .map_err(|error| format!("cannot read it: {error}"))
        .map(|item| {
            item.filter(|item| item.kind == MediaKind::Video && item.trashed_at_unix.is_none())
                .map(|item| item.path)
        })
}

#[cfg(test)]
mod tests;
