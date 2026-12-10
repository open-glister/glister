// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a folder or a device: an SD card, a camera, a phone, a USB
//! drive or any folder. Its new photos and videos are copied into the
//! library folder, in Year/Month/Day folders. Files are read through GIO,
//! so a phone or a camera (MTP, PTP) is read as a local folder is; on a
//! device, its DCIM folders are read if it has any. What is imported from
//! is only read, but for the deletion the user may ask for on a device.
//!
//! [`scan`] lists the folder, then finds the files whose content the
//! library holds already (in the Trash too), and the files repeated in the
//! folder. An exact duplicate has the same size, so only files whose size
//! the library or the folder holds twice are hashed, and only the
//! library's items of those sizes, once each: their hash is stored. A
//! stored hash is trusted only while its item's file is still there, a
//! regular file as long: a file lost outside Glister is imported again.
//! The hash of each file read is remembered by its URI, size and
//! modification time, so its files are not read again at the next import
//! to find that the library holds them.
//!
//! Each DCIM folder of a device remembers how far it was imported: the
//! modification time its files were all in the library up to, its mark.
//! The next scan leaves its files older than that, less
//! [`MARK_MARGIN`], unread: the camera's photos taken since are compared,
//! not the years of them before. The mark is the latest file listed once
//! all of them are held, else the earliest one not held (left out of the
//! choice, failed, not reached, unreadable), so a file is never left
//! behind. A folder listed with an error keeps its mark; a mark later than
//! now, a camera's clock reset, is no mark, and a scan of all the files
//! ignores the marks. A folder is named by its phone's serial number, or
//! its card's volume UUID; one without a lasting name has no mark.
//!
//! A phone or a camera (a source the computer does not read as a disk) is
//! compared by fingerprint instead: a file's size and the hash of its
//! first and last 64 KiB, which a phone reads in milliseconds, where
//! reading all of it takes about a minute a gigabyte. The library's items
//! of the same sizes are fingerprinted on the disk. Two files of a camera
//! whose sizes and both ends match but whose middles differ would be taken
//! for one: the photo would not be offered, nor deleted from the device,
//! which deletes only what an import copied. A camera's files start with
//! their capture time and end with their last pixels.
//!
//! [`import`] copies the new files one at a time, each in this order:
//!
//! 1. It is copied to a temporary file in the library folder, synced,
//!    then read back from the disk: the copy must hash as what was read
//!    from the source (`copy::copy_to_temporary`). So is its sidecar, if
//!    any. The file is read once: a phone is slow to read.
//! 2. Its day folder comes from the copy's capture time (its XMP
//!    sidecar's, then its own), or else from its modification time;
//!    folders are made as needed, and the copies a crash left half made
//!    in it are deleted.
//! 3. The copy takes the first free name in its day folder, `IMG_1.jpg`,
//!    `IMG_1-1.jpg`…: free on the disk, with no sidecar (but one holding
//!    exactly its own sidecar's bytes, which a crash left), and no item's.
//!    It is renamed there without replacing anything, its sidecar first,
//!    and the folder synced. A file at the name holding the same bytes,
//!    with no item, is a copy an earlier import left there: it becomes the
//!    item.
//! 4. Only then is its item stored, with its hash. If that fails, the
//!    files it placed are deleted and the import stops.
//! 5. Once every file is done, the items stored go into new events by
//!    capture time: a gap of more than 4 hours starts another
//!    (`LibraryStore::group_into_events`). Items without a capture time
//!    join none; events already in the library are never touched.
//! 6. If the user asked for it, and only then, once every file is done,
//!    the items are written to the database file and each file stored is
//!    deleted from the device, if it is still the file read: never its
//!    sidecar, a folder, or a file whose copy failed or that the library
//!    held already.
//!
//! So an item never lacks its verified file, and a file is deleted only
//! once its item has one that a power cut cannot take back. A crash leaves at most a temporary file, deleted
//! by the next import, or one copy renamed whose item was not stored yet,
//! which importing the same folder again takes as its item, or a sidecar
//! renamed before its picture, which that import places the picture next
//! to. Cancelling stops after the current file.
//!
//! Placing a copy under its name and storing its item hold the library's
//! files lock (`Library::lock_files`): keeping the library organised and
//! adding the files found in the library folder never see one without the
//! other. The library folder itself, telling the library it moved and
//! adding the files found in it, is `library_folder`'s.

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use glister_domain::{
    CaptureFacts, ContentHash, LocalDateTime, MediaItem, MediaItemId, MediaKind, Orientation,
    RelativePath, media_format,
};
use glister_library_store::{FileFacts, SameSizeItem, SourceFileHash, StoreResult};
use glister_metadata_writer::sidecar_path;
use gtk::{gio, glib, prelude::*};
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
mod library_folder;
#[cfg(test)]
pub(crate) mod tests;

use copy::{AtName, Fingerprint};
pub(crate) use copy::{Copied, CopyError, candidate_name, copy_to_temporary, make_folders};
pub use copy::{Disk, Storage};
pub use library_folder::{
    Added, FolderChangeError, add_found, change_library_folder, scan_library_folder,
};

/// Kept free on the library's disk beyond what an import copies: room for
/// the database, the thumbnails and the system.
pub const FREE_SPACE_MARGIN: u64 = 1 << 30;

