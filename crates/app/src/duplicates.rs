// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates: the photos' perceptual signatures, computed in the
//! background, and the groups of copies the interface shows (see
//! `glister_library_store`'s `duplicates` module for what a copy is).
//!
//! The [`Signer`] decodes each photo not signed yet, newest first, at a
//! reduced size (a picture other than a JPEG from its cached thumbnail,
//! `ThumbnailCache::unedited_picture`), on a thread of its own at idle CPU
//! and I/O priority, and
//! stores the signatures in batches. The indexer asks it to run once it
//! has read the files, so new imports are signed too, and tells the
//! interface after each batch, without reading the timeline again. A
//! photo that cannot be decoded is recorded as such and not tried again;
//! one whose file is not there now (an unmounted disk) is tried again
//! next time.

use std::{collections::HashSet, path::Path, time::Instant};

use glister_domain::{MediaItem, MediaItemId};
use glister_library_store::{
    LibraryStore, OrientationChanged, PictureSignature, StoreResult, Unmerged, UnreadFile,
};
use glister_media::{ThumbnailCache, ThumbnailError};
use glister_ui_gtk::source::{
    DuplicateGroup, DuplicateItem, DuplicateRemoval, ItemId, RemovedDuplicates,
};
use gtk::gio;

use crate::{
    details::format_name,
    library::{INDEX_BATCH, Library, Rerun},
    source::{item_id, media_items, thumbnail_key},
};

/// Signs the photos not signed yet, on a thread of its own at idle
/// priority. One runs at a time: asked while it runs, it looks again once
/// done.
#[derive(Clone)]
pub(crate) struct Signer {
    rerun: Rerun,
    /// Gets a message after each batch stored, so the interface looks for
    /// copies again.
    signed: async_channel::Sender<()>,
    /// The grid's thumbnails, which sign a picture other than a JPEG.
    thumbnails: ThumbnailCache,
}

impl Signer {
    pub(crate) fn new(signed: async_channel::Sender<()>, thumbnails: ThumbnailCache) -> Self {
        Self {
            rerun: Rerun::default(),
            signed,
            thumbnails,
        }
    }

    /// Signs the photos not signed yet.
    pub(crate) fn request(&self, library: &Library) {
        let (library, changed, thumbnails) = (
            library.clone(),
            self.signed.clone(),
            self.thumbnails.clone(),
        );
        self.rerun.request("glister-signer", move || {
            // Only when nothing else wants the processor or the disk; the
            // decoders' threads and processes inherit it.
            if let Err(error) = glister_faces::priority::make_current_thread_idle() {
                eprintln!("glister: the signer runs at normal priority: {error}");
            }
            sign_unsigned(&library, &changed, &thumbnails);
        });
    }
}

/// Signs the photos not signed yet.
fn sign_unsigned(
    library: &Library,
    changed: &async_channel::Sender<()>,
    thumbnails: &ThumbnailCache,
) {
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
            .filter_map(|file| signature(&root, file, thumbnails, &cancellable))
            .collect();
        let count = signatures.len();
        let recorded = library.run(move |opened| opened.store.record_signatures(&signatures));
        match recorded.recv_blocking() {
            Ok(Ok(())) => {
                stored += count;
                // A first pass over a large library takes long: its copies
                // show as they are found.
                if count > 0 {
                    let _ = changed.try_send(());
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
    thumbnails: &ThumbnailCache,
    cancellable: &gio::Cancellable,
) -> Option<(MediaItemId, Option<PictureSignature>)> {
    let path = file.path.resolve(root);
    // The sandboxed decoders report a missing file as one they cannot
    // decode: it is tried again next time instead.
    if !path.is_file() {
        return None;
    }
    let key = thumbnail_key(item_id(file.id));
    let signed = match thumbnails.unedited_picture(&key, &path, cancellable) {
        Ok(Some(picture)) => Ok(glister_media::signature_of(&picture)),
        Ok(None) => glister_media::picture_signature(&path, cancellable),
        Err(error) => Err(error),
    };
    match signed {
        Ok(signature) => Some((file.id, Some(signature))),
        Err(ThumbnailError::Decode(_)) => Some((file.id, None)),
        Err(ThumbnailError::Io(_) | ThumbnailError::Cancelled) => None,
    }
}

/// The groups of copies, as the interface shows them, the originals under
/// `root`. A photo whose original is missing takes no part: it must never
/// be the one kept. Only the photos grouped are looked for, and grouping
/// runs again without those missing until none is.
pub(crate) fn groups(store: &LibraryStore, root: &Path) -> StoreResult<Vec<DuplicateGroup>> {
    let started = Instant::now();
    let mut missing = HashSet::new();
    let groups = loop {
        let groups = store.duplicate_groups(glister_media::MAX_CELL_DIFFERENCE, &missing)?;
        let gone: Vec<_> = groups
            .iter()
            .flat_map(|group| &group.items)
            .filter(|(_, item)| !item.path.resolve(root).exists())
            .map(|(id, _)| *id)
            .collect();
        if gone.is_empty() {
            break groups;
        }
        missing.extend(gone);
    };
    let ids: Vec<_> = groups
        .iter()
        .flat_map(|group| group.items.iter().map(|(id, _)| *id))
        .collect();
    let unmerged = store.unmerged(&ids)?;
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
                .map(|(id, item)| shown(item_id(*id), item, root, unmerged.get(id).copied()))
                .collect(),
        })
        .collect())
}

/// `item` as Duplicates shows it.
fn shown(id: ItemId, item: &MediaItem, root: &Path, unmerged: Option<Unmerged>) -> DuplicateItem {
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
        unmerged: unmerged.map(|unmerged| {
            match unmerged {
                Unmerged::TitleOrComment => "Has a title or comment",
                Unmerged::EditedDateOrPlace => "Has an edited date or place",
            }
            .to_owned()
        }),
    }
}

/// Moves the items `removals` mark to the Trash, as of `now_unix`; the
/// kept items whose orientation a copy passed on, as they were and are.
/// Files' own orientations are read under `root`.
pub(crate) fn remove(
    store: &mut LibraryStore,
    root: Option<&Path>,
    removals: &[DuplicateRemoval],
    now_unix: i64,
) -> StoreResult<(RemovedDuplicates, Vec<OrientationChanged>)> {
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
    let file_orientation = |path: &glister_domain::RelativePath| {
        let metadata = glister_media::metadata::read_photo_metadata(&path.resolve(root?)).ok()?;
        glister_domain::Orientation::from_exif(metadata.orientation.exif_value())
    };
    let removed = store.remove_duplicates(&removals, now_unix, &file_orientation)?;
    glister_profiler::profile!(
        "duplicates: {} copies moved to the Trash in {:.2}ms",
        removed.moved.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    let ids = |ids: Vec<_>| ids.into_iter().map(item_id).collect();
    Ok((
        RemovedDuplicates {
            moved: ids(removed.moved),
            favourites: ids(removed.favourites),
            tagged: ids(removed.tagged),
            in_albums: ids(removed.in_albums),
            faces: ids(removed.faces),
            turned: removed
                .turned
                .iter()
                .map(|change| item_id(change.after.id))
                .collect(),
            skipped: removed.skipped,
        },
        removed.turned,
    ))
}
