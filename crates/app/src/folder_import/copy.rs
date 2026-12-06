// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Copying one file into the library folder without ever replacing one:
//! hashing, the verified copy to a temporary file, the folders made on
//! the way, and the free name its copy takes. Files imported from are
//! read through GIO, which reads a phone or a camera (MTP, PTP) as it
//! reads a local file.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use glister_domain::ContentHash;
use gtk::{gio, glib, prelude::*};
use sha2::{Digest, Sha256};
use tempfile::TempPath;

/// The start of the name of a copy being made. One left by a crash is
/// deleted by the next import into its folder.
pub(super) const TEMPORARY_PREFIX: &str = ".glister-import-";

/// How much is read and written at a time.
const CHUNK: usize = 1 << 20;

/// Where copies are written: [`Disk`], or in tests a disk that is full,
/// fails or corrupts what it is given.
pub trait Storage: Sync {
    /// The bytes an unprivileged user may still write on the file system
    /// that holds `folder`.
    fn available(&self, folder: &Path) -> io::Result<u64>;

    /// Writes all of `bytes` at the end of `file`.
    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()>;

    /// Syncs the entries of `folder`, where copies were just renamed.
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        sync_folder(folder)
    }
}

/// The computer's own disks.
pub struct Disk;

impl Storage for Disk {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        let stat = rustix::fs::statvfs(folder)?;
        Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        io::Write::write_all(file, bytes)
    }
}

/// The hash of everything `reader` holds, and its length; `chunk` is told
/// the length of each piece read.
fn hash_reader(
    mut reader: impl Read,
    chunk: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<(ContentHash, u64)> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    let mut length = 0;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&buffer[..read]);
        chunk(&buffer[..read])?;
        length += read as u64;
    }
    Ok((ContentHash(hasher.finalize().into()), length))
}

/// The hash of the file at `path`, and its length.
pub(super) fn hash_file(path: &Path) -> io::Result<(ContentHash, u64)> {
    hash_reader(File::open(path)?, &mut |_| Ok(()))
}

/// How much of each end of a file its fingerprint reads.
const END: u64 = 64 * 1024;

/// A file's size and the SHA-256 of its first and last 64 KiB (of all of
/// it, if shorter than 128 KiB): what tells a phone's file from the
/// library's of the same size without reading all of it over USB (see the
/// module's documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Fingerprint([u8; 32]);

/// The fingerprint of `size` bytes, given their first `head` bytes and,
/// if longer than both ends, their last `tail` bytes.
fn fingerprint(size: u64, head: &[u8], tail: &[u8]) -> Fingerprint {
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    hasher.update(head);
    hasher.update(tail);
    Fingerprint(hasher.finalize().into())
}

/// Where a fingerprint reads in a file of `size` bytes: how much at its
/// start, and where its end starts if it reads that too.
fn ends(size: u64) -> (usize, Option<u64>) {
    if size <= 2 * END {
        (size as usize, None)
    } else {
        (END as usize, Some(size - END))
    }
}

/// The fingerprint of the file at `path`, which must be `size` bytes.
pub(super) fn fingerprint_file(path: &Path, size: u64) -> io::Result<Fingerprint> {
    let mut file = File::open(path)?;
    let (head_length, tail_start) = ends(size);
    let mut head = vec![0; head_length];
    file.read_exact(&mut head)?;
    let mut tail = Vec::new();
    if let Some(start) = tail_start {
        tail.resize(END as usize, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut tail)?;
    }
    Ok(fingerprint(size, &head, &tail))
}

/// The fingerprint of `file`, imported from, which must be `size` bytes:
/// two reads of 64 KiB, which a phone answers in milliseconds, but for a
/// device that cannot seek, read up to the end.
pub(super) fn fingerprint_source(file: &gio::File, size: u64) -> io::Result<Fingerprint> {
    let stream = file
        .read(gio::Cancellable::NONE)
        .map_err(io::Error::other)?;
    let read = |length: usize| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        let (read, _) = stream
            .read_all(&mut bytes, gio::Cancellable::NONE)
            .map_err(io::Error::other)?;
        if read < length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(bytes)
    };
    let (head_length, tail_start) = ends(size);
    let head = read(head_length)?;
    let tail = match tail_start {
        Some(start) => {
            if stream.can_seek() {
                stream
                    .seek(start as i64, glib::SeekType::Set, gio::Cancellable::NONE)
                    .map_err(io::Error::other)?;
            } else {
                // A device that cannot seek is read up to the end.
                let mut left = (start - head_length as u64) as usize;
                while left > 0 {
                    let skipped = stream
                        .skip(left, gio::Cancellable::NONE)
                        .map_err(io::Error::other)?;
                    if skipped <= 0 {
                        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                    }
                    left -= skipped as usize;
                }
            }
            read(END as usize)?
        }
        None => Vec::new(),
    };
    Ok(fingerprint(size, &head, &tail))
}

/// `file`, opened for reading.
fn open(file: &gio::File) -> io::Result<impl Read> {
    Ok(file
        .read(gio::Cancellable::NONE)
        .map_err(io::Error::other)?
        .into_read())
}

