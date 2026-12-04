// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Shrink…", in Heavy pictures: the pictures the user selected, one at a
//! time, made smaller as the settings say ([`glister_media::shrink`]),
//! and each that passed every gate put in its original's place through
//! the shared replacement step ([`replace::replace_file`]), which sends
//! the original to the Trash for 30 days. Nothing runs unless asked.
//!
//! Only the selected items are read, each again just before it is made,
//! and only those still heavy under the current settings, by the store's
//! rule. Its smaller copy replaces it only if its file is still the one
//! read: another replacement or an undo meanwhile keeps it. Each is made in the working
//! folder under the user's cache ([`glister_media::shrink::work_dir`]),
//! never beside the original; the replacement step alone writes there.
//! Before each item, both folders must have room for it: the cache its
//! decoded pixels and its result, the library folder its result, each
//! with [`FREE_SPACE_MARGIN`] to spare. An original that changed while
//! its smaller copy was made is kept. A failure or a cancel keeps the
//! item as it is; those replaced before stay replaced, and the library is
//! consistent after each, as the replacement step guarantees.
//!
//! The caller runs this off the main loop at idle priority; `cjxl`
//! inherits it and uses half the processors.

use std::{
    fs, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use glister_domain::{MediaItemId, PhotoEncoding, PhotoRescaling};
use glister_library_store::HeavyPicture;
use glister_media::{
    ThumbnailCache,
    shrink::{self, Encoding, Kept, Request, TEMPORARY_PREFIX},
};

use crate::{folder_import::Storage, library::Library, organise::files::FileSystem, replace};

/// Free space left on each disk after an item's files, in bytes.
pub const FREE_SPACE_MARGIN: u64 = 64 << 20;
/// The most bytes a decoded pixel takes while a picture is made: 16-bit
/// RGB, held twice (decoded and resampled, or both sides of a gate).
const BYTES_PER_PIXEL: u64 = 12;

/// How far the job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// What the job did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Each item shrunk, with its original's file, now in the Trash.
    pub replaced: Vec<(MediaItemId, MediaItemId)>,
    /// The bytes those replacements saved.
    pub saved: u64,
    /// Items kept because their smaller copy saved too little.
    pub too_small: Vec<MediaItemId>,
    /// Items kept for another reason, each with it.
    pub kept: Vec<(MediaItemId, String)>,
    pub cancelled: bool,
}

fn encoding(encoding: PhotoEncoding) -> Encoding {
    match encoding {
        PhotoEncoding::Jpeg => Encoding::Jpeg,
        PhotoEncoding::JpegXl => Encoding::JpegXl,
        PhotoEncoding::JpegXlLossless => Encoding::JpegXlLossless,
    }
}

/// What happened to one item.
enum Outcome {
    Replaced { file: MediaItemId, saved: u64 },
    TooSmall,
    Kept(String),
    Cancelled,
}

/// Shrinks `items`, in their order, as the module says, through `files`
/// and `disk`, making each in `work_dir`; forgets their thumbnails in
/// `cache`. `progress` hears before each item and at the end.
#[allow(clippy::too_many_arguments)]
pub fn shrink(
    library: &Library,
    files: &dyn FileSystem,
    disk: &dyn Storage,
    cache: &ThumbnailCache,
    items: &[MediaItemId],
    work_dir: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, String> {
    let root = library
        .run(|opened| opened.root.clone())
        .recv_blocking()
        .map_err(|_| "The library is not open.".to_owned())?
        .ok_or_else(|| "The library has no folder yet.".to_owned())?;
    prepare(work_dir).map_err(|error| {
        format!(
            "Cannot prepare the working folder {}: {error}",
            work_dir.display()
        )
    })?;
    let threads = std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 2).max(1));
    let total = items.len();
    let mut report = Report::default();
    for (done, &id) in items.iter().enumerate() {
        progress(Progress { done, total });
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        // As it is now: the user may have replaced its file, undone a
        // replacement or changed the settings since the job started.
        let (rescaling, picture) = match current(library, id) {
            Ok((rescaling, Some(picture))) => (rescaling, picture),
            Ok((_, None)) => {
                report
                    .kept
                    .push((id, "no longer worth shrinking".to_owned()));
                continue;
            }
            Err(error) => {
                report.kept.push((id, error));
                continue;
            }
        };
        let job = Job {
            library,
            files,
            disk,
            cache,
            root: &root,
            rescaling,
            work_dir,
            cancel,
            threads,
        };
        match job.run(&picture) {
            Outcome::Replaced { file, saved } => {
                report.replaced.push((id, file));
                report.saved += saved;
            }
            Outcome::TooSmall => report.too_small.push(id),
            Outcome::Kept(why) => report.kept.push((id, why)),
            Outcome::Cancelled => {
                report.cancelled = true;
                break;
            }
        }
    }
    progress(Progress { done: total, total });
    Ok(report)
}

