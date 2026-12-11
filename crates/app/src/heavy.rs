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
//! inherits it and uses the threads "Settings → Background work" gives.
//!
//! Heavy videos ([`crate::heavy_videos`]) and videos turned
//! ([`crate::video_edits`]) share the loop over the items (`Each`), the
//! free-space check and the last step (`put_in_place`). Those jobs run
//! one after the other, whoever started them: each replaces files in the
//! order its undo is recorded, once it ends.

use std::{
    fs, io,
    path::Path,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use glister_domain::{MediaItemId, PhotoEncoding, PhotoRescaling, RelativePath};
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
    /// Items finished.
    pub done: usize,
    pub total: usize,
    /// How far the item under way is, in thousandths: a video takes
    /// minutes.
    pub within: u16,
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
pub(crate) enum Outcome {
    Replaced { file: MediaItemId, saved: u64 },
    TooSmall,
    Kept(String),
    Cancelled,
}

/// Held by the job replacing files under way: the next waits for it.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Why an item selected is no longer made smaller.
pub(crate) const NO_LONGER_HEAVY: &str = "no longer worth shrinking";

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
    let threads = background_threads(library);
    let each = Each {
        library,
        work_dir,
        prefix: TEMPORARY_PREFIX,
        cancel,
        progress,
    };
    each.run(items, &mut |root, id, _within| {
        // As it is now: the user may have replaced its file, undone a
        // replacement or changed the settings since the job started.
        let (rescaling, picture) = match current(library, id) {
            Ok((rescaling, Some(picture))) => (rescaling, picture),
            Ok((_, None)) => return Outcome::Kept(NO_LONGER_HEAVY.to_owned()),
            Err(error) => return Outcome::Kept(error),
        };
        let job = Job {
            library,
            files,
            disk,
            cache,
            root,
            rescaling,
            work_dir,
            cancel,
            threads,
        };
        job.run(&picture)
    })
}

/// The threads "Settings → Background work" gives a job on this machine;
/// Balanced's if the library cannot say.
pub(crate) fn background_threads(library: &Library) -> usize {
    library
        .run(|opened| opened.store.background_usage())
        .recv_blocking()
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
        .threads_here()
}

/// What [`Each::run`] does to one item, given the library folder, the
/// item, and how to tell how far it is (0 to 1).
pub(crate) type OneItem<'a> = dyn FnMut(&Path, MediaItemId, &dyn Fn(f64)) -> Outcome + 'a;

/// The loop both kinds of heavy item share: one item at a time, in
/// order, progress before each and at the end, the working folder cleaned
/// of what a crash left first, and a cancel heard between items.
pub(crate) struct Each<'a> {
    pub library: &'a Library,
    pub work_dir: &'a Path,
    /// The start of the names of the working files to clean up.
    pub prefix: &'a str,
    pub cancel: &'a AtomicBool,
    pub progress: &'a dyn Fn(Progress),
}

impl Each<'_> {
    /// Runs `one` on each of `items`, once the job before has ended.
    pub(crate) fn run(&self, items: &[MediaItemId], one: &mut OneItem) -> Result<Report, String> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let root = self
            .library
            .run(|opened| opened.root.clone())
            .recv_blocking()
            .map_err(|_| "The library is not open.".to_owned())?
            .ok_or_else(|| "The library has no folder yet.".to_owned())?;
        prepare(self.work_dir, self.prefix).map_err(|error| {
            format!(
                "Cannot prepare the working folder {}: {error}",
                self.work_dir.display()
            )
        })?;
        let total = items.len();
        let mut report = Report::default();
        for (done, &id) in items.iter().enumerate() {
            (self.progress)(Progress {
                done,
                total,
                within: 0,
            });
            if self.cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let within = |share: f64| {
                (self.progress)(Progress {
                    done,
                    total,
                    within: (share.clamp(0.0, 1.0) * 1000.0) as u16,
                });
            };
            match one(&root, id, &within) {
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
        (self.progress)(Progress {
            done: total,
            total,
            within: 0,
        });
        Ok(report)
    }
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

/// Makes `work_dir`, and removes what an interrupted job left in it: the
/// files whose names start with `prefix`.
fn prepare(work_dir: &Path, prefix: &str) -> io::Result<()> {
    fs::create_dir_all(work_dir)?;
    for entry in fs::read_dir(work_dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(prefix) && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// A file's size and modification time: whether it changed.
pub(crate) fn identity(path: &Path) -> io::Result<(u64, SystemTime)> {
    let metadata = fs::metadata(path)?;
    Ok((metadata.len(), metadata.modified()?))
}

/// Whether each folder has room for the bytes it needs, with
/// [`FREE_SPACE_MARGIN`] to spare; why not otherwise. Each folder is
/// named in messages as its `which` says.
pub(crate) fn room(disk: &dyn Storage, needs: &[(&Path, u64, &str)]) -> Result<(), String> {
    for &(folder, needed, which) in needs {
        match disk.available(folder) {
            Ok(available) if available >= needed.saturating_add(FREE_SPACE_MARGIN) => {}
            Ok(_) => return Err(format!("not enough free space in {which}")),
            Err(error) => {
                return Err(format!("cannot tell the free space in {which}: {error}"));
            }
        }
    }
    Ok(())
}

/// What [`put_in_place`] needs to know of the item.
pub(crate) struct Made<'a> {
    pub id: MediaItemId,
    /// Its file, as the library recorded it when it was read.
    pub path: &'a RelativePath,
    /// That file on disk.
    pub source: &'a Path,
    /// Its [`identity`] before it was read.
    pub before: (u64, SystemTime),
    /// The smaller copy, finished.
    pub file: &'a Path,
    /// What it is to the item's file.
    pub picture: replace::Picture,
    pub saved: u64,
}

/// Puts `made.file` in its item's place through the shared replacement
/// step, unless the original changed while it was made.
pub(crate) fn put_in_place(
    library: &Library,
    files: &dyn FileSystem,
    cache: &ThumbnailCache,
    made: &Made,
) -> Outcome {
    if identity(made.source).ok() != Some(made.before) {
        return Outcome::Kept("it changed meanwhile".to_owned());
    }
    // Refused if its file is no longer the one shrunk.
    match replace::replace_file_at(
        library,
        files,
        cache,
        made.id,
        made.file,
        made.picture,
        Some(made.path),
    ) {
        Ok(file) => Outcome::Replaced {
            file,
            saved: made.saved,
        },
        Err(error) => Outcome::Kept(format!("cannot replace it: {error}")),
    }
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
        if let Err(why) = room(
            self.disk,
            &[
                (
                    self.work_dir,
                    pixels.saturating_mul(BYTES_PER_PIXEL).saturating_add(size),
                    "the cache",
                ),
                (folder, size, "its folder"),
            ],
        ) {
            return Outcome::Kept(why);
        }
        let made = shrink::shrink(&Request {
            source: &source,
            encoding: encoding(self.rescaling.encoding),
            long_edge: self.rescaling.long_edge,
            quality: self.rescaling.quality,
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
        put_in_place(
            self.library,
            self.files,
            self.cache,
            &Made {
                id: picture.id,
                path: &picture.path,
                source: &source,
                before,
                file: &shrunk.file,
                picture: replace::Picture::Same,
                saved: shrunk.original_size.saturating_sub(shrunk.size),
            },
        )
    }
}

#[cfg(test)]
mod tests;
