// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library folder itself: telling the library it moved, and adding
//! the photos and videos found in it that the library does not hold.
//!
//! [`change_library_folder`] never moves a file, in either mode: it tells
//! the library its folder is now elsewhere (moved, copied to another disk,
//! or mounted at another place), and the items keep their paths under it.
//! It is refused unless the new folder holds the library's files, each
//! at its path and of the size the library records: at least one, and
//! every one the old folder still holds, so that no item goes missing. A library kept organised needs a disk that can move files
//! safely there too.
//!
//! [`scan_library_folder`] lists the library folder as an import lists a
//! folder, leaves out the files at an item's path, then compares the
//! others with the library: a file holding the bytes of an item whose
//! file is there is a copy, not added. [`add_found`] adds the others where
//! they are, read as the indexer reads a file: nothing is copied or
//! moved, and an item is never added twice for a path.

use std::{collections::HashSet, fmt, fs, path::PathBuf, sync::atomic::AtomicBool};

use glister_domain::{ContentHash, MediaItemId, RelativePath};
use gtk::{gio, prelude::*};
use jiff::tz::TimeZone;

use super::{
    ImportError, Listed, Scan, ScanStep, compare, library_folder, list, new_item, on_library,
};
use crate::{
    facts,
    library::Library,
    organise::files::{self, FileSystem, Unsupported},
};

/// Files added per transaction.
const BATCH: usize = 64;

/// Why the library folder was not changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderChangeError {
    /// The folder chosen cannot be found.
    Missing(PathBuf),
    /// None of the library's files are in the folder chosen.
    NoFilesThere,
    /// This many files the library folder holds are not in the folder
    /// chosen: their items would go missing.
    FilesLeft(usize),
    /// The library is kept organised, and the folder's disk cannot move
    /// files safely.
    Unsupported(Unsupported),
    Library(String),
}

impl fmt::Display for FolderChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(folder) => write!(f, "The folder {} cannot be found.", folder.display()),
            Self::NoFilesThere => f.write_str(
                "None of the library's photos and videos are in this folder. Move or copy the \
                 library folder there first, then choose it.",
            ),
            Self::FilesLeft(left) => write!(
                f,
                "{left} of the library's files are in the current library folder but not in \
                 this one. Move or copy all of them there first."
            ),
            Self::Unsupported(unsupported) => write!(
                f,
                "{unsupported} Choose \u{201c}Don't touch my files\u{201d} to use this folder."
            ),
            Self::Library(error) => write!(f, "The library failed: {error}"),
        }
    }
}

impl From<ImportError> for FolderChangeError {
    fn from(error: ImportError) -> Self {
        Self::Library(error.to_string())
    }
}

/// Gives the library `folder` as its folder: a library without one takes
/// it; a library with one is told it moved there (see the module's
/// documentation), checking the disk through `files` if it is kept
/// organised.
pub fn change_library_folder(
    library: &Library,
    folder: PathBuf,
    files: &dyn FileSystem,
) -> Result<(), FolderChangeError> {
    let folder = match folder.canonicalize() {
        Ok(canonical) if canonical.is_dir() => canonical,
        _ => return Err(FolderChangeError::Missing(folder)),
    };
    // No file moves between the check and the change: a run of organising
    // holds this lock, and sees the change before its next batch.
    let _files = library.lock_files();
    let (old, keep, stored) = on_library(library, |opened| {
        Ok((
            opened.root.clone(),
            opened.store.keep_organised()?,
            opened.store.stored_files()?,
        ))
    })?;
    let Some(old) = old else {
        return Ok(super::set_library_folder(library, folder)?);
    };
    let old = old.canonicalize().ok();
    if old.as_ref() == Some(&folder) {
        return Ok(());
    }
    // A file of another size at an item's path is another file.
    let holds = |path: PathBuf, size: u64| {
        fs::symlink_metadata(path).is_ok_and(|found| found.is_file() && found.len() == size)
    };
    let (mut found, mut left) = (0, 0);
    for file in &stored {
        if holds(file.path.resolve(&folder), file.size) {
            found += 1;
        } else if old
            .as_ref()
            .is_some_and(|old| holds(file.path.resolve(old), file.size))
        {
            left += 1;
        }
    }
    if left > 0 {
        return Err(FolderChangeError::FilesLeft(left));
    }
    if found == 0 && !stored.is_empty() {
        return Err(FolderChangeError::NoFilesThere);
    }
    if keep {
        files::check(files, &folder).map_err(FolderChangeError::Unsupported)?;
    }
    on_library(library, move |opened| {
        opened.store.change_library_root(&folder)?;
        opened.root = Some(folder);
        Ok(())
    })?;
    Ok(())
}

