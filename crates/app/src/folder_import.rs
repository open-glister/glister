// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a folder: an SD card, a camera's storage, a USB drive or any
//! folder. Its new photos and videos are copied into the library folder,
//! in Year/Month/Day folders; the folder imported from is only read.
//!
//! [`scan`] lists the folder, then finds the files whose content the
//! library holds already (in the Trash too), and the files repeated in the
//! folder. An exact duplicate has the same size, so only files whose size
//! the library or the folder holds twice are hashed, and only the
//! library's items of those sizes, once each: their hash is stored. A
//! stored hash is trusted only while its item's file is still there, a
//! regular file as long: a file lost outside Glister is imported again.
//!
//! [`import`] copies the new files one at a time, each in this order:
//!
//! 1. Its day folder comes from its capture time (its XMP sidecar's, then
//!    its own), or else from its modification time; folders are made as
//!    needed, and the copies a crash left half made in it are deleted.
//! 2. It is copied to a temporary file in that folder, synced, then read
//!    back from the disk: the copy must hash as what was read from the
//!    source (`copy::copy_to_temporary`). So is its sidecar, if any.
//! 3. The copy takes the first free name, `IMG_1.jpg`, `IMG_1-1.jpg`…:
//!    free on the disk, with no sidecar (but one holding exactly its own
//!    sidecar's bytes, which a crash left), and no item's. It is renamed
//!    there without replacing anything, its sidecar first, and the folder
//!    synced. A file at the name holding the same bytes, with no item, is
//!    a copy an earlier import left there: it becomes the item.
//! 4. Only then is its item stored, with its hash. If that fails, the
//!    files it placed are deleted and the import stops.
//!
//! So an item never lacks its verified file. A crash leaves at most a
//! temporary file, deleted by the next import into its folder, or one
//! copy renamed whose item was not stored yet, which importing the same
//! folder again takes as its item, or a sidecar renamed before its
//! picture, which that import places the picture next to. Cancelling
//! stops after the current file. The source is never written, moved or
//! deleted.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use glister_domain::{
    CaptureFacts, ContentHash, LocalDateTime, MediaItem, MediaKind, Orientation, RelativePath,
    media_format,
};
use glister_library_store::{FileFacts, StoreResult};
use glister_metadata_writer::sidecar_path;
use gtk::glib;
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};
use tempfile::TempPath;

use crate::{
    facts,
    library::{Library, Opened},
    now_unix,
};

mod copy;
#[cfg(test)]
mod tests;

pub(crate) use copy::candidate_name;
use copy::{AtName, Copied, CopyError};
pub use copy::{Disk, Storage};

/// Kept free on the library's disk beyond what an import copies: room for
/// the database, the thumbnails and the system.
pub const FREE_SPACE_MARGIN: u64 = 1 << 30;

/// Why a folder cannot be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// The library has no folder to copy into yet.
    NoLibraryFolder,
    /// The library folder cannot be found: an unmounted disk.
    LibraryFolderMissing(PathBuf),
    /// The folder to import cannot be read.
    Unreadable(String),
    /// The folder lies in the library folder: it would import the library
    /// into itself.
    InsideLibrary,
    /// The library's disk lacks room for the copies and the margin.
    NotEnoughSpace {
        needed: u64,
        available: u64,
    },
    /// The library failed: nothing more can be stored.
    Library(String),
    Cancelled,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLibraryFolder => f.write_str("The library has no folder to copy into yet."),
            Self::LibraryFolderMissing(folder) => write!(
                f,
                "The library folder {} cannot be found. Is its disk connected?",
                folder.display()
            ),
            Self::Unreadable(error) => write!(f, "Cannot read the folder: {error}."),
            Self::InsideLibrary => f.write_str(
                "This folder is inside the library folder: its pictures are in the library \
                 already.",
            ),
            Self::NotEnoughSpace { needed, available } => write!(
                f,
                "Not enough space for the copies: they need {}, and {} is kept free, but the \
                 library's disk has {} free.",
                glib::format_size(*needed),
                glib::format_size(FREE_SPACE_MARGIN),
                glib::format_size(*available)
            ),
            Self::Library(error) => write!(f, "The library failed: {error}"),
            Self::Cancelled => f.write_str("Cancelled."),
        }
    }
}

