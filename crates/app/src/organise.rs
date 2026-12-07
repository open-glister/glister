// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Keeping the library organised ("Keep my library organised"): each
//! item's file, with its XMP sidecar, moves into the Year/Month/Day folder
//! of its date under the library folder. Items in the Trash stay where
//! they are; a file already in its day folder stays, whatever its name,
//! and so does one in a folder that a symbolic link leads to, out of the
//! library folder.
//!
//! An item's date is its capture time; an item without one is dated, as
//! an import dates a file, by when its file was last modified, on this
//! computer's clock. So an import and organising agree on every folder.
//!
//! A run first settles the moves an earlier run left unfinished (see
//! below), then moves the files not in their day folder, a batch of
//! `BATCH` (64) items at a time, under the library's files lock (no sidecar is
//! written meanwhile), each batch in this order:
//!
//! 1. **Plan**: each file's day folder (made if missing), and its first
//!    free name there, as an import names a copy (`IMG_1.jpg`,
//!    `IMG_1-1.jpg`…): no file on the disk at it or at its sidecar's name,
//!    and no item's. The file's identity on the disk is noted, and its
//!    sidecar's.
//! 2. **Journal**: the moves are written to the library database, synced
//!    (`LibraryStore::journal_moves`), before any file changes.
//! 3. **Link**: the sidecar, then the file, get their new names as hard
//!    links. No byte is copied, and a name that is taken is never
//!    replaced: that move fails and is not made.
//! 4. **Settle**: see below.
//! 5. **Forget**: the settled moves leave the journal; folders the files
//!    left empty are removed. A move a step of settling failed for stays
//!    journaled: the next run settles it again, and until then its item
//!    gets no other move.
//!
//! Settling a move finds where its file is by its identity: at its new
//! name (linked), else at its old one. The folders of both names are
//! synced, then its item is pointed at that name, in one transaction for
//! the batch, unless it points at neither name any more (relinked or
//! deleted meanwhile): then a file at both names keeps only its old one.
//! The other name is then removed if it is the file (set aside first, so
//! that another file put there is never removed), the sidecar follows the
//! file, and the folders are synced again. A name set aside when a crash
//! came is put back first. So a crash at any step leaves each item
//! pointing at a name that holds its file; the next run, in either mode,
//! settles what the journal holds, and the result is as if the run had
//! stopped before or after that move. A file found at neither name was
//! moved or deleted outside Glister: its item is left as it is, missing.
//!
//! Pausing waits between batches, the files lock released. Stopping ends
//! the run after the file being linked; the batch is settled, and what is
//! left waits for the next run.

pub mod files;
#[cfg(test)]
pub(crate) mod tests;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use glister_domain::{MediaItemId, RelativePath};
use glister_library_store::{FileMove, PlacedItem, StoreResult};
use glister_metadata_writer::sidecar_path;
use jiff::tz::TimeZone;

use crate::{
    folder_import::{candidate_name, day_path, local_date, make_folders, wall_clock_date},
    library::{Library, Opened},
};
use files::{Entry, FileSystem, Unsupported, holds, lookup};

/// Items moved per batch: the most a pause waits for, and the longest
/// the files lock is held.
const BATCH: usize = 64;

/// How often a paused run looks whether it may go on.
const PAUSE_POLL: Duration = Duration::from_millis(100);

/// The most names tried in a day folder for one file.
const MAX_NAMES: u32 = 10_000;

/// Why organising cannot run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrganiseError {
    /// The library has no folder yet.
    NoLibraryFolder,
    /// The library folder cannot be found: an unmounted disk.
    LibraryFolderMissing(PathBuf),
    /// The library folder's disk cannot move files safely.
    Unsupported(Unsupported),
    /// The library failed, or a folder could not be synced: the moves
    /// under way stay in the journal, for the next run.
    Failed(String),
}

impl fmt::Display for OrganiseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLibraryFolder => f.write_str("The library has no folder yet."),
            Self::LibraryFolderMissing(folder) => write!(
                f,
                "The library folder {} cannot be found. Is its disk connected?",
                folder.display()
            ),
            Self::Unsupported(unsupported) => unsupported.fmt(f),
            Self::Failed(error) => write!(f, "Organising stopped: {error}"),
        }
    }
}

/// How far a run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Files looked at, of `total` not in their day folder when it began.
    pub done: usize,
    pub total: usize,
    pub moved: usize,
}

