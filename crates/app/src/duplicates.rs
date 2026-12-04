// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates: the photos' perceptual signatures, computed in the
//! background, and the groups of copies the interface shows (see
//! `glister_library_store`'s `duplicates` module for what a copy is).
//!
//! The [`Signer`] decodes each photo not signed yet, newest first, at a
//! reduced size, on a thread of its own at idle CPU and I/O priority, and
//! stores the signatures in batches. The indexer asks it to run once it
//! has read the files, so new imports are signed too. A photo that cannot
//! be decoded is recorded as such and not tried again; one whose file is
//! not there now (an unmounted disk) is tried again next time.

use std::{path::Path, time::Instant};

use glister_domain::{MediaItem, MediaItemId};
use glister_library_store::{LibraryStore, PictureSignature, StoreResult, UnreadFile};
use glister_media::ThumbnailError;
use glister_ui_gtk::source::{
    DuplicateGroup, DuplicateItem, DuplicateRemoval, ItemId, RemovedDuplicates,
};
use gtk::gio;

use crate::{
    details::format_name,
    library::{INDEX_BATCH, Library, Rerun},
    source::{Reload, item_id, media_items},
};

/// Signs the photos not signed yet, on a thread of its own at idle
/// priority. One runs at a time: asked while it runs, it looks again once
/// done.
#[derive(Clone, Default)]
pub(crate) struct Signer {
    rerun: Rerun,
}

impl Signer {
    /// Signs the photos not signed yet. `changed` gets a message after
    /// each batch stored, so the interface looks for copies again.
    pub(crate) fn request(&self, library: &Library, changed: &async_channel::Sender<Reload>) {
        let (library, changed) = (library.clone(), changed.clone());
        self.rerun.request("glister-signer", move || {
            // Only when nothing else wants the processor or the disk; the
            // decoders' threads and processes inherit it.
            if let Err(error) = glister_faces::priority::make_current_thread_idle() {
                eprintln!("glister: the signer runs at normal priority: {error}");
            }
            sign_unsigned(&library, &changed);
        });
    }
}

/// Signs the photos not signed yet.
fn sign_unsigned(library: &Library, changed: &async_channel::Sender<Reload>) {
    let started = Instant::now();
    let unsigned = library.run(|opened| {
        opened
            .store
            .photos_without_signature()
            .map(|files| (opened.root.clone(), files))
    });
    let (root, files) = match unsigned.recv_blocking() {
        Ok(Ok((Some(root), files))) => (root, files),
        // A library without a root has no photo.
        Ok(Ok((None, _))) | Err(_) => return,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the photos to sign: {error}");
            return;
        }
    };
    let cancellable = gio::Cancellable::new();
    let mut stored = 0;
    for batch in files.chunks(INDEX_BATCH) {
        let signatures: Vec<_> = batch
            .iter()
            .filter_map(|file| signature(&root, file, &cancellable))
            .collect();
        let count = signatures.len();
        let recorded = library.run(move |opened| opened.store.record_signatures(&signatures));
        match recorded.recv_blocking() {
            Ok(Ok(())) => {
                stored += count;
                // A first pass over a large library takes long: its copies
                // show as they are found.
                if count > 0 {
                    let _ = changed.try_send(Reload::Soon);
                }
            }
            Ok(Err(error)) => {
                eprintln!("glister: cannot store the photos' signatures: {error}");
                break;
            }
            Err(_) => break,
        }
    }
    if stored > 0 {
        glister_profiler::profile!(
            "duplicates: {stored} of {} photos signed in {:.0}ms",
            files.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

/// What to record of `file`: its signature, or none if it cannot be
/// decoded; nothing if it cannot be read now.
fn signature(
    root: &Path,
    file: &UnreadFile,
    cancellable: &gio::Cancellable,
) -> Option<(MediaItemId, Option<PictureSignature>)> {
    let path = file.path.resolve(root);
    // The sandboxed decoders report a missing file as one they cannot
    // decode: it is tried again next time instead.
    if !path.is_file() {
        return None;
    }
    match glister_media::picture_signature(&path, cancellable) {
        Ok(signature) => Some((file.id, Some(signature))),
        Err(ThumbnailError::Decode(_)) => Some((file.id, None)),
        Err(ThumbnailError::Io(_) | ThumbnailError::Cancelled) => None,
    }
}

/// The groups of copies, as the interface shows them, the originals under
/// `root`.
pub(crate) fn groups(store: &LibraryStore, root: &Path) -> StoreResult<Vec<DuplicateGroup>> {
    let started = Instant::now();
    let groups = store.duplicate_groups(glister_media::MAX_CELL_DIFFERENCE)?;
    glister_profiler::profile!(
        "duplicates: {} groups found in {:.2}ms",
        groups.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(groups
        .into_iter()
        .map(|group| DuplicateGroup {
            items: group
                .items
                .iter()
                .map(|(id, item)| shown(item_id(*id), item, root))
                .collect(),
        })
        .collect())
}

/// `item` as Duplicates shows it.
fn shown(id: ItemId, item: &MediaItem, root: &Path) -> DuplicateItem {
    DuplicateItem {
        id,
        file: item.path.resolve(root),
        pixel_size: item.pixel_size.map(|size| {
            if item.orientation.swaps_axes() {
                (size.height(), size.width())
            } else {
                (size.width(), size.height())
            }
        }),
        file_size: item.file_size,
        format: format_name(&item.mime_type),
        aspect_ratio: item.displayed_aspect_ratio(),
    }
}

/// Moves the items `removals` mark to the Trash, as of `now_unix`.
pub(crate) fn remove(
    store: &mut LibraryStore,
    removals: &[DuplicateRemoval],
    now_unix: i64,
) -> StoreResult<RemovedDuplicates> {
    let started = Instant::now();
    let removals: Vec<_> = removals
        .iter()
        .filter_map(|removal| {
            Some(glister_library_store::DuplicateRemoval {
                keep: *media_items(&[removal.keep]).first()?,
                remove: media_items(&removal.remove),
            })
        })
        .collect();
    let removed = store.remove_duplicates(&removals, now_unix)?;
    glister_profiler::profile!(
        "duplicates: {} copies moved to the Trash in {:.2}ms",
        removed.moved.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    let ids = |ids: Vec<_>| ids.into_iter().map(item_id).collect();
    Ok(RemovedDuplicates {
        moved: ids(removed.moved),
        favourites: ids(removed.favourites),
        tagged: ids(removed.tagged),
        in_albums: ids(removed.in_albums),
        skipped: removed.skipped,
    })
}
