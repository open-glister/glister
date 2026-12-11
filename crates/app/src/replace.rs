// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Replacing an item's file with another, and putting a replaced file
//! back: the one step "Replace with…" takes, and that re-encoding heavy
//! pictures and videos will take, given a finished file anywhere and the
//! item. The library's side, and what the item keeps, is in
//! `glister_library_store::replace`.
//!
//! [`replace_file`] **copies** the new file next to the item's file, under
//! that file's stem and its own extension (`IMG_1.png` for `IMG_1.jpg`,
//! `IMG_1-1.jpg` when the name is taken, as an import names a copy). The
//! file given is only read. The item's file stays where it is: it becomes
//! an item of its own in the Trash, which keeps files where they are, and
//! goes with it. The item's XMP sidecar follows the item to its new name.
//! In this order, under the library's files lock:
//!
//! 1. **Copy** to a temporary name in the folder, synced, read back and
//!    checked (as an import copies), and read for its facts.
//! 2. **Journal** the replacement, synced (`journal_replacement`): the
//!    item, both names, the copy's temporary name and identity, and the
//!    sidecar's identity.
//! 3. **Name**: the copy takes its name, then the sidecar takes the new
//!    file's sidecar name; neither ever replaces a name that is taken.
//!    The folder is synced after each.
//! 4. **Commit**: the item points at its new file, its old one goes to
//!    the Trash, and the journal forgets the replacement, in one synced
//!    transaction.
//!
//! A failure before the commit undoes the names (the sidecar back, the
//! copy removed) and forgets the replacement. A crash leaves it
//! journaled: the next start undoes it the same way (`recover`) before
//! anything else reads the library. So an interruption at any point leaves
//! the item with its old file and sidecar, or with its new ones; the old
//! file never moves. Only a name holding the copy itself, by its
//! identity, is ever removed. A copy a crash left before it was journaled
//! keeps the import's temporary name, which the next import into that
//! folder removes.
//!
//! A file made of the item's own (a heavy picture shrunk, a heavy video
//! re-encoded) is the same picture ([`Picture::Same`]): the item keeps
//! what was looked at in it (its face scan, so its faces are not looked
//! for again) and its edits, restated in the new file's pixels. Those may
//! be stored turned otherwise: a JPEG XL holds upright the picture a JPEG
//! or a TIFF holds as its camera or scanner turned it. Both files say
//! how they are turned (`turn_between`), so the edits are turned with
//! the pixels. A file the user chose is another picture.
//!
//! A photo rotated in Glister keeps the user's turn on top of what its
//! file says, whichever file it has: replaced or put back, it is turned
//! from the new file's upright as it was from the old one's.
//!
//! [`put_back`] swaps a replaced file in the Trash and its item's file the
//! same way, without a copy: only the sidecar changes its name, and both
//! files stay where they are.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use glister_domain::PixelSize;
use glister_domain::{MediaItemId, MediaKind, Orientation, RelativePath, media_format};
use glister_edits::Edits;
use glister_library_store::{
    LibraryStore, NewFile, NewPicture, PlacedFile, Replacement, StoreResult,
};
use glister_media::{ThumbnailCache, ThumbnailError};
use glister_metadata_writer::sidecar_path;
use gtk::gio;
use jiff::tz::TimeZone;

use crate::{
    facts,
    folder_import::{self, candidate_name, copy_to_temporary},
    library::{Library, Opened},
    now_unix,
    organise::{
        self,
        files::{Entry, FileSystem, holds, lookup},
    },
    source::{item_id, thumbnail_key},
};

/// The most names tried for the new file.
const MAX_NAMES: u32 = 10_000;

/// Runs `job` on the library thread and waits for it.
fn on_library<T: Send + 'static>(
    library: &Library,
    job: impl FnOnce(&mut Opened) -> StoreResult<T> + Send + 'static,
) -> Result<T, String> {
    library
        .run(job)
        .recv_blocking()
        .map_err(|_| "The library is not open.".to_owned())?
        .map_err(|error| error.to_string())
}

/// The library folder, canonical, and it must be there.
fn library_folder(library: &Library) -> Result<PathBuf, String> {
    let root = on_library(library, |opened| Ok(opened.root.clone()))?;
    organise::library_folder(root).map_err(|error| error.to_string())
}

/// The kind of a file by its name, if Glister imports it.
fn kind_of(file: &Path) -> Option<MediaKind> {
    let extension = file.extension()?.to_str()?;
    media_format(extension).map(|(kind, _)| kind)
}