/// Lists the library folder and finds the photos and videos the library
/// does not hold (see the module's documentation): `new` in the scan
/// returned, by their path under the library folder. `step` is told how
/// far it is; it stops with [`ImportError::Cancelled`] once `cancel` is
/// set.
pub fn scan_library_folder(
    library: &Library,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Scan, ImportError> {
    let root = library_folder(library)?;
    let source = gio::File::for_path(&root);
    let mut scan = Scan::default();
    let listed = list(
        &source,
        vec![Listed::whole(source.clone(), None)],
        &root,
        &mut scan,
        cancel,
        step,
    )?;
    let held = held_paths(library)?;
    let unheld = listed
        .into_iter()
        .filter(|file| RelativePath::new(&file.path).is_some_and(|path| !held.contains(&path)))
        .collect();
    let uri = String::from(source.uri());
    let remembered = on_library(library, move |opened| opened.store.source_file_hashes(&uri))?;
    compare(library, &root, unheld, &remembered, &mut scan, cancel, step)?;
    Ok(scan)
}

/// The path of every item, those in the Trash included.
fn held_paths(library: &Library) -> Result<HashSet<RelativePath>, ImportError> {
    on_library(library, |opened| {
        Ok(opened
            .store
            .stored_files()?
            .into_iter()
            .map(|file| file.path)
            .collect())
    })
}

/// What adding the files found in the library folder did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Added {
    pub added: usize,
    /// Files gone, or no longer regular files, or unreadable.
    pub unreadable: usize,
    /// Whether it was cancelled before its last file.
    pub cancelled: bool,
}

/// Adds the files `scan` found in the library folder where they are, as
/// items of the import `batch`, each read as the indexer reads a file.
/// Holds the library's files lock: no file is moved or placed meanwhile.
/// A file an item holds by now is left out. Once `cancel` is set, it
/// stops after the current batch.
pub fn add_found(
    library: &Library,
    scan: &Scan,
    batch: i64,
    cancel: &AtomicBool,
) -> Result<Added, ImportError> {
    let root = library_folder(library)?;
    let zone = TimeZone::system();
    let _files = library.lock_files();
    let held = held_paths(library)?;
    let mut added = Added::default();
    for chunk in scan.new.chunks(BATCH) {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            added.cancelled = true;
            break;
        }
        let mut items = Vec::with_capacity(chunk.len());
        let mut read = Vec::with_capacity(chunk.len());
        for file in chunk {
            let Some(path) = RelativePath::new(&file.path).filter(|path| !held.contains(path))
            else {
                continue;
            };
            let at = path.resolve(&root);
            let facts = fs::symlink_metadata(&at)
                .is_ok_and(|metadata| metadata.is_file())
                .then(|| facts::read_file(&at, file.kind, &zone))
                .flatten();
            let Some(facts) = facts else {
                added.unreadable += 1;
                continue;
            };
            let length = facts.file_size.unwrap_or(file.size);
            items.push(new_item(file, &facts, path, length, batch));
            read.push((file.hash, facts));
        }
        if items.is_empty() {
            continue;
        }
        added.added += items.len();
        let zone = zone.clone();
        on_library(library, move |opened| {
            let ids = opened.store.insert_items(&items)?;
            let hashes: Vec<(MediaItemId, ContentHash)> = ids
                .iter()
                .zip(&read)
                .filter_map(|(id, (hash, _))| Some((*id, (*hash)?)))
                .collect();
            opened.store.record_content_hashes(&hashes)?;
            let facts: Vec<_> = ids
                .into_iter()
                .zip(read)
                .map(|(id, (_, facts))| (id, facts))
                .collect();
            opened.store.record_file_facts(&facts, &zone)?;
            Ok(())
        })?;
    }
    if added.added + added.unreadable > 0 {
        eprintln!(
            "glister: library folder: {} files found added, {} could not be read",
            added.added, added.unreadable
        );
    }
    Ok(added)
}

#[cfg(test)]
mod tests;