/// A file an import may copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    pub path: PathBuf,
    pub kind: MediaKind,
    /// From its name's extension, until the indexer reads the copy.
    pub mime_type: &'static str,
    pub size: u64,
    /// Its XMP sidecar, `<file name>.xmp`, and that file's size.
    pub sidecar: Option<(PathBuf, u64)>,
    /// Its hash, when the scan computed it: another file in the folder, or
    /// an item of the library, has its size.
    pub hash: Option<ContentHash>,
}

/// What a folder holds, as an import would copy it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The files to copy, in the order of their paths.
    pub new: Vec<SourceFile>,
    /// Files whose content the library holds, in the Trash or not.
    pub in_library: usize,
    /// Files identical to another one in the folder, which is copied once.
    pub repeated: usize,
    /// Files that are not photos or videos Glister imports. Hidden files
    /// and folders, XMP sidecars and symbolic links are not counted.
    pub unsupported: usize,
    /// Files and folders that could not be read.
    pub unreadable: usize,
}

impl Scan {
    /// The bytes the import copies: the new files and their sidecars.
    pub fn bytes(&self) -> u64 {
        self.new
            .iter()
            .map(|file| file.size + file.sidecar.as_ref().map_or(0, |(_, size)| *size))
            .sum()
    }
}

/// How far a scan is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanStep {
    /// Listing the folder: `found` photos and videos so far.
    Listing { found: usize },
    /// Comparing files of the same size: `done` of `total` hashed.
    Comparing { done: usize, total: usize },
}

/// How far an import is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

/// Why one file was not imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Failure {
    /// It could not be read, or it changed since the scan.
    Read,
    /// Its copy could not be written into the library folder.
    Write,
    /// Its copy, read back, did not hold what was read.
    Mismatch,
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub imported: usize,
    /// Files found at their name already, the same bytes, as an item: not
    /// copied. (The scan counts the duplicates found before.)
    pub duplicates: usize,
    /// Each file that failed: why, and the system's error.
    pub failed: Vec<(Failure, String)>,
    /// Whether the user cancelled it before its last file.
    pub cancelled: bool,
    /// The library failed, which stopped the import.
    pub stopped: Option<String>,
}

impl Report {
    /// How many files failed for `failure`.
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
) -> Result<T, ImportError> {
    library
        .run(job)
        .recv_blocking()
        .map_err(|_| ImportError::Library("the library is not open".to_owned()))?
        .map_err(|error| ImportError::Library(error.to_string()))
}

/// The library folder, as the file system names it without symbolic
/// links.
fn library_folder(library: &Library) -> Result<PathBuf, ImportError> {
    let root = on_library(library, |opened| Ok(opened.root.clone()))?
        .ok_or(ImportError::NoLibraryFolder)?;
    root.canonicalize()
        .map_err(|_| ImportError::LibraryFolderMissing(root))
}

/// Gives the library `folder` as the folder its imports are copied into.
/// Only a library without one may take one.
pub fn set_library_folder(library: &Library, folder: PathBuf) -> Result<(), ImportError> {
    if !folder.is_dir() {
        return Err(ImportError::LibraryFolderMissing(folder));
    }
    on_library(library, move |opened| {
        opened.store.set_library_root(&folder)?;
        opened.root = Some(folder);
        Ok(())
    })
}