/// Why a file was left where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Failure {
    /// It, or its sidecar, is not a regular file.
    NotAFile,
    /// The disk refused a step: the name was taken meanwhile, the day
    /// folder is on another disk, a permission…
    Write,
}

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Files moved into their day folder, those an earlier run left
    /// unfinished included.
    pub moved: usize,
    /// Items whose file is missing: left as they are.
    pub missing: usize,
    /// Each file left where it is: why, and the system's error.
    pub failed: Vec<(Failure, String)>,
    /// Whether it stopped before its last file.
    pub stopped: bool,
}

impl Report {
    /// How many files were left for `failure`.
    pub fn failed(&self, failure: Failure) -> usize {
        self.failed
            .iter()
            .filter(|(failed, _)| *failed == failure)
            .count()
    }
}

/// Runs `job` on the library thread and waits for it.
fn on_library<T: Send + 'static>(
    library: &Library,
    job: impl FnOnce(&mut Opened) -> StoreResult<T> + Send + 'static,
) -> Result<T, OrganiseError> {
    library
        .run(job)
        .recv_blocking()
        .map_err(|_| OrganiseError::Failed("the library is not open".to_owned()))?
        .map_err(|error| OrganiseError::Failed(error.to_string()))
}

/// The library folder, without symbolic links, if it is there.
pub fn library_folder(root: Option<PathBuf>) -> Result<PathBuf, OrganiseError> {
    let root = root.ok_or(OrganiseError::NoLibraryFolder)?;
    match root.canonicalize() {
        Ok(folder) if folder.is_dir() => Ok(folder),
        _ => Err(OrganiseError::LibraryFolderMissing(root)),
    }
}

/// Checks that the library folder's disk can move files safely: what
/// keeping the library organised needs.
pub fn check(library: &Library, files: &dyn FileSystem) -> Result<(), OrganiseError> {
    let root = library_folder(on_library(library, |opened| Ok(opened.root.clone()))?)?;
    files::check(files, &root).map_err(OrganiseError::Unsupported)
}

/// Settles the moves an earlier run left unfinished, then, if the library
/// is kept organised, moves every file not in its day folder, through
/// `files`. In a library whose files are left alone, with nothing to
/// settle, it touches nothing, not even the disk. `progress` is told how
/// far it is after each batch; it waits while `pause` is set, and stops
/// once `stop` is.
pub fn run(
    library: &Library,
    files: &dyn FileSystem,
    pause: &AtomicBool,
    stop: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, OrganiseError> {
    let (root, keep, unfinished) = on_library(library, |opened| {
        Ok((
            opened.root.clone(),
            opened.store.keep_organised()?,
            opened.store.journaled_moves()?,
        ))
    })?;
    let mut report = Report::default();
    if !keep && unfinished.is_empty() {
        return Ok(report);
    }
    let root = library_folder(root)?;
    files::check(files, &root).map_err(OrganiseError::Unsupported)?;
    if !unfinished.is_empty() {
        let _files = library.lock_files();
        if !same_root(library, &root)? {
            report.stopped = true;
            return Ok(report);
        }
        finish(library, files, &root, &unfinished, &mut report)?;
    }
    if !keep {
        return Ok(report);
    }
    let zone = TimeZone::system();
    // An item whose move could not be settled keeps it: no other is
    // planned for it.
    let (placed, unsettled) = on_library(library, |opened| {
        Ok((
            opened.store.placed_items()?,
            opened.store.journaled_moves()?,
        ))
    })?;
    let unsettled: HashSet<MediaItemId> =
        unsettled.iter().map(|file_move| file_move.item).collect();
    let due: Vec<MediaItemId> = placed
        .iter()
        .filter(|item| !unsettled.contains(&item.id) && !in_its_folder(&root, &zone, item))
        .map(|item| item.id)
        .collect();
    let mut done = Progress {
        done: 0,
        total: due.len(),
        moved: report.moved,
    };
    progress(done);
    for batch in due.chunks(BATCH) {
        while pause.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
            thread::sleep(PAUSE_POLL);
        }
        if stop.load(Ordering::Relaxed) {
            report.stopped = true;
            break;
        }
        let _files = library.lock_files();
        // The library folder changed meanwhile: its paths are another
        // folder's now, and this run stops.
        if !same_root(library, &root)? {
            report.stopped = true;
            break;
        }
        let moves = plan(library, &root, &zone, batch, &mut report)?;
        on_library(library, {
            let moves = moves.clone();
            move |opened| opened.store.journal_moves(&moves)
        })?;
        for file_move in &moves {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                break;
            }
            if let Err(error) = link(files, &root, file_move) {
                report.failed.push((Failure::Write, error.to_string()));
            }
        }
        finish(library, files, &root, &moves, &mut report)?;
        done.done += batch.len();
        done.moved = report.moved;
        progress(done);
        if report.stopped {
            break;
        }
    }
    log(&report);
    Ok(report)
}