/// Replaces the file of the photo `item` with a copy of `chosen`, the
/// user's file, which must be a picture Glister can decode; see
/// [`replace_file`]. Returns the replaced file, in the Trash.
pub fn replace_with(
    library: &Library,
    files: &dyn FileSystem,
    cache: &ThumbnailCache,
    item: MediaItemId,
    chosen: &Path,
) -> Result<MediaItemId, String> {
    // A video is refused for what it is by the step itself.
    if kind_of(chosen) == Some(MediaKind::Photo) {
        match glister_media::picture_signature(chosen, &gio::Cancellable::new()) {
            Ok(_) => {}
            Err(ThumbnailError::Io(error)) => {
                return Err(format!("Cannot read {}: {error}.", chosen.display()));
            }
            Err(_) => {
                return Err(format!(
                    "Glister cannot read the picture in {}.",
                    chosen.display()
                ));
            }
        }
    }
    replace_file(library, files, cache, item, chosen)
}

/// What the library knows of the item to replace.
struct Target {
    root: PathBuf,
    kind: MediaKind,
    path: RelativePath,
}

/// The item `item`, if its file may be replaced.
fn target(library: &Library, item: MediaItemId) -> Result<Target, String> {
    let root = library_folder(library)?;
    let found = on_library(library, move |opened| opened.store.item(item))?
        .ok_or_else(|| "That photo is no longer in the library.".to_owned())?;
    if found.trashed_at_unix.is_some() {
        return Err("That photo is in the Trash.".to_owned());
    }
    Ok(Target {
        root,
        kind: found.kind,
        path: found.path,
    })
}

/// The identity of the sidecar of the file at `file`, if it has one.
fn sidecar_of(file: &Path) -> Result<Option<glister_library_store::FileIdentity>, String> {
    match lookup(&sidecar_path(file)).map_err(|error| error.to_string())? {
        Entry::Nothing => Ok(None),
        Entry::File(identity) => Ok(Some(identity)),
        Entry::Other => Err("Its XMP sidecar is not a regular file.".to_owned()),
    }
}

/// The first name beside `from` with its stem and `extension` that no
/// item holds, with nothing on the disk at it or at its sidecar's name.
fn free_name(
    library: &Library,
    root: &Path,
    from: &RelativePath,
    extension: &std::ffi::OsStr,
) -> Result<RelativePath, String> {
    let folder = from.as_path().parent().unwrap_or(Path::new(""));
    let mut name: OsString = from
        .as_path()
        .file_stem()
        .ok_or_else(|| "The photo's file has no name.".to_owned())?
        .to_owned();
    name.push(".");
    name.push(extension);
    let taken = match RelativePath::new(folder) {
        Some(folder) => on_library(library, move |opened| opened.store.paths_under(&folder))?,
        // The library folder itself: the item paths there are taken too.
        None => on_library(library, |opened| {
            Ok(opened
                .store
                .stored_files()?
                .into_iter()
                .map(|file| file.path)
                .collect())
        })?,
    };
    for number in 0..MAX_NAMES {
        let Some(candidate) = RelativePath::new(folder.join(candidate_name(&name, number))) else {
            break;
        };
        if taken.contains(&candidate) {
            continue;
        }
        let path = candidate.resolve(root);
        let free = |path: &Path| lookup(path).map(|entry| entry == Entry::Nothing);
        if free(&path).map_err(|error| error.to_string())?
            && free(&sidecar_path(&path)).map_err(|error| error.to_string())?
        {
            return Ok(candidate);
        }
    }
    Err("The photo's folder has no free name for the new file.".to_owned())
}

/// What the library keeps of the copy at `copy`, of `kind`, to be named
/// `name`, read from it.
fn read_new_file(
    copy: &Path,
    name: &std::ffi::OsStr,
    kind: MediaKind,
    copied: &folder_import::Copied,
) -> Result<NewFile, String> {
    let facts = facts::read_file_and_sidecar(copy, name, None, kind, &TimeZone::system())
        .ok_or_else(|| "Cannot read the new file's copy.".to_owned())?;
    let mime_type = match facts.mime_type {
        Some(mime_type) => mime_type,
        None => copy
            .extension()
            .and_then(|extension| extension.to_str())
            .and_then(media_format)
            .map(|(_, mime_type)| mime_type.to_owned())
            .ok_or_else(|| "The new file's type is unknown.".to_owned())?,
    };
    Ok(NewFile {
        file_size: copied.length,
        mime_type,
        pixel_size: facts.pixel_size,
        orientation: facts.orientation.unwrap_or(Orientation::Normal),
        video_duration: facts.video_duration,
        capture_modes: facts
            .capture
            .map(|capture| capture.modes)
            .unwrap_or_default(),
        content_hash: copied.hash,
        modified_unix: facts.modified_unix,
    })
}