/// Lists `source` and compares its files with the library's. `step` is
/// told how far it is. Stops with [`ImportError::Cancelled`] once
/// `cancel` is set.
pub fn scan(
    library: &Library,
    source: &Path,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Scan, ImportError> {
    let root = library_folder(library)?;
    let source = source
        .canonicalize()
        .map_err(|error| ImportError::Unreadable(error.to_string()))?;
    if source.starts_with(&root) {
        return Err(ImportError::InsideLibrary);
    }
    let mut scan = Scan::default();
    let files = list(&source, &root, &mut scan, cancel, step)?;
    compare(library, &root, files, &mut scan, cancel, step)?;
    Ok(scan)
}

/// The photos and videos under `source`, in the order of their paths,
/// leaving out hidden files and folders, symbolic links, and the library
/// folder `root` if it lies inside. Counts the unsupported and unreadable
/// files in `scan`.
fn list(
    source: &Path,
    root: &Path,
    scan: &mut Scan,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Vec<SourceFile>, ImportError> {
    let mut files = Vec::new();
    let mut folders = vec![source.to_owned()];
    while let Some(folder) = folders.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportError::Cancelled);
        }
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if folder == source => {
                return Err(ImportError::Unreadable(error.to_string()));
            }
            Err(_) => {
                scan.unreadable += 1;
                continue;
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                scan.unreadable += 1;
                continue;
            };
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() || kind.is_file() => {
                    paths.push((entry.path(), kind.is_dir()));
                }
                // Symbolic links and special files are left alone.
                Ok(_) => {}
                Err(_) => scan.unreadable += 1,
            }
        }
        for (path, _) in paths.iter().filter(|(_, folder)| *folder) {
            if path != root {
                folders.push(path.clone());
            }
        }
        for (path, _) in paths.into_iter().filter(|(_, folder)| !*folder) {
            let extension = path.extension().and_then(OsStr::to_str).unwrap_or("");
            if extension.eq_ignore_ascii_case("xmp") {
                continue;
            }
            let Some((kind, mime_type)) = media_format(extension) else {
                scan.unsupported += 1;
                continue;
            };
            let Ok(metadata) = fs::metadata(&path) else {
                scan.unreadable += 1;
                continue;
            };
            let sidecar = sidecar_path(&path);
            let sidecar = fs::symlink_metadata(&sidecar)
                .ok()
                .filter(fs::Metadata::is_file)
                .map(|metadata| (sidecar, metadata.len()));
            files.push(SourceFile {
                path,
                kind,
                mime_type,
                size: metadata.len(),
                sidecar,
                hash: None,
            });
        }
        step(ScanStep::Listing { found: files.len() });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Sorts `files` into the new ones, those the library holds and those
/// repeated in the folder, hashing what has to be (see the module's
/// documentation).
fn compare(
    library: &Library,
    root: &Path,
    files: Vec<SourceFile>,
    scan: &mut Scan,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<(), ImportError> {
    let mut per_size: HashMap<u64, usize> = HashMap::new();
    for file in &files {
        *per_size.entry(file.size).or_default() += 1;
    }
    let sizes: Vec<u64> = per_size.keys().copied().collect();
    let same_size = on_library(library, move |opened| opened.store.items_of_sizes(&sizes))?;
    let library_sizes: HashSet<u64> = same_size.iter().map(|item| item.file_size).collect();
    let unhashed: Vec<_> = same_size
        .iter()
        .filter(|item| item.content_hash.is_none())
        .collect();
    let to_hash =
        |file: &SourceFile| library_sizes.contains(&file.size) || per_size[&file.size] > 1;
    let total = unhashed.len() + files.iter().filter(|file| to_hash(file)).count();
    let mut done = 0;
    let mut advance = || -> Result<(), ImportError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportError::Cancelled);
        }
        step(ScanStep::Comparing { done, total });
        done += 1;
        Ok(())
    };

    // Each hash the library holds, with the files of its items.
    let mut known: HashMap<ContentHash, Vec<PathBuf>> = HashMap::new();
    for item in &same_size {
        if let Some(hash) = item.content_hash {
            known.entry(hash).or_default().push(item.path.resolve(root));
        }
    }
    let mut computed = Vec::new();
    let mut missing = 0;
    for item in unhashed {
        advance()?;
        let path = item.path.resolve(root);
        match copy::hash_file(&path) {
            Ok((hash, _)) => {
                known.entry(hash).or_default().push(path);
                computed.push((item.id, hash));
            }
            Err(_) => missing += 1,
        }
    }
    if missing > 0 {
        eprintln!(
            "glister: folder import: {missing} library files of a size being imported could \
             not be read, so not compared"
        );
    }
    if !computed.is_empty() {
        on_library(library, move |opened| {
            opened.store.record_content_hashes(&computed)
        })?;
    }

    let mut seen = HashSet::new();
    for mut file in files {
        if to_hash(&file) {
            advance()?;
            match copy::hash_file(&file.path) {
                Ok((hash, _)) => file.hash = Some(hash),
                Err(_) => {
                    scan.unreadable += 1;
                    continue;
                }
            }
        }
        // One of the items holding these bytes still has its file: a
        // regular file as long as this one, which is not hashed again.
        let held = file
            .hash
            .and_then(|hash| known.get(&hash))
            .is_some_and(|paths| {
                paths.iter().any(|path| {
                    fs::symlink_metadata(path)
                        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.size)
                })
            });
        match file.hash {
            _ if held => scan.in_library += 1,
            Some(hash) if !seen.insert(hash) => scan.repeated += 1,
            _ => scan.new.push(file),
        }
    }
    step(ScanStep::Comparing { done, total });
    Ok(())
}