/// How much older than its folder's mark a file must be to be left
/// unread: a clock or a time zone that moved, a card's times written in
/// local time, are hours off; the files inside it are compared as any.
pub const MARK_MARGIN: i64 = 48 * 3600;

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
                "This is inside the library folder: its pictures are in the library already.",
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
    pub file: gio::File,
    /// Its path under the folder or device imported from, which orders the
    /// files and ends with its name.
    pub path: PathBuf,
    pub kind: MediaKind,
    /// From its name's extension, until the indexer reads the copy.
    pub mime_type: &'static str,
    pub size: u64,
    /// When it was last modified, as the folder or device says.
    pub modified: Option<SystemTime>,
    /// Its XMP sidecar, `<file name>.xmp`.
    pub sidecar: Option<Sidecar>,
    /// Its hash, when the scan computed it or remembered it: another file
    /// in the folder, or an item of the library, has its size.
    pub hash: Option<ContentHash>,
    /// Its fingerprint, when the scan of a phone or a camera took it: the
    /// copy must have it too.
    pub(crate) fingerprint: Option<Fingerprint>,
    /// Its device folder in [`Scan::folders`], if that has a mark.
    pub(crate) folder: Option<usize>,
}

/// A file's XMP sidecar, imported with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidecar {
    pub file: gio::File,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl SourceFile {
    /// Its bytes and its sidecar's.
    pub fn bytes(&self) -> u64 {
        self.size + self.sidecar.as_ref().map_or(0, |sidecar| sidecar.size)
    }

    /// What to remember of it, holding `hash`, if it has a modification
    /// time to tell whether it changed.
    fn remembered(&self, hash: ContentHash) -> Option<SourceFileHash> {
        Some(SourceFileHash {
            uri: self.file.uri().into(),
            file_size: self.size,
            modified_unix: unix_seconds(self.modified?),
            content_hash: hash,
        })
    }
}

/// What a folder holds, as an import would copy it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// Whether it read a device, whose files an import may delete once
    /// copied.
    pub device: bool,
    /// The files to copy, oldest first, those without a time last; those
    /// of the same time in the order of their paths.
    pub new: Vec<SourceFile>,
    /// Files whose content the library holds, in the Trash or not.
    pub in_library: usize,
    /// The library's items that hold those files, each once, in the order
    /// of their ids: for each file, an item whose file is there, one in
    /// the Trash only if no other is.
    pub held: Vec<MediaItemId>,
    /// Files identical to another one in the folder, which is copied once.
    pub repeated: usize,
    /// Files that are not photos or videos Glister imports. Hidden files
    /// and folders, XMP sidecars and symbolic links are not counted.
    pub unsupported: usize,
    /// Files and folders that could not be read.
    pub unreadable: usize,
    /// Files older than how far their device folder was imported: not
    /// compared.
    pub imported_before: usize,
    /// The device folders that have a mark.
    pub(crate) folders: Vec<MarkedFolder>,
}

/// A device folder that remembers how far it was imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MarkedFolder {
    key: String,
    /// Whether it was listed without an error: only then may its mark move.
    complete: bool,
    /// The latest modification time of its photos and videos, in Unix
    /// seconds.
    newest: Option<i64>,
    /// The earliest modification time of its files not in [`Scan::new`]
    /// to be imported: those that could not be compared, and those left
    /// out of the choice.
    left: Option<i64>,
}

impl MarkedFolder {
    /// Counts `modified`, Unix seconds, among the files left.
    fn leave(&mut self, modified: Option<SystemTime>) {
        if let Some(seconds) = modified.map(unix_seconds) {
            self.left = Some(self.left.map_or(seconds, |left| left.min(seconds)));
        }
    }
}

impl Scan {
    /// The bytes the import copies: the new files and their sidecars.
    pub fn bytes(&self) -> u64 {
        self.new.iter().map(SourceFile::bytes).sum()
    }

    /// The same scan with only the new files `chosen` says, by their
    /// number: the others are left, and hold their folder's mark back.
    pub fn chosen(&self, chosen: impl Fn(usize) -> bool) -> Scan {
        let mut scan = Scan {
            new: Vec::new(),
            ..self.clone()
        };
        for (index, file) in self.new.iter().enumerate() {
            if chosen(index) {
                scan.new.push(file.clone());
            } else if let Some(folder) = file.folder {
                scan.folders[folder].leave(file.modified);
            }
        }
        scan
    }

