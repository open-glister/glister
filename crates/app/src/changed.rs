// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library check for files changed outside Glister, run once when the
//! library opens, in the background.
//!
//! Each file the library has read is compared with the size and
//! modification time it had then: one `stat` per file, and no file is
//! read unless it changed. Then only its header is read, for the facts
//! the library keeps (`crate::facts`). The files go one folder at a time,
//! in batches of [`INDEX_BATCH`]: one library job per batch with
//! something to record, none for a batch found as it was. The check stops
//! between two files once cancelled.
//!
//! A changed file stays the same item, with all that is its own; its
//! facts are read again, and what was made from its bytes is made again:
//! its thumbnail, its perceptual signature and its face scan
//! (`glister_library_store`'s `changed` module). A face rescan keeps the
//! faces the user named, even where the picture no longer shows them.
//! Nothing is written to a file, and no item leaves the library. A
//! missing file is not a changed one: Missing files lists it.

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use glister_domain::{MediaItemId, RelativePath};
use glister_library_store::{FileFacts, StoredFile};
use glister_media::ThumbnailCache;
use jiff::tz::TimeZone;

use crate::{
    facts,
    folder_import::unix_seconds,
    library::{INDEX_BATCH, Library},
    missing::available_root,
    replace::forget_thumbnails,
};

/// What the check found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The items whose files changed, read again.
    pub changed: Vec<MediaItemId>,
    /// Whether it stopped before the end.
    pub cancelled: bool,
}

/// What a batch of files showed, for the library to record.
#[derive(Debug, Default)]
struct Seen {
    /// Files as they were read, whose modification time was not known.
    unchanged: Vec<(MediaItemId, RelativePath, i64)>,
    /// Files changed since, with what they say now.
    changed: Vec<(MediaItemId, RelativePath, FileFacts)>,
}

impl Seen {
    fn is_empty(&self) -> bool {
        self.unchanged.is_empty() && self.changed.is_empty()
    }
}

/// Looks for the files of `library` changed since it read them, as the
/// module says, until `cancel` is set; forgets their thumbnails in `cache`.
/// Refused while the library folder is not there.
pub fn check(
    library: &Library,
    cache: &ThumbnailCache,
    cancel: &AtomicBool,
) -> Result<Report, String> {
    let listed = library
        .run(|opened| {
            Ok::<_, String>((
                opened.root.clone(),
                opened
                    .store
                    .read_files()
                    .map_err(|error| format!("Cannot look for changed files: {error}"))?,
            ))
        })
        .recv_blocking()
        .map_err(|_| "The library is not open.".to_owned())??;
    // A library without a folder has no item.
    let (Some(root), files) = listed else {
        return Ok(Report::default());
    };
    let root = available_root(&root)?;
    let zone = TimeZone::system();
    check_files(&root, files, cancel, &zone, |seen| {
        let zone = zone.clone();
        let recorded = library
            .run(move |opened| {
                opened
                    .store
                    .record_checked_files(&seen.unchanged, &seen.changed, &zone)
            })
            .recv_blocking()
            .map_err(|_| "The library is not open.".to_owned())?
            .map_err(|error| format!("Cannot record the changed files: {error}"))?;
        forget_thumbnails(cache, &recorded);
        Ok(recorded)
    })
}

/// Compares `files` under `root` with the disk, one folder at a time, and
/// hands each batch with something to record to `record`, which returns
/// the changed items it recorded.
fn check_files(
    root: &Path,
    files: Vec<StoredFile>,
    cancel: &AtomicBool,
    zone: &TimeZone,
    mut record: impl FnMut(Seen) -> Result<Vec<MediaItemId>, String>,
) -> Result<Report, String> {
    let mut folders: BTreeMap<&Path, Vec<&StoredFile>> = BTreeMap::new();
    for file in &files {
        let folder = file.path.as_path().parent().unwrap_or(Path::new(""));
        folders.entry(folder).or_default().push(file);
    }
    let mut report = Report::default();
    for batch in folders.values().flat_map(|files| files.chunks(INDEX_BATCH)) {
        let mut seen = Seen::default();
        for file in batch {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            look_at(root, file, zone, &mut seen);
        }
        if !seen.is_empty() {
            report.changed.extend(record(seen)?);
        }
        if report.cancelled {
            break;
        }
    }
    Ok(report)
}

/// Compares `file`, under `root`, with what the library read, into `seen`.
fn look_at(root: &Path, file: &StoredFile, zone: &TimeZone, seen: &mut Seen) {
    let path = file.path.resolve(root);
    // Missing, or out of reach now: not changed, as far as anyone knows.
    let Ok(metadata) = fs::metadata(&path) else {
        return;
    };
    if !metadata.is_file() {
        return;
    }
    let modified = metadata.modified().ok().map(unix_seconds);
    let changed = metadata.len() != file.size
        || file
            .modified_unix
            .zip(modified)
            .is_some_and(|(then, now)| then != now);
    if changed {
        // A file that cannot be read now is looked at again next time.
        if let Some(facts) = facts::read_file(&path, file.kind, zone) {
            seen.changed.push((file.id, file.path.clone(), facts));
        }
    } else if let (None, Some(modified)) = (file.modified_unix, modified) {
        seen.unchanged.push((file.id, file.path.clone(), modified));
    }
}

#[cfg(test)]
mod tests;