/// Replaces the file of `item`, out of the Trash, with a copy of
/// `new_file`, a finished file anywhere, of the same kind, as the module
/// says, through `files`, and forgets its thumbnail in `cache`. Nothing of
/// `new_file` is changed. Returns the replaced file, in the Trash.
pub fn replace_file(
    library: &Library,
    files: &dyn FileSystem,
    cache: &ThumbnailCache,
    item: MediaItemId,
    new_file: &Path,
) -> Result<MediaItemId, String> {
    replace_file_at(
        library,
        files,
        cache,
        item,
        new_file,
        Picture::Another,
        None,
    )
}

/// What a new file is to the item's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// Another picture.
    Another,
    /// The same picture made again, at its size or resampled, stored
    /// turned as the item's file is or otherwise.
    Same,
}

/// A photo's edits, as text, for its file of `from` stored pixels stored
/// again as `turn` shows them, resampled to `to`. `None` when `to` is not
/// that picture scaled, to the pixel: it was cut, and its edits would
/// land elsewhere.
fn restated_edits(
    edits: &str,
    turn: Orientation,
    from: PixelSize,
    to: PixelSize,
) -> Option<String> {
    let (from, to) = ((from.width(), from.height()), (to.width(), to.height()));
    let turned = if turn.swaps_axes() {
        (from.1, from.0)
    } else {
        from
    };
    // Each side rounded to a pixel: the two shapes differ by less than
    // one, on the scale of the larger.
    let skew =
        (u64::from(turned.0) * u64::from(to.1)).abs_diff(u64::from(turned.1) * u64::from(to.0));
    if skew > u64::from(turned.0.max(turned.1)) {
        return None;
    }
    if (turn, turned) == (Orientation::Normal, to) {
        return Some(edits.to_owned());
    }
    let (mirrored, quarter_turns) = turn.parts();
    Some(
        Edits::from_text(edits)
            .turned(mirrored, quarter_turns, from)
            .resampled(turned, to)
            .to_text(),
    )
}

/// The orientation the photo at `file` states itself, its sidecar left
/// aside: upright when it says nothing, or cannot be read. A video
/// counts as upright: it has no edits and no rotation of its own for a
/// turn to change, and reading one means playing into it.
fn own_orientation(file: &Path) -> Orientation {
    if kind_of(file) != Some(MediaKind::Photo) {
        return Orientation::Normal;
    }
    let name = file.file_name().unwrap_or_default();
    facts::read_file_and_sidecar(file, name, None, MediaKind::Photo, &TimeZone::system())
        .and_then(|facts| facts.orientation)
        .unwrap_or(Orientation::Normal)
}

/// The orientation that shows the stored pixels of a file that states
/// `old` as a file that states `new` stores them, both showing the same
/// picture upright: upright as the old one says, then stored as the new
/// one is.
fn turn_between(old: Orientation, new: Orientation) -> Orientation {
    old.then(new.inverse())
}