    /// The file `file` could not be compared: it is left.
    fn unreadable(&mut self, file: &SourceFile) {
        self.unreadable += 1;
        if let Some(folder) = file.folder {
            self.folders[folder].leave(file.modified);
        }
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
    /// The file just done, by its number in the scan's new files, once
    /// the library holds it: copied, or held already. Told once a file.
    pub held: Option<usize>,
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
    /// The items it stored, one for each file imported, in their order. A
    /// file counted in `duplicates` has none here.
    pub items: Vec<MediaItemId>,
    /// Files found at their name already, the same bytes, as an item: not
    /// copied. (The scan counts the duplicates found before.)
    pub duplicates: usize,
    /// Each file that failed: why, and the system's error.
    pub failed: Vec<(Failure, String)>,
    /// Whether the user cancelled it before its last file.
    pub cancelled: bool,
    /// The library failed, which stopped the import.
    pub stopped: Option<String>,
    /// The files deleted from the device, once imported.
    pub deleted: usize,
    /// Each file imported that could not be deleted from the device: the
    /// system's error.
    pub not_deleted: Vec<String>,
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

/// Lists `source` and compares its files with the library's. On a
/// `device`, only its DCIM folders are listed if it has any, and their
/// files older than their marks are left unread, unless `all`. `step` is
/// told how far it is. Stops with [`ImportError::Cancelled`] once `cancel`
/// is set. The new files come oldest first, so that an import cut short
/// still moves the marks.
pub fn scan(
    library: &Library,
    source: &gio::File,
    device: bool,
    all: bool,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Scan, ImportError> {
    let how = How {
        device,
        all,
        comparison: Comparison::of(source),
        key: folder_key,
    };
    scan_by(library, source, &[], how, cancel, step)
}

/// As [`scan`] reads a folder, reads only `files`, the files and folders
/// dropped on the window or pasted: each folder whole. One that cannot be
/// found is counted unreadable.
pub fn scan_files(
    library: &Library,
    files: &[PathBuf],
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Scan, ImportError> {
    let root = library_folder(library)?;
    let mut unreadable = 0;
    let mut picked = Vec::new();
    for file in files {
        match file.canonicalize() {
            Ok(file) if file.starts_with(&root) => return Err(ImportError::InsideLibrary),
            // The root folder is no file of a folder: nothing to pick.
            Ok(file) if file.parent().is_some() => picked.push(file),
            _ => unreadable += 1,
        }
    }
    // A file in a folder picked too is read with it, once.
    let all: HashSet<&Path> = picked.iter().map(PathBuf::as_path).collect();
    let picked: Vec<PathBuf> = picked
        .iter()
        .filter(|file| !file.ancestors().skip(1).any(|folder| all.contains(folder)))
        .cloned()
        .collect();
    // The folder that holds them all names them and their hashes.
    let mut parents = picked.iter().filter_map(|file| file.parent());
    let mut source = parents.next().map(Path::to_owned).unwrap_or_default();
    for parent in parents {
        while !parent.starts_with(&source) {
            source.pop();
        }
    }
    let how = How {
        device: false,
        all: false,
        comparison: Comparison::Content,
        key: folder_key,
    };
    let mut scan = if picked.is_empty() {
        Scan::default()
    } else {
        scan_by(
            library,
            &gio::File::for_path(source),
            &picked,
            how,
            cancel,
            step,
        )?
    };
    scan.unreadable += unreadable;
    Ok(scan)
}

/// How [`scan`] reads.
#[derive(Clone, Copy)]
struct How {
    device: bool,
    all: bool,
    comparison: Comparison,
    /// The key of a device's folder's mark ([`folder_key`]).
    key: fn(&gio::File, &gio::File) -> Option<String>,
}

/// A folder [`list`] reads.
struct Listed {
    folder: gio::File,
    /// Its number among the marked ones.
    marked: Option<usize>,
    /// Whether it was asked for: the scan fails if it cannot be read.
    asked: bool,
    /// Its only entries to read, a folder among them whole, if not all.
    only: Option<HashSet<OsString>>,
}

impl Listed {
    /// `folder`, asked for and read whole.
    fn whole(folder: gio::File, marked: Option<usize>) -> Self {
        Self {
            folder,
            marked,
            asked: true,
            only: None,
        }
    }
}

/// [`scan`], reading as `how` says: all of `source`, or only `picked`,
/// files and folders in it by their canonical paths, if any.
fn scan_by(
    library: &Library,
    source: &gio::File,
    picked: &[PathBuf],
    how: How,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Scan, ImportError> {
    let How {
        device,
        all,
        comparison,
        key,
    } = how;
    let root = library_folder(library)?;
    let source = match source.path().filter(|_| source.is_native()) {
        Some(path) => {
            let path = path
                .canonicalize()
                .map_err(|error| ImportError::Unreadable(error.to_string()))?;
            if path.starts_with(&root) {
                return Err(ImportError::InsideLibrary);
            }
            gio::File::for_path(path)
        }
        None => source.clone(),
    };
    let folders = if device {
        dcim_folders(&source)?
    } else {
        vec![source.clone()]
    };
    let mut scan = Scan {
        device,
        ..Scan::default()
    };
    let mut folders: Vec<Listed> = folders
        .into_iter()
        .map(|folder| {
            let marked = device.then(|| key(&source, &folder)).flatten().map(|key| {
                scan.folders.push(MarkedFolder {
                    key,
                    complete: true,
                    newest: None,
                    left: None,
                });
                scan.folders.len() - 1
            });
            Listed::whole(folder, marked)
        })
        .collect();
    if !picked.is_empty() {
        // Each folder that holds some, read for them only.
        let mut parents: HashMap<&Path, HashSet<OsString>> = HashMap::new();
        for file in picked {
            if let (Some(parent), Some(name)) = (file.parent(), file.file_name()) {
                parents.entry(parent).or_default().insert(name.to_owned());
            }
        }
        folders = parents
            .into_iter()
            .map(|(parent, names)| Listed {
                folder: gio::File::for_path(parent),
                marked: None,
                asked: true,
                only: Some(names),
            })
            .collect();
    }
    let mut files = list(&source, folders, &root, &mut scan, cancel, step)?;
    if !all && !scan.folders.is_empty() {
        let keys: Vec<String> = scan
            .folders
            .iter()
            .map(|folder| folder.key.clone())
            .collect();
        let marks = on_library(library, move |opened| opened.store.device_marks(&keys))?;
        // A mark later than now is a clock that went back: no mark.
        let now = unix_seconds(SystemTime::now());
        let marks: Vec<Option<i64>> = scan
            .folders
            .iter()
            .map(|folder| marks.get(&folder.key).copied().filter(|mark| *mark <= now))
            .collect();
        let listed = files.len();
        files.retain(|file| {
            let mark = file.folder.and_then(|folder| marks[folder]);
            match (mark, file.modified) {
                (Some(mark), Some(modified)) => unix_seconds(modified) >= mark - MARK_MARGIN,
                _ => true,
            }
        });
        scan.imported_before = listed - files.len();
    }
    match comparison {
        Comparison::Content => {
            let uri = String::from(source.uri());
            let remembered =
                on_library(library, move |opened| opened.store.source_file_hashes(&uri))?;
            compare(library, &root, files, &remembered, &mut scan, cancel, step)?;
        }
        Comparison::Ends => compare_ends(library, &root, files, &mut scan, cancel, step)?,
    }
    // Oldest first, those without a time last.
    scan.new.sort_by(|a, b| {
        (a.modified.is_none(), a.modified, &a.path).cmp(&(
            b.modified.is_none(),
            b.modified,
            &b.path,
        ))
    });
    scan.held.sort_unstable();
    scan.held.dedup();
    // Those the library holds already move the marks now.
    record_marks(library, &scan, &HashSet::new());
    Ok(scan)
}

/// The key `folder`, of the device `device`, keeps its mark by: a phone's
/// folder URI, which names the phone by its serial number (gvfs's
/// `mtp://Vendor_Model_Serial/…`); a card's or a disk's volume UUID with
/// the folder's path on it. `None` where the device has no lasting name:
/// a camera over gphoto2, named by its USB port, a card without a UUID.
fn folder_key(device: &gio::File, folder: &gio::File) -> Option<String> {
    if device.uri_scheme().as_deref() == Some("mtp") {
        let uri = String::from(folder.uri());
        // An older gvfs named a phone by its USB port.
        return (!uri.starts_with("mtp://[")).then_some(uri);
    }
    if !device.is_native() {
        return None;
    }
    let mount = device.find_enclosing_mount(gio::Cancellable::NONE).ok()?;
    let uuid = mount
        .uuid()
        .or_else(|| mount.volume().and_then(|volume| volume.uuid()))?;
    let path = device.relative_path(folder).unwrap_or_default();
    Some(format!("uuid:{uuid}/{}", path.display()))
}

/// How far each device folder of `scan` was imported once the library
/// holds its new files `held` says, by their number: the latest file
/// listed if none is left, else the earliest one left. A folder listed
/// with an error, or whose mark would be later than now, has none.
fn marks(scan: &Scan, held: &HashSet<usize>) -> Vec<(String, i64)> {
    let mut folders = scan.folders.clone();
    for (index, file) in scan.new.iter().enumerate() {
        if let Some(folder) = file.folder
            && !held.contains(&index)
        {
            folders[folder].leave(file.modified);
        }
    }
    let now = unix_seconds(SystemTime::now());
    folders
        .into_iter()
        .filter(|folder| folder.complete)
        .filter_map(|folder| Some((folder.key, folder.left.or(folder.newest)?)))
        .filter(|(_, mark)| *mark <= now)
        .collect()
}

/// Records the [`marks`] of `scan` once the library holds `held`. Only
/// spares reading files again: a failure is logged.
fn record_marks(library: &Library, scan: &Scan, held: &HashSet<usize>) {
    let marks = marks(scan, held);
    if marks.is_empty() {
        return;
    }
    if let Err(error) = on_library(library, move |opened| {
        opened.store.advance_device_marks(&marks)
    }) {
        eprintln!(
            "glister: folder import: cannot remember how far the device was imported: {error}"
        );
    }
}

/// The attributes of a listed file the import reads.
const ATTRIBUTES: &str = "standard::name,standard::type,standard::size,time::modified,\
                          time::modified-usec";

/// The entries of `folder` but the hidden ones, and how many could not be
/// read: an error ends the listing.
fn entries(folder: &gio::File) -> Result<(Vec<gio::FileInfo>, usize), glib::Error> {
    let mut entries = Vec::new();
    let mut errors = 0;
    for entry in folder.enumerate_children(
        ATTRIBUTES,
        gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
        gio::Cancellable::NONE,
    )? {
        match entry {
            Ok(info) if !info.name().as_os_str().as_encoded_bytes().starts_with(b".") => {
                entries.push(info);
            }
            Ok(_) => {}
            Err(_) => {
                errors += 1;
                break;
            }
        }
    }
    Ok((entries, errors))
}

/// A device's DCIM folders, where cameras and phones keep their photos:
/// at its root, or else in each of its storages (a phone's "Internal
/// shared storage"). The whole device if it has none.
fn dcim_folders(device: &gio::File) -> Result<Vec<gio::File>, ImportError> {
    let folders = |folder: &gio::File| -> Result<Vec<gio::File>, glib::Error> {
        Ok(entries(folder)?
            .0
            .into_iter()
            .filter(|info| info.file_type() == gio::FileType::Directory)
            .map(|info| folder.child(info.name()))
            .collect())
    };
    let is_dcim = |folder: &gio::File| {
        folder
            .basename()
            .is_some_and(|name| name.as_os_str().eq_ignore_ascii_case("DCIM"))
    };
    let top = folders(device).map_err(|error| ImportError::Unreadable(error.to_string()))?;
    let mut found: Vec<gio::File> = top
        .iter()
        .filter(|folder| is_dcim(folder))
        .cloned()
        .collect();
    if found.is_empty() {
        for storage in &top {
            // A storage that cannot be read offers no DCIM folder.
            if let Ok(inner) = folders(storage) {
                found.extend(inner.into_iter().filter(|folder| is_dcim(folder)));
            }
        }
    }
    if found.is_empty() {
        found.push(device.clone());
    }
    Ok(found)
}

/// When `info`'s file was last modified, if it says.
fn modified(info: &gio::FileInfo) -> Option<SystemTime> {
    let time = info.modification_date_time()?;
    let seconds = Duration::from_secs(time.to_unix().unsigned_abs());
    let whole = if time.to_unix() >= 0 {
        UNIX_EPOCH.checked_add(seconds)?
    } else {
        UNIX_EPOCH.checked_sub(seconds)?
    };
    whole.checked_add(Duration::from_micros(time.microsecond().max(0) as u64))
}

/// `time` in whole Unix seconds.
pub(crate) fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs() as i64,
        Err(before) => -(before.duration().as_secs_f64().ceil() as i64),
    }
}

/// The photos and videos in `folders`, which lie in `source`, in the order
/// of their paths, leaving out hidden files and folders, symbolic links,
/// and the library folder `root` if it lies inside. Counts the
/// unsupported and unreadable files in `scan`.
fn list(
    source: &gio::File,
    mut folders: Vec<Listed>,
    root: &Path,
    scan: &mut Scan,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<Vec<SourceFile>, ImportError> {
    let mut files = Vec::new();
    while let Some(Listed {
        folder,
        marked,
        asked,
        only,
    }) = folders.pop()
    {
        if cancel.load(Ordering::Relaxed) {
            return Err(ImportError::Cancelled);
        }
        let (entries, errors) = match entries(&folder) {
            Ok(entries) => entries,
            Err(error) if asked => {
                return Err(ImportError::Unreadable(error.to_string()));
            }
            Err(_) => {
                scan.unreadable += 1;
                if let Some(marked) = marked {
                    scan.folders[marked].complete = false;
                }
                continue;
            }
        };
        scan.unreadable += errors;
        // A file it could not list may be older than the others.
        if let Some(marked) = marked.filter(|_| errors > 0) {
            scan.folders[marked].complete = false;
        }
        // The regular files, by name, for the sidecars.
        let regular: HashMap<OsString, gio::FileInfo> = entries
            .iter()
            .filter(|info| info.file_type() == gio::FileType::Regular)
            .map(|info| (info.name().into_os_string(), info.clone()))
            .collect();
        for info in entries {
            let name = info.name();
            if only
                .as_ref()
                .is_some_and(|only| !only.contains(name.as_os_str()))
            {
                continue;
            }
            let child = folder.child(&name);
            match info.file_type() {
                gio::FileType::Directory if child.path().is_none_or(|path| path != root) => {
                    folders.push(Listed {
                        folder: child,
                        marked,
                        asked: false,
                        only: None,
                    });
                }
                gio::FileType::Regular => {
                    let extension = name.extension().and_then(OsStr::to_str).unwrap_or("");
                    if extension.eq_ignore_ascii_case("xmp") {
                        continue;
                    }
                    let Some((kind, mime_type)) = media_format(extension) else {
                        scan.unsupported += 1;
                        continue;
                    };
                    let sidecar = sidecar_path(&name).into_os_string();
                    let sidecar = regular.get(&sidecar).map(|info| Sidecar {
                        file: folder.child(&sidecar),
                        size: info.size() as u64,
                        modified: modified(info),
                    });
                    let modified = modified(&info);
                    if let (Some(marked), Some(time)) = (marked, modified) {
                        let newest = &mut scan.folders[marked].newest;
                        let seconds = unix_seconds(time);
                        *newest = Some(newest.map_or(seconds, |newest| newest.max(seconds)));
                    }
                    files.push(SourceFile {
                        path: source.relative_path(&child).unwrap_or(name),
                        file: child,
                        kind,
                        mime_type,
                        size: info.size() as u64,
                        modified,
                        sidecar,
                        hash: None,
                        fingerprint: None,
                        folder: marked,
                    });
                }
                // Symbolic links, special files and the library folder are
                // left alone.
                _ => {}
            }
        }
        step(ScanStep::Listing { found: files.len() });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// How a scan tells whether the library holds a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comparison {
    /// By the hash of all its bytes: a folder on a disk, quick to read.
    Content,
    /// By its fingerprint, its size and both its ends: a phone or a
    /// camera, which take minutes to read in full.
    Ends,
}

impl Comparison {
    /// How `source` is compared: a file system the computer reads directly
    /// is a disk.
    fn of(source: &gio::File) -> Self {
        if source.is_native() {
            Self::Content
        } else {
            Self::Ends
        }
    }
}

/// The files to read to compare them: those whose size an item of the
/// library or another file has, but for those whose hash is known; and
/// the items of the library of their sizes.
fn same_sizes(
    library: &Library,
    files: &[SourceFile],
) -> Result<(Vec<bool>, Vec<SameSizeItem>), ImportError> {
    let mut per_size: HashMap<u64, usize> = HashMap::new();
    for file in files {
        *per_size.entry(file.size).or_default() += 1;
    }
    let sizes: Vec<u64> = per_size.keys().copied().collect();
    let same_size = on_library(library, move |opened| opened.store.items_of_sizes(&sizes))?;
    let library_sizes: HashSet<u64> = same_size.iter().map(|item| item.file_size).collect();
    let to_read = files
        .iter()
        .map(|file| {
            file.hash.is_none() && (library_sizes.contains(&file.size) || per_size[&file.size] > 1)
        })
        .collect();
    Ok((to_read, same_size))
}

/// Counts the files compared, `done` of `total`, until cancelled.
struct Counter<'a> {
    done: usize,
    total: usize,
    cancel: &'a AtomicBool,
    step: &'a dyn Fn(ScanStep),
}

impl Counter<'_> {
    /// Says one more is being compared, unless cancelled.
    fn advance(&mut self) -> Result<(), ImportError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ImportError::Cancelled);
        }
        (self.step)(ScanStep::Comparing {
            done: self.done,
            total: self.total,
        });
        self.done += 1;
        Ok(())
    }