/// Whether the library folder is still `root`. Asked under the files
/// lock, which a change of the library folder holds too.
fn same_root(library: &Library, root: &Path) -> Result<bool, OrganiseError> {
    let now = on_library(library, |opened| Ok(opened.root.clone()))?;
    Ok(library_folder(now).is_ok_and(|now| now == root))
}

/// Settles `moves`, forgets those settled, and removes the folders the
/// files moved left empty.
fn finish(
    library: &Library,
    files: &dyn FileSystem,
    root: &Path,
    moves: &[FileMove],
    report: &mut Report,
) -> Result<(), OrganiseError> {
    let (moved, unsettled) = settle(library, files, root, moves, report)?;
    let items: Vec<MediaItemId> = moves
        .iter()
        .map(|file_move| file_move.item)
        .filter(|item| !unsettled.contains(item))
        .collect();
    on_library(library, move |opened| opened.store.forget_moves(&items))?;
    report.moved += moved.len();
    let left: BTreeSet<PathBuf> = moved
        .iter()
        .filter_map(|file_move| Some(file_move.from.resolve(root).parent()?.to_owned()))
        .collect();
    for folder in left {
        remove_empty(files, root, &folder);
    }
    Ok(())
}

/// Removes `folder`, and each folder above it up to `root`, while empty.
fn remove_empty(files: &dyn FileSystem, root: &Path, folder: &Path) {
    let mut folder = folder;
    while folder != root && folder.starts_with(root) && files.remove_folder(folder).is_ok() {
        let Some(parent) = folder.parent() else {
            break;
        };
        folder = parent;
    }
}

/// The date of `item`: its capture time's, or else its file's
/// modification time's on a clock in `zone`; `None` if its file cannot
/// be read for it, or it is out of range.
fn date_of(item: &PlacedItem, root: &Path, zone: &TimeZone) -> Option<(i16, i8, i8)> {
    match item.captured {
        Some(captured) => wall_clock_date(captured),
        None => {
            let metadata = std::fs::symlink_metadata(item.path.resolve(root)).ok()?;
            local_date(metadata.modified().ok()?, zone)
        }
    }
}

/// Whether `item` needs no move: in its day folder, or with no date to
/// tell one (a file missing, which only finding it can fix).
fn in_its_folder(root: &Path, zone: &TimeZone, item: &PlacedItem) -> bool {
    match date_of(item, root, zone).and_then(day_path) {
        Some(day) => item.path.as_path().parent() == Some(day.as_path()),
        None => true,
    }
}