/// [`replace_file`] with `new_file` being `picture` to the item's file,
/// refused unless the item's file is still `expected`
/// once the files lock is held: `new_file` was made from that file, and
/// another replacement or an undo may have swapped it meanwhile.
pub fn replace_file_at(
    library: &Library,
    files: &dyn FileSystem,
    cache: &ThumbnailCache,
    item: MediaItemId,
    new_file: &Path,
    picture: Picture,
    expected: Option<&RelativePath>,
) -> Result<MediaItemId, String> {
    let Some(kind) = kind_of(new_file) else {
        return Err(format!(
            "{} is not a photo or a video Glister can open.",
            new_file.display()
        ));
    };
    let _files = library.lock_files();
    let target = target(library, item)?;
    if expected.is_some_and(|expected| *expected != target.path) {
        return Err("Its file changed meanwhile.".to_owned());
    }
    match (target.kind, kind) {
        (MediaKind::Photo, MediaKind::Video) => {
            return Err("A video cannot replace a photo.".to_owned());
        }
        (MediaKind::Video, MediaKind::Photo) => {
            return Err("A photo cannot replace a video.".to_owned());
        }
        _ => {}
    }
    let root = &target.root;
    let from = target.path.resolve(root);
    match lookup(&from).map_err(|error| error.to_string())? {
        Entry::File(_) => {}
        Entry::Nothing => return Err("The photo's file is missing.".to_owned()),
        Entry::Other => return Err("The photo's file is not a regular file.".to_owned()),
    }
    let sidecar = sidecar_of(&from)?;
    let extension = new_file
        .extension()
        .ok_or_else(|| "The new file has no extension.".to_owned())?;
    let to = free_name(library, root, &target.path, extension)?;
    let folder = from
        .parent()
        .ok_or_else(|| "The photo's file has no folder.".to_owned())?;
    let mut suffix = OsString::from(".");
    suffix.push(extension);
    // An undated item is dated by its file's modification time: the new
    // file keeps the old one's.
    let modified = fs::metadata(&from)
        .and_then(|metadata| metadata.modified())
        .ok();
    let copied = copy_to_temporary(
        &gio::File::for_path(new_file),
        modified,
        &suffix,
        folder,
        &folder_import::Disk,
        &mut |_| {},
    )
    .map_err(|error| format!("Cannot copy the new file: {error:?}"))?;
    let name = to.as_path().file_name().unwrap_or_default();
    let new = read_new_file(&copied.temporary, name, kind, &copied)?;
    let turn = turn_between(own_orientation(&from), new.orientation);
    let picture = match picture {
        Picture::Another => NewPicture::Another,
        Picture::Same => NewPicture::Same {
            edits: restated_edits,
        },
    };
    let Ok(Entry::File(identity)) = lookup(&copied.temporary) else {
        return Err("The new file's copy is gone.".to_owned());
    };
    let temporary = copied
        .temporary
        .file_name()
        .and_then(|name| RelativePath::new(target.path.as_path().with_file_name(name)))
        .ok_or_else(|| "The new file's copy has no name.".to_owned())?;
    let replacement = Replacement {
        item,
        from: target.path.clone(),
        to,
        placed: Some(PlacedFile {
            temporary,
            file: identity,
        }),
        sidecar,
    };
    on_library(library, {
        let replacement = replacement.clone();
        move |opened| opened.store.journal_replacement(&replacement)
    })?;
    // Journaled: from now on, undoing removes the copy.
    let copy = copied.temporary.keep().map_err(|error| error.to_string())?;
    let named = (|| {
        files.rename(&copy, &replacement.to.resolve(root))?;
        files.sync_folder(folder)?;
        follow_sidecar(files, root, &replacement)
    })();
    let committed = named
        .map_err(|error| format!("Cannot give the new file its name: {error}"))
        .and_then(|()| {
            on_library(library, move |opened| {
                opened
                    .store
                    .replace_file(item, &new, turn, picture, now_unix())
            })
        });
    match committed {
        Ok(file) => {
            forget_thumbnails(cache, &[item]);
            Ok(file)
        }
        Err(error) => Err(abandon(library, files, root, &replacement, error)),
    }
}

/// Puts `file`, a replaced file in the Trash, back as its item's file,
/// and the item's file in the Trash in its place, as the module says,
/// through `files`; forgets both thumbnails in `cache`. Returns the item.
pub fn put_back(
    library: &Library,
    files: &dyn FileSystem,
    cache: &ThumbnailCache,
    file: MediaItemId,
) -> Result<MediaItemId, String> {
    let _files = library.lock_files();
    let root = library_folder(library)?;
    let replaced = on_library(library, move |opened| opened.store.replaced_file(file))?
        .ok_or_else(|| "That file is no longer a replaced one in the Trash.".to_owned())?;
    let (from, to) = (
        replaced.item_path.resolve(&root),
        replaced.file_path.resolve(&root),
    );
    let turn = turn_between(own_orientation(&from), own_orientation(&to));
    match lookup(&to).map_err(|error| error.to_string())? {
        Entry::File(_) => {}
        _ => return Err("The original is missing.".to_owned()),
    }
    let sidecar = sidecar_of(&from)?;
    if sidecar.is_some()
        && lookup(&sidecar_path(&to)).map_err(|error| error.to_string())? != Entry::Nothing
    {
        return Err("Another file has the name the photo's XMP sidecar would take.".to_owned());
    }
    let item = replaced.item;
    let replacement = Replacement {
        item,
        from: replaced.item_path,
        to: replaced.file_path,
        placed: None,
        sidecar,
    };
    on_library(library, {
        let replacement = replacement.clone();
        move |opened| opened.store.journal_replacement(&replacement)
    })?;
    let committed = follow_sidecar(files, &root, &replacement)
        .map_err(|error| format!("Cannot move the XMP sidecar: {error}"))
        .and_then(|()| {
            on_library(library, move |opened| {
                opened.store.put_back(file, turn, now_unix())
            })
        });
    match committed {
        Ok(item) => {
            forget_thumbnails(cache, &[item, file]);
            Ok(item)
        }
        Err(error) => Err(abandon(library, files, &root, &replacement, error)),
    }
}

