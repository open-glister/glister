// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Emptying the Trash: the one place Glister deletes a library file for
//! good, by hand ("Delete permanently", "Empty Trash") or 30 days after
//! an item was trashed ([`empty_expired`], at startup).
//!
//! For each item in the Trash, in this order: its file is deleted, then
//! its record (which takes its faces and album and tag memberships along),
//! then its cached thumbnail. An item whose file is missing already loses
//! its record too. An item whose file cannot be deleted, or is refused
//! (not a regular file, or not inside the library folder once symbolic
//! links are resolved), stays in the Trash. See [`delete_file`].
//!
//! It runs on the library thread, never on the GTK main thread.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use glister_domain::{MediaItemId, RelativePath};
use glister_library_store::{LibraryStore, StoreResult};
use glister_media::ThumbnailCache;

use crate::source::{item_id, thumbnail_key};

/// What emptying the Trash did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Emptied {
    /// The items deleted for good.
    pub deleted: Vec<MediaItemId>,
    /// How many of them had lost their file already.
    pub missing: usize,
    /// Items kept in the Trash because their path is not a regular file
    /// inside the library folder.
    pub refused: usize,
    /// Items kept in the Trash because their file could not be deleted.
    pub failed: usize,
}

impl Emptied {
    /// How many items stay in the Trash.
    pub fn kept(&self) -> usize {
        self.refused + self.failed
    }
}

/// What became of one item's file.
#[derive(Debug, PartialEq, Eq)]
enum FileDeletion {
    Deleted,
    /// There was no file to delete.
    Missing,
    /// The path is not one Glister may delete: kept.
    Refused,
    /// Deleting it failed: kept.
    Failed,
}

/// Deletes the file the library records at `stored`, relative to `root`,
/// which must be canonical (absolute, without symbolic links), without
/// ever following a path elsewhere: `stored` must be a plain relative path
/// (no `..`, not absolute), the file a regular file (a symbolic link or a
/// folder is refused, never followed or emptied), and the folder holding
/// it inside `root` once its own symbolic links are resolved.
fn delete_file(root: &Path, stored: &Path) -> FileDeletion {
    let Some(relative) = RelativePath::new(stored) else {
        return FileDeletion::Refused;
    };
    let path = relative.resolve(root);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => return FileDeletion::Refused,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return FileDeletion::Missing,
        Err(_) => return FileDeletion::Failed,
    }
    let folder = path.parent().map(fs::canonicalize);
    match folder {
        Some(Ok(folder)) if folder.starts_with(root) => {}
        Some(Err(_)) => return FileDeletion::Failed,
        _ => return FileDeletion::Refused,
    }
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return FileDeletion::Missing,
        Err(_) => return FileDeletion::Failed,
    }
    // When Glister writes XMP sidecars, the item's sidecar goes here, once
    // its file is gone: it describes nothing any more.
    FileDeletion::Deleted
}

/// Deletes for good those of `items` that are in the Trash: their files
/// under the library folder `root`, their records in `store`, and their
/// thumbnails in `cache`.
pub fn delete_for_good(
    store: &mut LibraryStore,
    root: &Path,
    cache: &ThumbnailCache,
    items: &[MediaItemId],
) -> Result<Emptied, String> {
    empty(root, cache, |delete_file| {
        store.delete_from_trash(items, delete_file)
    })
}

/// Deletes for good the items trashed 30 days or more before `now_unix`,
/// as [`delete_for_good`] does: the Trash emptying itself.
pub fn empty_expired(
    store: &mut LibraryStore,
    root: &Path,
    cache: &ThumbnailCache,
    now_unix: i64,
) -> Result<Emptied, String> {
    empty(root, cache, |delete_file| {
        store.empty_expired_trash(now_unix, delete_file)
    })
}

/// Runs `delete_rows`, the store's call, with the function that deletes
/// each item's file under `root`, then forgets the deleted items'
/// thumbnails.
fn empty(
    root: &Path,
    cache: &ThumbnailCache,
    delete_rows: impl FnOnce(
        &mut dyn FnMut(MediaItemId, &Path) -> bool,
    ) -> StoreResult<Vec<MediaItemId>>,
) -> Result<Emptied, String> {
    // Unavailable (an unmounted drive), every file would look missing.
    let root = canonical_root(root)?;
    let (mut missing, mut refused, mut failed) = (0, 0, 0);
    let deleted = delete_rows(&mut |_, stored| match delete_file(&root, stored) {
        FileDeletion::Deleted => true,
        FileDeletion::Missing => {
            missing += 1;
            true
        }
        FileDeletion::Refused => {
            refused += 1;
            false
        }
        FileDeletion::Failed => {
            failed += 1;
            false
        }
    })
    .map_err(|error| format!("Cannot delete from the Trash: {error}"))?;
    let thumbnails_kept = deleted
        .iter()
        .filter(|item| cache.remove(&thumbnail_key(item_id(**item))).is_err())
        .count();
    if thumbnails_kept > 0 {
        eprintln!("glister: {thumbnails_kept} cached thumbnails of deleted items stay");
    }
    Ok(Emptied {
        deleted,
        missing,
        refused,
        failed,
    })
}

fn canonical_root(root: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(root).map_err(|error| {
        format!(
            "Cannot delete from the Trash: the library folder {} is not available ({error}).",
            root.display()
        )
    })?;
    if canonical.is_dir() {
        Ok(canonical)
    } else {
        Err(format!(
            "Cannot delete from the Trash: the library folder {} is not a folder.",
            root.display()
        ))
    }
}

/// Logs what emptying did, `what` naming it, counts only.
pub fn log(what: &str, emptied: &Emptied) {
    if emptied.deleted.is_empty() && emptied.kept() == 0 {
        return;
    }
    eprintln!(
        "glister: {what}: {} items deleted for good ({} of them already without their file); \
         {} kept in the Trash: {} not a regular file inside the library folder, {} could not \
         be deleted",
        emptied.deleted.len(),
        emptied.missing,
        emptied.kept(),
        emptied.refused,
        emptied.failed,
    );
}

#[cfg(test)]
mod tests;