    /// Says all were compared.
    fn finish(&self) {
        (self.step)(ScanStep::Comparing {
            done: self.done,
            total: self.total,
        });
    }
}

/// Sorts `file`, whose hash or fingerprint is `key` if it was read, into
/// the files the library holds, those repeated in the folder and the new
/// ones. `known` holds, for each key, the items with it and their files.
fn sort_file<K: Copy + Eq + std::hash::Hash>(
    file: SourceFile,
    key: Option<K>,
    known: &HashMap<K, Vec<(&SameSizeItem, PathBuf)>>,
    seen: &mut HashSet<K>,
    scan: &mut Scan,
) {
    // One of the items holding these bytes still has its file: a regular
    // file as long as this one, which is not read again. One out of the
    // Trash is named before one in it.
    let held = key.and_then(|key| known.get(&key)).and_then(|items| {
        items
            .iter()
            .filter(|(_, path)| {
                fs::symlink_metadata(path)
                    .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.size)
            })
            .min_by_key(|(item, _)| item.trashed)
    });
    if let Some((item, _)) = held {
        scan.in_library += 1;
        scan.held.push(item.id);
        return;
    }
    match key {
        Some(key) if !seen.insert(key) => {
            scan.repeated += 1;
            // Its copy may go from the device before it is imported: it
            // holds its folder's mark back until the library holds it.
            if let Some(folder) = file.folder {
                scan.folders[folder].leave(file.modified);
            }
        }
        _ => scan.new.push(file),
    }
}