/// Copies the new files `scan` found into the library folder, as items of
/// the import named `batch` (the Unix second it started), writing through
/// `storage`. `progress` is told how far it is; once `cancel` is set, it
/// stops after the current file.
pub fn import(
    library: &Library,
    scan: &Scan,
    batch: i64,
    storage: &dyn Storage,
    cancel: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, ImportError> {
    let root = library_folder(library)?;
    let needed = scan.bytes();
    let available = storage
        .available(&root)
        .map_err(|_| ImportError::LibraryFolderMissing(root.clone()))?;
    if available < needed.saturating_add(FREE_SPACE_MARGIN) {
        return Err(ImportError::NotEnoughSpace { needed, available });
    }
    let mut run = Run {
        library,
        root,
        storage,
        zone: TimeZone::system(),
        batch,
        folders: HashMap::new(),
    };
    let mut report = Report::default();
    let mut done = Progress {
        files_total: scan.new.len(),
        bytes_total: needed,
        ..Progress::default()
    };
    progress(done);
    for file in &scan.new {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let before = done.bytes_done;
        let outcome = run.import_file(file, &mut |bytes| {
            done.bytes_done += bytes;
            progress(done);
        });
        match outcome {
            Ok(Outcome::Imported) => report.imported += 1,
            Ok(Outcome::Duplicate) => report.duplicates += 1,
            Err(Stop::Failed(failure, detail)) => report.failed.push((failure, detail)),
            Err(Stop::Library(error)) => {
                report.stopped = Some(error);
                break;
            }
        }
        done.files_done += 1;
        done.bytes_done = before + file.size + file.sidecar.as_ref().map_or(0, |(_, size)| *size);
        progress(done);
    }
    log(&report);
    Ok(report)
}

/// Logs what an import did, in counts only: never a file's name.
fn log(report: &Report) {
    let failures =
        [Failure::Read, Failure::Write, Failure::Mismatch].map(|failure| report.failed(failure));
    if failures.iter().any(|count| *count > 0) {
        eprintln!(
            "glister: folder import: {} files could not be read, {} could not be written, {} \
             did not match when read back",
            failures[0], failures[1], failures[2]
        );
    }
    if let Some(error) = &report.stopped {
        eprintln!("glister: folder import stopped: {error}");
    }
}

/// What became of one file.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Imported,
    /// Its bytes were found at its name as an item already.
    Duplicate,
}

/// Why one file stopped short.
#[derive(Debug)]
enum Stop {
    Failed(Failure, String),
    /// Storing it failed: the import stops.
    Library(String),
}

impl From<CopyError> for Stop {
    fn from(error: CopyError) -> Self {
        match error {
            CopyError::Read(error) => Stop::Failed(Failure::Read, error.to_string()),
            CopyError::Write(error) => Stop::Failed(Failure::Write, error.to_string()),
            CopyError::Mismatch => {
                Stop::Failed(Failure::Mismatch, "the copy read back differs".to_owned())
            }
        }
    }
}

fn write_failed(error: io::Error) -> Stop {
    Stop::Failed(Failure::Write, error.to_string())
}

/// Where a file's copy went.
enum Placed {
    /// Renamed to `path`, with its sidecar if `sidecar`.
    Copied { path: PathBuf, sidecar: bool },
    /// The same bytes lay at `path` already, as no item's: that file is
    /// the item. Its sidecar was placed if `sidecar`.
    Found { path: PathBuf, sidecar: bool },
    /// The same bytes lay at the name as an item's.
    Duplicate,
}

/// One import as it runs.
struct Run<'a> {
    library: &'a Library,
    /// Without symbolic links.
    root: PathBuf,
    storage: &'a dyn Storage,
    zone: TimeZone,
    batch: i64,
    /// Each day folder used so far, and the paths of its items: the
    /// library's when first used, then the copies made.
    folders: HashMap<RelativePath, HashSet<RelativePath>>,
}