/// Plans the moves of `batch`, read again from the library: each file's
/// day folder, made if missing, and its first free name there. Records
/// in `report` the items whose file is missing or cannot be moved.
fn plan(
    library: &Library,
    root: &Path,
    zone: &TimeZone,
    batch: &[MediaItemId],
    report: &mut Report,
) -> Result<Vec<FileMove>, OrganiseError> {
    let ids = batch.to_vec();
    let items = on_library(library, move |opened| opened.store.placed_items_of(&ids))?;
    // Each file to move, with its identity, its sidecar's, and its day.
    let mut wanted = Vec::with_capacity(items.len());
    for item in items {
        let path = item.path.resolve(root);
        // A folder a symbolic link leads to, out of the library folder,
        // is not Glister's to take files from.
        let outside = path
            .parent()
            .and_then(|folder| folder.canonicalize().ok())
            .is_some_and(|folder| !folder.starts_with(root));
        if outside {
            report.failed.push((
                Failure::Write,
                "its folder is outside the library folder".to_owned(),
            ));
            continue;
        }
        let file = match lookup(&path) {
            Ok(Entry::File(identity)) => identity,
            Ok(Entry::Nothing) => {
                report.missing += 1;
                continue;
            }
            Ok(Entry::Other) => {
                report
                    .failed
                    .push((Failure::NotAFile, "it is not a regular file".to_owned()));
                continue;
            }
            Err(error) => {
                report.failed.push((Failure::Write, error.to_string()));
                continue;
            }
        };
        let sidecar = match lookup(&sidecar_path(&path)) {
            Ok(Entry::Nothing) => None,
            Ok(Entry::File(identity)) => Some(identity),
            Ok(Entry::Other) => {
                report.failed.push((
                    Failure::NotAFile,
                    "its sidecar is not a regular file".to_owned(),
                ));
                continue;
            }
            Err(error) => {
                report.failed.push((Failure::Write, error.to_string()));
                continue;
            }
        };
        let Some(day) = date_of(&item, root, zone).and_then(day_path) else {
            continue;
        };
        if item.path.as_path().parent() != Some(day.as_path()) {
            wanted.push((item, file, sidecar, day));
        }
    }
    let days: Vec<RelativePath> = wanted
        .iter()
        .map(|(.., day)| day.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // The items' paths in those folders: their names are taken.
    let mut taken: HashSet<RelativePath> = on_library(library, move |opened| {
        let mut taken = HashSet::new();
        for day in &days {
            taken.extend(opened.store.paths_under(day)?);
        }
        Ok(taken)
    })?;
    let mut made: HashMap<RelativePath, io::Result<()>> = HashMap::new();
    let mut moves = Vec::with_capacity(wanted.len());
    for (item, file, sidecar, day) in wanted {
        let folder = made
            .entry(day.clone())
            .or_insert_with(|| make_folders(root, day.as_path()).map(|_| ()));
        if let Err(error) = folder {
            report.failed.push((Failure::Write, error.to_string()));
            continue;
        }
        let Some(name) = item.path.as_path().file_name() else {
            continue;
        };
        match free_name(root, &day, name, &taken) {
            Ok(Some(to)) => {
                taken.insert(to.clone());
                moves.push(FileMove {
                    item: item.id,
                    from: item.path,
                    to,
                    file,
                    sidecar,
                });
            }
            Ok(None) => report.failed.push((
                Failure::Write,
                "its day folder has no free name for it".to_owned(),
            )),
            Err(error) => report.failed.push((Failure::Write, error.to_string())),
        }
    }
    Ok(moves)
}

/// The first name for a file named `name` in `day` that no item in
/// `taken` holds, with nothing on the disk at it or at its sidecar's
/// name.
fn free_name(
    root: &Path,
    day: &RelativePath,
    name: &std::ffi::OsStr,
    taken: &HashSet<RelativePath>,
) -> io::Result<Option<RelativePath>> {
    for number in 0..MAX_NAMES {
        let Some(candidate) = RelativePath::new(day.as_path().join(candidate_name(name, number)))
        else {
            return Ok(None);
        };
        if taken.contains(&candidate) {
            continue;
        }
        let path = candidate.resolve(root);
        if lookup(&path)? == Entry::Nothing && lookup(&sidecar_path(&path))? == Entry::Nothing {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Gives `file_move`'s sidecar, then its file, their new names.
fn link(files: &dyn FileSystem, root: &Path, file_move: &FileMove) -> io::Result<()> {
    let (from, to) = (file_move.from.resolve(root), file_move.to.resolve(root));
    if file_move.sidecar.is_some() {
        files.link(&sidecar_path(&from), &sidecar_path(&to))?;
    }
    files.link(&from, &to)
}

/// The name a file at `path` is set aside to before its name is removed
/// (see [`files::remove`]): in its folder, hidden, named by its item and
/// whether it is the sidecar, so that settling the move finds it.
fn aside(path: &Path, item: MediaItemId, sidecar: bool) -> PathBuf {
    let suffix = if sidecar { ".xmp" } else { "" };
    path.with_file_name(format!(".glister-unlink-{}{suffix}", item.get()))
}

/// Where a move's file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// At its new name, and maybe its old one still.
    To,
    /// At its old name only.
    From,
    /// At neither.
    Lost,
}

/// Settles `moves` (see the module's documentation). Returns those whose
/// file and item are at their new name now, and the items of those a
/// step failed for: such a move leaves its file at a name its item
/// knows, is reported, and is not settled. A folder that cannot be
/// synced stops everything, the moves journaled.
fn settle(
    library: &Library,
    files: &dyn FileSystem,
    root: &Path,
    moves: &[FileMove],
    report: &mut Report,
) -> Result<(Vec<FileMove>, HashSet<MediaItemId>), OrganiseError> {
    let mut unsettled = HashSet::new();
    // Names set aside when a crash came go back.
    for file_move in moves {
        let (from, to) = (file_move.from.resolve(root), file_move.to.resolve(root));
        let mut names = vec![(from.clone(), to.clone(), file_move.file, false)];
        if let Some(sidecar) = file_move.sidecar {
            names.push((sidecar_path(&from), sidecar_path(&to), sidecar, true));
        }
        for (one, other, identity, is_sidecar) in names {
            for (path, other) in [(&one, &other), (&other, &one)] {
                let aside = aside(path, file_move.item, is_sidecar);
                if let Err(error) = files::put_back(files, path, &aside, other, identity) {
                    report.failed.push((Failure::Write, error.to_string()));
                    unsettled.insert(file_move.item);
                }
            }
        }
    }
    let ends: Vec<End> = moves
        .iter()
        .map(|file_move| {
            if holds(&file_move.to.resolve(root), file_move.file) {
                End::To
            } else if holds(&file_move.from.resolve(root), file_move.file) {
                End::From
            } else {
                End::Lost
            }
        })
        .collect();
    // Whatever the item is pointed at must be on the disk first.
    sync_folders(files, root, moves)?;
    let pointing: Vec<(MediaItemId, RelativePath, RelativePath)> = moves
        .iter()
        .zip(&ends)
        .filter_map(|(file_move, end)| {
            let (from, to) = (file_move.from.clone(), file_move.to.clone());
            match end {
                End::To => Some((file_move.item, to, from)),
                End::From => Some((file_move.item, from, to)),
                End::Lost => None,
            }
        })
        .collect();
    let pointed: HashSet<MediaItemId> =
        on_library(library, move |opened| opened.store.point_moved(&pointing))?
            .into_iter()
            .collect();
    let mut moved = Vec::new();
    for (file_move, end) in moves.iter().zip(ends) {
        let pointed = pointed.contains(&file_move.item);
        let from = file_move.from.resolve(root);
        let at_from = holds(&from, file_move.file);
        // Where the file stays, and the name it leaves.
        let (at, other) = match end {
            End::To if pointed => (&file_move.to, &file_move.from),
            // Its item points at neither name any more: the move is undone.
            End::To if at_from => (&file_move.from, &file_move.to),
            End::From => (&file_move.from, &file_move.to),
            End::To => {
                eprintln!(
                    "glister: organise: a file moved for an item that points elsewhere now is \
                     left at its new name"
                );
                continue;
            }
            End::Lost => {
                report.missing += 1;
                continue;
            }
        };
        match follow(files, root, file_move, at, other) {
            Ok(()) if end == End::To && pointed => moved.push(file_move.clone()),
            Ok(()) => {}
            Err(error) => {
                report.failed.push((Failure::Write, error.to_string()));
                unsettled.insert(file_move.item);
            }
        }
    }
    sync_folders(files, root, moves)?;
    Ok((moved, unsettled))
}

/// Leaves `file_move`'s file at `at` only, its sidecar beside it: the
/// name `other` is removed if it is the file, and the sidecar, if it is
/// at `other`'s sidecar name, gets `at`'s sidecar name, then loses the
/// other. A sidecar whose name at `at` another file holds stays where it
/// is, and this fails.
fn follow(
    files: &dyn FileSystem,
    root: &Path,
    file_move: &FileMove,
    at: &RelativePath,
    other: &RelativePath,
) -> io::Result<()> {
    let (at, other) = (at.resolve(root), other.resolve(root));
    if holds(&other, file_move.file) {
        files::remove(
            files,
            &other,
            &aside(&other, file_move.item, false),
            &at,
            file_move.file,
        )?;
    }
    let Some(sidecar) = file_move.sidecar else {
        return Ok(());
    };
    let (at, other) = (sidecar_path(&at), sidecar_path(&other));
    if !holds(&other, sidecar) {
        return Ok(());
    }
    if lookup(&at)? == Entry::Nothing {
        files.link(&other, &at)?;
    }
    if !holds(&at, sidecar) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "another file holds the name its sidecar would take",
        ));
    }
    files::remove(
        files,
        &other,
        &aside(&other, file_move.item, true),
        &at,
        sidecar,
    )?;
    Ok(())
}

/// Syncs the folders of both names of each of `moves`.
fn sync_folders(
    files: &dyn FileSystem,
    root: &Path,
    moves: &[FileMove],
) -> Result<(), OrganiseError> {
    let folders: BTreeSet<PathBuf> = moves
        .iter()
        .flat_map(|file_move| [&file_move.from, &file_move.to])
        .filter_map(|path| Some(path.resolve(root).parent()?.to_owned()))
        .collect();
    for folder in folders {
        // A folder a crash kept from being made holds no name to sync.
        if folder.is_dir() {
            files
                .sync_folder(&folder)
                .map_err(|error| OrganiseError::Failed(error.to_string()))?;
        }
    }
    Ok(())
}

/// Logs what a run did, in counts only: never a file's name.
fn log(report: &Report) {
    let not_files = report.failed(Failure::NotAFile);
    let refused = report.failed(Failure::Write);
    if report.moved + report.missing + not_files + refused > 0 {
        eprintln!(
            "glister: organise: {} files moved, {} missing, {} not regular files, {} refused by \
             the disk",
            report.moved, report.missing, not_files, refused
        );
    }
}