/// Sorts `files` into the new ones, those the library holds and those
/// repeated in the folder, hashing what has to be (see the module's
/// documentation), but for the files whose hash is `remembered`: for a
/// folder on a disk.
fn compare(
    library: &Library,
    root: &Path,
    mut files: Vec<SourceFile>,
    remembered: &[SourceFileHash],
    scan: &mut Scan,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<(), ImportError> {
    let remembered: HashMap<&str, &SourceFileHash> = remembered
        .iter()
        .map(|file| (file.uri.as_str(), file))
        .collect();
    for file in &mut files {
        let Some(known) = remembered.get(file.file.uri().as_str()) else {
            continue;
        };
        if Some(known.modified_unix) == file.modified.map(unix_seconds)
            && known.file_size == file.size
        {
            file.hash = Some(known.content_hash);
        }
    }
    let (to_hash, same_size) = same_sizes(library, &files)?;
    let unhashed: Vec<_> = same_size
        .iter()
        .filter(|item| item.content_hash.is_none())
        .collect();
    let mut counter = Counter {
        done: 0,
        total: unhashed.len() + to_hash.iter().filter(|read| **read).count(),
        cancel,
        step,
    };

    // Each hash the library holds, with the files of its items.
    let mut known: HashMap<ContentHash, Vec<(&SameSizeItem, PathBuf)>> = HashMap::new();
    for item in &same_size {
        if let Some(hash) = item.content_hash {
            let path = item.path.resolve(root);
            known.entry(hash).or_default().push((item, path));
        }
    }
    let mut computed = Vec::new();
    let mut missing = 0;
    for item in unhashed {
        counter.advance()?;
        let path = item.path.resolve(root);
        match copy::hash_file(&path) {
            Ok((hash, _)) => {
                known.entry(hash).or_default().push((item, path));
                computed.push((item.id, hash));
            }
            Err(_) => missing += 1,
        }
    }
    log_missing(missing);
    if !computed.is_empty() {
        on_library(library, move |opened| {
            opened.store.record_content_hashes(&computed)
        })?;
    }

    let mut seen = HashSet::new();
    let mut learnt = Vec::new();
    for (mut file, to_hash) in files.into_iter().zip(to_hash) {
        if to_hash {
            if let Err(error) = counter.advance() {
                // What was read over a slow device is not read again.
                remember(library, learnt);
                return Err(error);
            }
            match copy::hash_source(&file.file) {
                Ok((hash, _)) => {
                    file.hash = Some(hash);
                    learnt.extend(file.remembered(hash));
                }
                Err(_) => {
                    scan.unreadable(&file);
                    continue;
                }
            }
        }
        let hash = file.hash;
        sort_file(file, hash, &known, &mut seen, scan);
    }
    counter.finish();
    remember(library, learnt);
    Ok(())
}

/// [`compare`] by fingerprint, for a phone or a camera: each file to
/// compare is read at both ends, and so is each item of the library of its
/// size, on the disk. Nothing is remembered: reading both ends is quick.
fn compare_ends(
    library: &Library,
    root: &Path,
    files: Vec<SourceFile>,
    scan: &mut Scan,
    cancel: &AtomicBool,
    step: &dyn Fn(ScanStep),
) -> Result<(), ImportError> {
    let (to_read, same_size) = same_sizes(library, &files)?;
    let mut counter = Counter {
        done: 0,
        total: same_size.len() + to_read.iter().filter(|read| **read).count(),
        cancel,
        step,
    };
    let mut known: HashMap<Fingerprint, Vec<(&SameSizeItem, PathBuf)>> = HashMap::new();
    let mut missing = 0;
    for item in &same_size {
        counter.advance()?;
        let path = item.path.resolve(root);
        match copy::fingerprint_file(&path, item.file_size) {
            Ok(fingerprint) => known.entry(fingerprint).or_default().push((item, path)),
            Err(_) => missing += 1,
        }
    }
    log_missing(missing);

    let mut seen = HashSet::new();
    for (file, to_read) in files.into_iter().zip(to_read) {
        let fingerprint = if to_read {
            counter.advance()?;
            match copy::fingerprint_source(&file.file, file.size) {
                Ok(fingerprint) => Some(fingerprint),
                Err(_) => {
                    scan.unreadable(&file);
                    continue;
                }
            }
        } else {
            None
        };
        let file = SourceFile {
            fingerprint,
            ..file
        };
        sort_file(file, fingerprint, &known, &mut seen, scan);
    }
    counter.finish();
    Ok(())
}

/// Logs the items of the library that could not be read to compare them.
fn log_missing(missing: usize) {
    if missing > 0 {
        eprintln!(
            "glister: folder import: {missing} library files of a size being imported could \
             not be read, so not compared"
        );
    }
}

/// Remembers the hashes of `files`, read from a folder or a device. Only
/// spares reading them again: a failure is logged.
fn remember(library: &Library, files: Vec<SourceFileHash>) {
    if files.is_empty() {
        return;
    }
    if let Err(error) = on_library(library, move |opened| {
        opened.store.remember_source_files(&files)
    }) {
        eprintln!("glister: folder import: cannot remember the files read: {error}");
    }
}

/// Puts `items`, just imported, into new events by capture time
/// (`LibraryStore::group_into_events`). The import stands without them:
/// a failure is only logged.
fn group_into_events(library: &Library, items: Vec<MediaItemId>) {
    if items.is_empty() {
        return;
    }
    if let Err(error) = on_library(library, move |opened| {
        opened.store.group_into_events(&items)
    }) {
        eprintln!("glister: folder import: cannot group the items into events: {error}");
    }
}

/// Copies the new files `scan` found into the library folder, as items of
/// the import named `batch` (the Unix second it started), writing through
/// `storage`. With `delete_imported`, the files imported, even before a
/// cancel, are then deleted from where they were read: nothing else. `progress` is told how
/// far it is; once `cancel` is set, it stops after the current file.
pub fn import(
    library: &Library,
    scan: &Scan,
    batch: i64,
    storage: &dyn Storage,
    delete_imported: bool,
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
    // The copies are made in the library folder, then moved to their day
    // folder: those a crash left half made go first, under the files
    // lock, which a replacement writing its own copy there holds.
    {
        let _files = library.lock_files();
        remove_leftovers(&root);
    }
    let mut run = Run {
        library,
        root,
        storage,
        zone: TimeZone::system(),
        batch,
        folders: HashMap::new(),
        learnt: Vec::new(),
        added: Vec::new(),
    };
    let mut report = Report::default();
    let mut done = Progress {
        files_total: scan.new.len(),
        bytes_total: needed,
        ..Progress::default()
    };
    progress(done);
    let mut imported = Vec::new();
    let mut held_files = HashSet::new();
    for (index, file) in scan.new.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let before = done.bytes_done;
        let outcome = run.import_file(file, &mut |bytes| {
            done.bytes_done += bytes;
            progress(done);
        });
        let held = matches!(outcome, Ok(Outcome::Imported | Outcome::Duplicate));
        match outcome {
            Ok(Outcome::Imported) => {
                report.imported += 1;
                if delete_imported {
                    imported.push(file);
                }
            }
            Ok(Outcome::Duplicate) => report.duplicates += 1,
            Err(Stop::Failed(failure, detail)) => report.failed.push((failure, detail)),
            Err(Stop::Library(error)) => {
                report.stopped = Some(error);
                break;
            }
        }
        done.files_done += 1;
        done.bytes_done = before + file.bytes();
        if held {
            held_files.insert(index);
        }
        done.held = held.then_some(index);
        progress(done);
        done.held = None;
    }
    remember(library, run.learnt);
    record_marks(library, scan, &held_files);
    report.items.clone_from(&run.added);
    group_into_events(library, run.added);
    delete_from_device(library, &imported, &mut report);
    log(&report);
    Ok(report)
}