/// The settings, and `id` as the library records it now if it is still
/// worth shrinking under them.
fn current(
    library: &Library,
    id: MediaItemId,
) -> Result<(PhotoRescaling, Option<HeavyPicture>), String> {
    library
        .run(move |opened| {
            let rescaling = opened.store.photo_rescaling()?;
            let picture = opened.store.heavy_picture(rescaling, id)?;
            Ok::<_, glister_library_store::StoreError>((rescaling, picture))
        })
        .recv_blocking()
        .map_err(|_| "the library is not open".to_owned())?
        .map_err(|error| format!("cannot read it: {error}"))
}

/// Makes `work_dir`, and removes what an interrupted job left in it.
fn prepare(work_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(work_dir)?;
    for entry in fs::read_dir(work_dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(TEMPORARY_PREFIX)
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// A file's size and modification time: whether it changed.
fn identity(path: &Path) -> io::Result<(u64, SystemTime)> {
    let metadata = fs::metadata(path)?;
    Ok((metadata.len(), metadata.modified()?))
}

/// What shrinking one item needs.
struct Job<'a> {
    library: &'a Library,
    files: &'a dyn FileSystem,
    disk: &'a dyn Storage,
    cache: &'a ThumbnailCache,
    root: &'a Path,
    rescaling: PhotoRescaling,
    work_dir: &'a Path,
    cancel: &'a AtomicBool,
    threads: usize,
}

impl Job<'_> {
    fn run(&self, picture: &HeavyPicture) -> Outcome {
        let source = picture.path.resolve(self.root);
        let before = match identity(&source) {
            Ok(before) => before,
            Err(error) => return Outcome::Kept(format!("cannot read its file: {error}")),
        };
        let size = before.0;
        let pixels = u64::from(picture.pixel_size.width()) * u64::from(picture.pixel_size.height());
        let folder = source.parent().unwrap_or(self.root);
        for (folder, needed, which) in [
            (
                self.work_dir,
                pixels.saturating_mul(BYTES_PER_PIXEL).saturating_add(size),
                "the cache",
            ),
            (folder, size, "its folder"),
        ] {
            match self.disk.available(folder) {
                Ok(available) if available >= needed.saturating_add(FREE_SPACE_MARGIN) => {}
                Ok(_) => return Outcome::Kept(format!("not enough free space in {which}")),
                Err(error) => {
                    return Outcome::Kept(format!(
                        "cannot tell the free space in {which}: {error}"
                    ));
                }
            }
        }
        let made = shrink::shrink(&Request {
            source: &source,
            encoding: encoding(self.rescaling.encoding),
            long_edge: self.rescaling.long_edge,
            work_dir: self.work_dir,
            cancel: self.cancel,
            threads: self.threads,
        });
        let shrunk = match made {
            Ok(shrunk) => shrunk,
            Err(Kept::Cancelled) => return Outcome::Cancelled,
            Err(Kept::TooSmall { .. }) => return Outcome::TooSmall,
            Err(kept) => return Outcome::Kept(kept.to_string()),
        };
        if identity(&source).ok() != Some(before) {
            return Outcome::Kept("it changed while being shrunk".to_owned());
        }
        // Refused if its file is no longer the one shrunk.
        match replace::replace_file_at(
            self.library,
            self.files,
            self.cache,
            picture.id,
            &shrunk.file,
            Some(&picture.path),
        ) {
            Ok(file) => Outcome::Replaced {
                file,
                saved: shrunk.original_size.saturating_sub(shrunk.size),
            },
            Err(error) => Outcome::Kept(format!("cannot replace it: {error}")),
        }
    }
}

#[cfg(test)]
mod tests;