/// The hash of `file`, imported from, and its length.
pub(super) fn hash_source(file: &gio::File) -> io::Result<(ContentHash, u64)> {
    hash_reader(open(file)?, &mut |_| Ok(()))
}

/// A verified copy, under a temporary name in its destination folder,
/// which is deleted when dropped unless it was given its final name.
pub(crate) struct Copied {
    pub temporary: TempPath,
    /// The hash of the bytes read from the source, which the copy holds.
    pub hash: ContentHash,
    pub length: u64,
}

/// Why a copy failed.
#[derive(Debug)]
pub(crate) enum CopyError {
    /// Reading the source failed.
    Read(io::Error),
    /// Writing to the library folder failed.
    Write(io::Error),
    /// The copy, read back from the disk, does not hold what was read.
    Mismatch,
}

/// Copies `source` to a new temporary file in `folder` whose name ends in
/// `suffix` (its extension, so its type reads as the source's), written
/// through `storage`, with the modification time `modified` if known and
/// the permissions of a newly made file. The copy is synced to the disk,
/// then read back from it and hashed: it must hold exactly the bytes read
/// from the source, whose hash it returns. `progress` is told each
/// piece's length as it is written.
pub(crate) fn copy_to_temporary(
    source: &gio::File,
    modified: Option<SystemTime>,
    suffix: &OsStr,
    folder: &Path,
    storage: &dyn Storage,
    progress: &mut dyn FnMut(u64),
) -> Result<Copied, CopyError> {
    let input = open(source).map_err(CopyError::Read)?;
    // 0666 less the umask, as for any file a program makes; tempfile's
    // own default, 0600, would hide the photo from other accounts.
    let (mut file, temporary) = tempfile::Builder::new()
        .prefix(TEMPORARY_PREFIX)
        .suffix(suffix)
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(folder)
        .map_err(CopyError::Write)?
        .into_parts();
    // A write error is kept apart: the reader's errors are the source's.
    let mut write_error = None;
    let read = hash_reader(input, &mut |bytes| {
        storage.write(&mut file, bytes).map_err(|error| {
            let kind = error.kind();
            write_error = Some(error);
            io::Error::from(kind)
        })?;
        progress(bytes.len() as u64);
        Ok(())
    });
    let (hash, length) = match (read, write_error) {
        (_, Some(error)) => return Err(CopyError::Write(error)),
        (Err(error), None) => return Err(CopyError::Read(error)),
        (Ok(read), None) => read,
    };
    if let Some(modified) = modified {
        file.set_modified(modified).map_err(CopyError::Write)?;
    }
    file.sync_all().map_err(CopyError::Write)?;
    // Synced, its pages are clean: dropping them from the cache makes the
    // read below come from the disk. Only advice: without it, the read
    // still checks what the file system holds.
    let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed);
    file.seek(SeekFrom::Start(0)).map_err(CopyError::Write)?;
    let (written, written_length) =
        hash_reader(&file, &mut |_| Ok(())).map_err(CopyError::Write)?;
    if written != hash || written_length != length {
        return Err(CopyError::Mismatch);
    }
    Ok(Copied {
        temporary,
        hash,
        length,
    })
}

/// Syncs `folder`'s entries to the disk: a file renamed or made in it
/// stays after a crash.
pub(super) fn sync_folder(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}

/// Makes the folders of `relative` under `root` that are missing, syncing
/// each one's parent, and returns its path. A symbolic link on the way is
/// refused: copies never land outside the library folder.
pub(crate) fn make_folders(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut folder = root.to_owned();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        let parent = folder.clone();
        folder.push(name);
        match fs::create_dir(&folder) {
            Ok(()) => sync_folder(&parent)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&folder)?.is_dir() {
                    return Err(io::Error::from(io::ErrorKind::NotADirectory));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(folder)
}

/// Deletes the copies a crash left half made in `folder`, and returns
/// how many. Only regular files named as [`TEMPORARY_PREFIX`] says go.
pub(super) fn remove_leftovers(folder: &Path) -> io::Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let leftover = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TEMPORARY_PREFIX));
        if leftover && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// The `number`th name to try for a file named `name`: `name` itself,
/// then `IMG_1-1.jpg`, `IMG_1-2.jpg`… for `IMG_1.jpg`.
pub(crate) fn candidate_name(name: &OsStr, number: u32) -> OsString {
    if number == 0 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let mut candidate = path.file_stem().unwrap_or(name).to_owned();
    candidate.push(format!("-{number}"));
    if let Some(extension) = path.extension() {
        candidate.push(".");
        candidate.push(extension);
    }
    candidate
}

/// What lies at a name a copy may take.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AtName {
    Nothing,
    /// A regular file holding exactly the copy's bytes.
    SameFile,
    /// Anything else: the name is taken.
    Other,
}

/// What lies at `path`, compared with a copy of `length` bytes hashing to
/// `hash`. A symbolic link is never followed.
pub(super) fn at_name(path: &Path, hash: ContentHash, length: u64) -> io::Result<AtName> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(AtName::Nothing),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() != length {
        return Ok(AtName::Other);
    }
    Ok(if hash_file(path)? == (hash, length) {
        AtName::SameFile
    } else {
        AtName::Other
    })
}

/// Whether anything, even a broken symbolic link, lies at `path`.
pub(super) fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