/// The only deletion: of `files`, each copied, read back matching and
/// stored as an item by this run. Their items are first written to the
/// database file, which a power cut cannot take back, and each file is
/// deleted only if it is still the one read: a phone may have rewritten
/// it since. Each one kept is reported.
fn delete_from_device(library: &Library, files: &[&SourceFile], report: &mut Report) {
    if files.is_empty() {
        return;
    }
    if let Err(error) = on_library(library, |opened| opened.store.make_durable()) {
        let error = error.to_string();
        report
            .not_deleted
            .extend(files.iter().map(|_| error.clone()));
        return;
    }
    for file in files {
        let deleted = match file.file.query_info(
            ATTRIBUTES,
            gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
            gio::Cancellable::NONE,
        ) {
            Ok(info)
                if u64::try_from(info.size()) == Ok(file.size)
                    && modified(&info) == file.modified =>
            {
                file.file
                    .delete(gio::Cancellable::NONE)
                    .map_err(|error| error.to_string())
            }
            Ok(_) => Err("it changed on the device after it was copied".to_owned()),
            Err(error) => Err(error.to_string()),
        };
        match deleted {
            Ok(()) => report.deleted += 1,
            Err(error) => report.not_deleted.push(error),
        }
    }
}

/// Deletes the copies a crash left half made in `folder`, saying how many.
fn remove_leftovers(folder: &Path) {
    match copy::remove_leftovers(folder) {
        Ok(0) => {}
        Ok(removed) => eprintln!(
            "glister: folder import: {removed} copies left half made by an earlier import \
             deleted"
        ),
        Err(error) => eprintln!("glister: folder import: cannot clean a folder: {error}"),
    }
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
    if !report.not_deleted.is_empty() {
        eprintln!(
            "glister: folder import: {} files imported could not be deleted from the device",
            report.not_deleted.len()
        );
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
    /// The hash of each file read, to remember.
    learnt: Vec<SourceFileHash>,
    /// The items stored, to group into events.
    added: Vec<MediaItemId>,
}

impl Run<'_> {
    fn import_file(
        &mut self,
        file: &SourceFile,
        progress: &mut dyn FnMut(u64),
    ) -> Result<Outcome, Stop> {
        let suffix = |path: &Path| {
            path.extension().map_or_else(OsString::new, |extension| {
                let mut suffix = OsString::from(".");
                suffix.push(extension);
                suffix
            })
        };
        let copied = copy::copy_to_temporary(
            &file.file,
            file.modified,
            &suffix(&file.path),
            &self.root,
            self.storage,
            progress,
        )?;
        if copied.length != file.size {
            return Err(Stop::Failed(
                Failure::Read,
                "the file changed since the folder was read".to_owned(),
            ));
        }
        // What it holds, as long as it keeps the size and modification
        // time it was listed with: a hash remembered before that
        // disagrees is replaced, and the next import copies it.
        self.learnt.extend(file.remembered(copied.hash));
        let read_otherwise = match file.fingerprint {
            Some(fingerprint) => copy::fingerprint_file(&copied.temporary, copied.length)
                .map_or(true, |copy| copy != fingerprint),
            None => false,
        };
        if read_otherwise || file.hash.is_some_and(|hash| hash != copied.hash) {
            return Err(Stop::Failed(
                Failure::Read,
                "the file changed since the folder was read".to_owned(),
            ));
        }
        let sidecar = match &file.sidecar {
            Some(sidecar) => Some(copy::copy_to_temporary(
                &sidecar.file,
                sidecar.modified,
                OsStr::new(".xmp"),
                &self.root,
                self.storage,
                progress,
            )?),
            None => None,
        };
        let name = file
            .path
            .file_name()
            .ok_or_else(|| Stop::Failed(Failure::Read, "the file has no name".to_owned()))?;
        // Read from the copy, under the name it takes: the file is read
        // only once.
        let facts = facts::read_file_and_sidecar(
            &copied.temporary,
            name,
            sidecar.as_ref().map(|sidecar| &*sidecar.temporary),
            file.kind,
            &self.zone,
        )
        .ok_or_else(|| Stop::Failed(Failure::Write, "the copy cannot be read".to_owned()))?;
        // No file is added from the library folder, nor moved into its
        // day folder, between the copy taking its name and its item; and
        // a day folder's leftovers are removed while no replacement
        // writes its own copy there.
        let _files = self.library.lock_files();
        let day = self.day_folder(file, &facts)?;
        let folder = day.resolve(&self.root);
        let (hash, length) = (copied.hash, copied.length);
        let placed = self.place(&folder, &day, name, copied, sidecar)?;
        let (path, sidecar, found) = match placed {
            Placed::Duplicate => return Ok(Outcome::Duplicate),
            Placed::Copied { path, sidecar } => (path, sidecar, false),
            Placed::Found { path, sidecar } => (path, sidecar, true),
        };
        let item = |relative| new_item(file, &facts, relative, length, self.batch);
        let relative = match self.store(&folder, &day, &path, item, hash) {
            Ok((relative, id)) => {
                self.added.extend(id);
                relative
            }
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
    /// Returns that path and the item's id, which the library gives.
    fn store(
        &self,
        folder: &Path,
        day: &RelativePath,
        path: &Path,
        item: impl FnOnce(RelativePath) -> MediaItem,
        hash: ContentHash,
    ) -> Result<(RelativePath, Option<MediaItemId>), Stop> {
        self.storage.sync_folder(folder).map_err(write_failed)?;
        let relative = path
            .file_name()
            .and_then(|name| RelativePath::new(day.as_path().join(name)))
            .ok_or_else(|| Stop::Failed(Failure::Write, "no name for the copy".to_owned()))?;
        let item = item(relative.clone());
        let ids = on_library(self.library, move |opened| {
            opened.store.insert_imported(&[(item, hash)])
        })
        .map_err(|error| Stop::Library(error.to_string()))?;
        Ok((relative, ids.first().copied()))
    }

    /// The day folder of `file`, made if missing, with the copies a crash
    /// left half made in it deleted on its first use.
    fn day_folder(&mut self, file: &SourceFile, facts: &FileFacts) -> Result<RelativePath, Stop> {
        let date = match facts.sidecar_captured.or(facts.captured) {
            Some(captured) => wall_clock_date(captured.local),
            None => {
                let modified = file.modified.ok_or_else(|| {
                    Stop::Failed(Failure::Read, "the file has no date".to_owned())
                })?;
                local_date(modified, &self.zone)
            }
        };
        let relative = date.and_then(day_path).ok_or_else(|| {
            Stop::Failed(Failure::Read, "the file's date is out of range".to_owned())
        })?;
        if !self.folders.contains_key(&relative) {
            let folder =
                copy::make_folders(&self.root, relative.as_path()).map_err(write_failed)?;
            remove_leftovers(&folder);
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
}

/// The item for `file`, at `path` under the library folder, holding
/// `length` bytes, of the import `batch`: what reading it said, until the
/// indexer reads it.
fn new_item(
    file: &SourceFile,
    facts: &FileFacts,
    path: RelativePath,
    length: u64,
    batch: i64,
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
        import_batch: batch,
        pixel_size: facts.pixel_size,
        orientation: facts.orientation.unwrap_or(Orientation::Normal),
        video_duration: facts.video_duration,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// The Year/Month/Day folder of a date, under the library folder.
pub(crate) fn day_path((year, month, day): (i16, i8, i8)) -> Option<RelativePath> {
    RelativePath::new(format!("{year:04}/{month:02}/{day:02}"))
}

/// The calendar date of a wall-clock time.
pub(crate) fn wall_clock_date(time: LocalDateTime) -> Option<(i16, i8, i8)> {
    let date = Offset::UTC
        .to_datetime(Timestamp::from_second(time.seconds()).ok()?)
        .date();
    (date.year() >= 1).then(|| (date.year(), date.month(), date.day()))
}

/// The date a clock in `zone` showed at `time`.
pub(crate) fn local_date(time: SystemTime, zone: &TimeZone) -> Option<(i16, i8, i8)> {
    let date = zone.to_datetime(Timestamp::try_from(time).ok()?).date();
    (date.year() >= 1).then(|| (date.year(), date.month(), date.day()))
}