/// Gives `replacement`'s sidecar, if any, the new file's sidecar name,
/// then syncs both folders.
fn follow_sidecar(
    files: &dyn FileSystem,
    root: &Path,
    replacement: &Replacement,
) -> io::Result<()> {
    if replacement.sidecar.is_none() {
        return Ok(());
    }
    let (from, to) = (replacement.from.resolve(root), replacement.to.resolve(root));
    files.rename(&sidecar_path(&from), &sidecar_path(&to))?;
    sync_folders(files, &from, &to)
}

/// Syncs the folders of `one` and `other`.
fn sync_folders(files: &dyn FileSystem, one: &Path, other: &Path) -> io::Result<()> {
    let (Some(one), Some(other)) = (one.parent(), other.parent()) else {
        return Ok(());
    };
    files.sync_folder(one)?;
    if other != one {
        files.sync_folder(other)?;
    }
    Ok(())
}

/// `replacement` failed with `error` before it was committed, as far as
/// this run can tell: undone, if the library confirms it is still
/// journaled. If it cannot, the next start undoes it, or finds it was
/// committed. Returns the message to show.
fn abandon(
    library: &Library,
    files: &dyn FileSystem,
    root: &Path,
    replacement: &Replacement,
    error: String,
) -> String {
    let journaled = on_library(library, |opened| opened.store.journaled_replacements());
    let still = matches!(&journaled, Ok(journal) if journal.contains(replacement));
    if !still {
        eprintln!("glister: replace: an unfinished replacement is left for the next start");
        return error;
    }
    let item = replacement.item;
    let undone = undo(files, root, replacement)
        .map_err(|error| error.to_string())
        .and_then(|()| on_library(library, move |opened| opened.store.forget_replacement(item)));
    if let Err(undoing) = undone {
        eprintln!("glister: replace: undoing failed, left for the next start: {undoing}");
    }
    error
}

/// Undoes the names `replacement` changed, never touching the item's
/// file: its sidecar goes back to its name, if free, and the copy is
/// removed, wherever it is, if it was one; the folders are synced.
fn undo(files: &dyn FileSystem, root: &Path, replacement: &Replacement) -> io::Result<()> {
    let (from, to) = (replacement.from.resolve(root), replacement.to.resolve(root));
    if let Some(sidecar) = replacement.sidecar {
        let (moved, back) = (sidecar_path(&to), sidecar_path(&from));
        if holds(&moved, sidecar) {
            if lookup(&back)? != Entry::Nothing {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "another file took the name of the sidecar to put back",
                ));
            }
            files.rename(&moved, &back)?;
        }
    }
    if let Some(placed) = &replacement.placed {
        for name in [placed.temporary.resolve(root), to.clone()] {
            if holds(&name, placed.file) {
                files.unlink(&name)?;
            }
        }
    }
    sync_folders(files, &from, &to)
}

/// Undoes the replacements a crash left journaled, in the library folder
/// `root`, through `files`: run as the library opens, before anything
/// reads it. Each undone is forgotten; one that cannot be, or any while
/// the library folder is not there (an unmounted disk), stays for the
/// next start.
pub(crate) fn recover(store: &mut LibraryStore, root: Option<&Path>, files: &dyn FileSystem) {
    let replacements = match store.journaled_replacements() {
        Ok(replacements) if replacements.is_empty() => return,
        Ok(replacements) => replacements,
        Err(error) => {
            eprintln!("glister: replace: cannot read the journal: {error}");
            return;
        }
    };
    let Ok(root) = organise::library_folder(root.map(Path::to_owned)) else {
        eprintln!(
            "glister: replace: {} unfinished replacements wait for the library folder",
            replacements.len()
        );
        return;
    };
    let mut undone = 0;
    for replacement in &replacements {
        let forgotten = undo(files, &root, replacement)
            .map_err(|error| error.to_string())
            .and_then(|()| {
                store
                    .forget_replacement(replacement.item)
                    .map_err(|error| error.to_string())
            });
        match forgotten {
            Ok(()) => undone += 1,
            Err(error) => eprintln!("glister: replace: cannot undo a replacement: {error}"),
        }
    }
    eprintln!("glister: replace: {undone} replacements a stop interrupted were undone");
}

/// Forgets the cached thumbnails of `items` in `cache`, whose files
/// changed: they are made again from their files when next shown.
pub(crate) fn forget_thumbnails(cache: &ThumbnailCache, items: &[MediaItemId]) {
    for item in items {
        if let Err(error) = cache.remove(&thumbnail_key(item_id(*item))) {
            eprintln!("glister: a cached thumbnail stays: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