impl Run<'_> {
    fn import_file(
        &mut self,
        file: &SourceFile,
        progress: &mut dyn FnMut(u64),
    ) -> Result<Outcome, Stop> {
        let facts = facts::read_file(&file.path, file.kind, &self.zone).ok_or_else(|| {
            Stop::Failed(Failure::Read, "the file can no longer be read".to_owned())
        })?;
        let day = self.day_folder(file, &facts)?;
        let folder = day.resolve(&self.root);
        let copied = copy::copy_to_temporary(&file.path, &folder, self.storage, progress)?;
        if copied.length != file.size || file.hash.is_some_and(|hash| hash != copied.hash) {
            return Err(Stop::Failed(
                Failure::Read,
                "the file changed since the folder was read".to_owned(),
            ));
        }
        let sidecar = match &file.sidecar {
            Some((path, _)) => Some(copy::copy_to_temporary(
                path,
                &folder,
                self.storage,
                progress,
            )?),
            None => None,
        };
        let name = file
            .path
            .file_name()
            .ok_or_else(|| Stop::Failed(Failure::Read, "the file has no name".to_owned()))?;
        let (hash, length) = (copied.hash, copied.length);
        let placed = self.place(&folder, &day, name, copied, sidecar)?;
        let (path, sidecar, found) = match placed {
            Placed::Duplicate => return Ok(Outcome::Duplicate),
            Placed::Copied { path, sidecar } => (path, sidecar, false),
            Placed::Found { path, sidecar } => (path, sidecar, true),
        };
        let item = |relative| self.item(file, &facts, relative, length);
        let relative = match self.store(&folder, &day, &path, item, hash) {
            Ok(relative) => relative,
            Err(stop) => {
                // The item is not stored: nothing this import placed may
                // stay. A file it found there stays, as it was.
                if sidecar {
                    let _ = fs::remove_file(sidecar_path(&path));
                }
                if !found {
                    let _ = fs::remove_file(&path);
                }
                return Err(stop);
            }
        };
        if let Some(taken) = self.folders.get_mut(&day) {
            taken.insert(relative);
        }
        Ok(Outcome::Imported)
    }

    /// Syncs `folder`, where the copy now lies at `path`, then stores its
    /// item, made by `item` from its path under the library folder.
    fn store(
        &self,
        folder: &Path,
        day: &RelativePath,
        path: &Path,
        item: impl FnOnce(RelativePath) -> MediaItem,
        hash: ContentHash,
    ) -> Result<RelativePath, Stop> {
        self.storage.sync_folder(folder).map_err(write_failed)?;
        let relative = path
            .file_name()
            .and_then(|name| RelativePath::new(day.as_path().join(name)))
            .ok_or_else(|| Stop::Failed(Failure::Write, "no name for the copy".to_owned()))?;
        let item = item(relative.clone());
        on_library(self.library, move |opened| {
            opened.store.insert_imported(&[(item, hash)])
        })
        .map_err(|error| Stop::Library(error.to_string()))?;
        Ok(relative)
    }

    /// The day folder of `file`, made if missing, with the copies a crash
    /// left half made in it deleted on its first use.
    fn day_folder(&mut self, file: &SourceFile, facts: &FileFacts) -> Result<RelativePath, Stop> {
        let date = match facts.sidecar_captured.or(facts.captured) {
            Some(captured) => wall_clock_date(captured.local),
            None => {
                let modified = fs::metadata(&file.path)
                    .and_then(|metadata| metadata.modified())
                    .map_err(|error| Stop::Failed(Failure::Read, error.to_string()))?;
                local_date(modified, &self.zone)
            }
        };
        let (year, month, day) = date.ok_or_else(|| {
            Stop::Failed(Failure::Read, "the file's date is out of range".to_owned())
        })?;
        let relative =
            RelativePath::new(format!("{year:04}/{month:02}/{day:02}")).ok_or_else(|| {
                Stop::Failed(Failure::Read, "the file's date is out of range".to_owned())
            })?;
        if !self.folders.contains_key(&relative) {
            let folder =
                copy::make_folders(&self.root, relative.as_path()).map_err(write_failed)?;
            match copy::remove_leftovers(&folder) {
                Ok(0) => {}
                Ok(removed) => eprintln!(
                    "glister: folder import: {removed} copies left half made by an earlier \
                     import deleted"
                ),
                Err(error) => eprintln!("glister: folder import: cannot clean a folder: {error}"),
            }
            let under = relative.clone();
            let taken = on_library(self.library, move |opened| opened.store.paths_under(&under))
                .map_err(|error| Stop::Library(error.to_string()))?;
            self.folders.insert(relative.clone(), taken);
        }
        Ok(relative)
    }

    /// Gives `copied` (and `sidecar`) the first free name in `folder`
    /// (`day` under the library folder), never replacing a file.
    fn place(
        &self,
        folder: &Path,
        day: &RelativePath,
        name: &OsStr,
        copied: Copied,
        sidecar: Option<Copied>,
    ) -> Result<Placed, Stop> {
        const MAX_NAMES: u32 = 10_000;
        let taken = &self.folders[day];
        let (hash, length) = (copied.hash, copied.length);
        let mut temporary = Some(copied.temporary);
        let sidecar_bytes = sidecar
            .as_ref()
            .map(|sidecar| (sidecar.hash, sidecar.length));
        let mut sidecar = sidecar.map(|sidecar| sidecar.temporary);
        for number in 0..MAX_NAMES {
            let candidate = copy::candidate_name(name, number);
            let path = folder.join(&candidate);
            let is_item = RelativePath::new(day.as_path().join(&candidate))
                .is_some_and(|relative| taken.contains(&relative));
            match copy::at_name(&path, hash, length).map_err(write_failed)? {
                AtName::SameFile if is_item => return Ok(Placed::Duplicate),
                AtName::SameFile => {
                    let placed = match sidecar.take() {
                        Some(sidecar) => sidecar.persist_noclobber(sidecar_path(&path)).is_ok(),
                        None => false,
                    };
                    return Ok(Placed::Found {
                        path,
                        sidecar: placed,
                    });
                }
                AtName::Other => continue,
                AtName::Nothing if is_item => continue,
                AtName::Nothing => {}
            }
            let sidecar_at = sidecar_path(&path);
            // A crash between the two renames leaves the sidecar without
            // its picture: holding exactly this sidecar's bytes, it is this
            // copy's, kept as it is. Any other would date the new item.
            let ours = match sidecar_bytes {
                Some((hash, length)) => {
                    copy::at_name(&sidecar_at, hash, length).map_err(write_failed)?
                        == AtName::SameFile
                }
                None => false,
            };
            if !ours && copy::occupied(&sidecar_at).map_err(write_failed)? {
                continue;
            }
            // Ours, this sidecar's copy stays a temporary file until the
            // picture has its name: another name may yet need it.
            let placed_sidecar = match sidecar.take_if(|_| !ours) {
                Some(file) => match file.persist_noclobber(&sidecar_at) {
                    Ok(()) => true,
                    Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                        sidecar = Some(error.path);
                        continue;
                    }
                    Err(error) => return Err(write_failed(error.error)),
                },
                None => false,
            };
            let Some(file) = temporary.take() else {
                break;
            };
            match file.persist_noclobber(&path) {
                Ok(()) => {
                    return Ok(Placed::Copied {
                        path,
                        sidecar: placed_sidecar,
                    });
                }
                Err(error) => {
                    if placed_sidecar {
                        // The sidecar's copy, just placed, goes back to
                        // being a temporary file: deleted, or moved along.
                        sidecar = Some(TempPath::try_from_path(&sidecar_at).map_err(write_failed)?);
                    }
                    if error.error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(write_failed(error.error));
                    }
                    temporary = Some(error.path);
                }
            }
        }
        Err(Stop::Failed(
            Failure::Write,
            "no free name for the copy".to_owned(),
        ))
    }

    /// The item for `file`, copied to `path`: what the import knows of it
    /// until the indexer reads the copy.
    fn item(
        &self,
        file: &SourceFile,
        facts: &FileFacts,
        path: RelativePath,
        length: u64,
    ) -> MediaItem {
        MediaItem {
            kind: file.kind,
            path,
            file_size: length,
            mime_type: facts
                .mime_type
                .clone()
                .unwrap_or_else(|| file.mime_type.to_owned()),
            // The file's own: the indexer applies its sidecar's, as for any
            // file it reads.
            captured: facts.captured,
            imported_at_unix: now_unix(),
            import_batch: self.batch,
            pixel_size: facts.pixel_size,
            orientation: facts.orientation.unwrap_or(Orientation::Normal),
            video_duration: facts.video_duration,
            favourite: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        }
    }
}

/// The calendar date of a wall-clock time.
fn wall_clock_date(time: LocalDateTime) -> Option<(i16, i8, i8)> {
    let date = Offset::UTC
        .to_datetime(Timestamp::from_second(time.seconds()).ok()?)
        .date();
    (date.year() >= 1).then(|| (date.year(), date.month(), date.day()))
}

/// The date a clock in `zone` showed at `time`.
fn local_date(time: SystemTime, zone: &TimeZone) -> Option<(i16, i8, i8)> {
    let date = zone.to_datetime(Timestamp::try_from(time).ok()?).date();
    (date.year() >= 1).then(|| (date.year(), date.month(), date.day()))
}
