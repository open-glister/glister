// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The file system as organising uses it: the few primitives that change
//! names ([`FileSystem`], [`Disk`] on the computer's disks, a test double
//! elsewhere), what lies at a name ([`lookup`]), removing a name only if it
//! still is the file expected ([`remove`]), and the preflight that refuses
//! a disk where these cannot be trusted ([`check`]).
//!
//! Ported from Sustain's managed library (`file_ops.rs`, `capabilities.rs`):
//! hard links that never replace a name, `renameat2` with
//! `RENAME_NOREPLACE` to set a name aside before removing it, and a probe
//! that tries each primitive in a hidden folder of the library folder,
//! here one made for each check: nothing found there is ever removed.
//! Sustain's `RENAME_EXCHANGE` replaces a file's content in place; nothing
//! here replaces a file, so nothing needs it.

use std::{
    fmt,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use glister_library_store::FileIdentity;
use rustix::fs::{AtFlags, CWD, RenameFlags};

/// What changes names on a disk. Each call either does what it says or
/// fails without doing it; none replaces a name that is taken.
pub trait FileSystem: Sync {
    /// The type of the file system that holds `folder`: the magic number
    /// `statfs` gives.
    fn kind(&self, folder: &Path) -> io::Result<u32>;

    /// Makes `folder`, whose parent exists.
    fn make_folder(&self, folder: &Path) -> io::Result<()>;

    /// Removes `folder` if it is empty.
    fn remove_folder(&self, folder: &Path) -> io::Result<()>;

    /// Writes a new file at `path` holding `bytes`, synced, or fails if
    /// anything is there.
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;

    /// Gives the file at `from` the name `to` as well, a hard link: no
    /// byte is copied. Fails with [`io::ErrorKind::AlreadyExists`] if
    /// anything is at `to`.
    fn link(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Renames `from` to `to`, or fails with
    /// [`io::ErrorKind::AlreadyExists`] if anything is at `to`.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;

    /// Removes the name `path`; the file goes once it has no name left.
    fn unlink(&self, path: &Path) -> io::Result<()>;

    /// Syncs `folder`'s names to the disk, so that a power cut keeps
    /// those made and removed in it.
    fn sync_folder(&self, folder: &Path) -> io::Result<()>;
}

/// The computer's own disks.
pub struct Disk;

impl FileSystem for Disk {
    fn kind(&self, folder: &Path) -> io::Result<u32> {
        // Magic numbers are 32-bit, whatever the width of `f_type`.
        Ok(rustix::fs::statfs(folder)?.f_type as u32)
    }

    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        fs::create_dir(folder)
    }

    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        fs::remove_dir(folder)
    }

    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut file = File::create_new(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        // Without AT_SYMLINK_FOLLOW, a symbolic link at `from` would get
        // the new name itself; the callers link regular files only.
        Ok(rustix::fs::linkat(CWD, from, CWD, to, AtFlags::empty())?)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Ok(rustix::fs::renameat_with(
            CWD,
            from,
            CWD,
            to,
            RenameFlags::NOREPLACE,
        )?)
    }

    fn unlink(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        File::open(folder)?.sync_all()
    }
}

/// What lies at a name. A symbolic link is never followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Nothing,
    /// A regular file.
    File(FileIdentity),
    /// A folder, a symbolic link or a special file.
    Other,
}

/// What lies at `path`.
pub fn lookup(path: &Path) -> io::Result<Entry> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Entry::File(identity(&metadata))),
        Ok(_) => Ok(Entry::Other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Entry::Nothing),
        Err(error) => Err(error),
    }
}

/// The identity of the file `metadata` describes.
pub fn identity(metadata: &fs::Metadata) -> FileIdentity {
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

/// Whether the file `identity` is at `path`. A name that cannot be looked
/// at does not hold it, as far as anyone can tell.
pub fn holds(path: &Path, identity: FileIdentity) -> bool {
    matches!(lookup(path), Ok(Entry::File(found)) if found == identity)
}

/// Removes the name `path` if it still is the file `identity`, and never
/// another file put there meanwhile, nor the file's last name: the name
/// is first renamed to `aside`, a name in the same folder no one else
/// uses, then removed only if it is that file there and `keep` still
/// holds the file too, checked just before; otherwise it goes back. A
/// crash in between leaves the file at `aside`, which [`put_back`]
/// returns. Returns whether the name was removed; fails, the name back,
/// if `keep` no longer holds the file.
pub fn remove(
    files: &dyn FileSystem,
    path: &Path,
    aside: &Path,
    keep: &Path,
    identity: FileIdentity,
) -> io::Result<bool> {
    files.rename(path, aside)?;
    if !holds(aside, identity) {
        files.rename(aside, path)?;
        return Ok(false);
    }
    if !holds(keep, identity) {
        files.rename(aside, path)?;
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the file's new name no longer holds it",
        ));
    }
    files.unlink(aside)?;
    Ok(true)
}

/// Returns the file `identity` from `aside`, where a removal of the name
/// `path` interrupted by a crash left it: renamed back to `path` if that
/// is free, or dropped if the file has a name still, at `path` or at
/// `other`. Otherwise it stays aside, never lost, and this fails.
pub fn put_back(
    files: &dyn FileSystem,
    path: &Path,
    aside: &Path,
    other: &Path,
    identity: FileIdentity,
) -> io::Result<()> {
    if !holds(aside, identity) {
        return Ok(());
    }
    if lookup(path)? == Entry::Nothing {
        return files.rename(aside, path);
    }
    if holds(path, identity) || holds(other, identity) {
        return files.unlink(aside);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "another file took the name of a file set aside",
    ))
}

/// Why a library folder cannot be kept organised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// A kind of file system organising refuses: its name.
    Kind(&'static str),
    /// A step of the probe failed: what it tried, and the system's error.
    Probe(&'static str, String),
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind(kind) => write!(
                f,
                "The library folder is on {kind}, where Glister cannot move files safely."
            ),
            Self::Probe(step, error) => write!(
                f,
                "The library folder's disk cannot move files safely: {step} failed ({error})."
            ),
        }
    }
}

/// The file systems refused whatever the probe finds: network shares,
/// whose links and syncs depend on the server, FUSE, whose behaviour is
/// the user program's, and FAT and exFAT, which have no hard links.
fn refused(kind: u32) -> Option<&'static str> {
    match kind {
        // CIFS, SMB2, SMB.
        0xFF53_4D42 | 0xFE53_4D42 | 0x517B => Some("a network share (SMB)"),
        0x6573_5546 => Some("a FUSE file system"),
        0x4D44 => Some("a FAT file system"),
        0x2011_BAB0 => Some("an exFAT file system"),
        _ => None,
    }
}

/// What the name of a probe's folder in the library folder starts with:
/// hidden, so that nothing lists it.
const PROBE_PREFIX: &str = ".glister-probe-";

/// The names the probe makes in its folder.
const PROBE_NAMES: [&str; 3] = ["file", "link", "other"];

/// Checks that organising can move files in `root` safely: its file
/// system is not one refused by kind, and in a hidden folder it makes
/// for this check alone, each primitive does what it says: a file is
/// written and synced, a hard link names the same file, a link and a
/// rename onto a taken name fail and leave it, removing a name leaves
/// the file at the other, and a folder's names are synced. The folder is
/// removed afterwards; nothing the check did not make is ever removed,
/// so a folder a crash left stays.
pub fn check(files: &dyn FileSystem, root: &Path) -> Result<(), Unsupported> {
    let kind = files
        .kind(root)
        .map_err(|error| Unsupported::Probe("reading the file system's type", error.to_string()))?;
    if let Some(name) = refused(kind) {
        return Err(Unsupported::Kind(name));
    }
    // A name no earlier check took: making the folder fails on one taken.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let folder = root.join(format!("{PROBE_PREFIX}{}-{now}", std::process::id()));
    files
        .make_folder(&folder)
        .map_err(|error| Unsupported::Probe("making a folder", error.to_string()))?;
    let probed = probe(files, &folder);
    for name in PROBE_NAMES {
        let _ = files.unlink(&folder.join(name));
    }
    let removed = files.remove_folder(&folder);
    probed?;
    removed.map_err(|error| Unsupported::Probe("removing a folder", error.to_string()))
}

fn probe(files: &dyn FileSystem, folder: &Path) -> Result<(), Unsupported> {
    const BYTES: &[u8] = b"Glister checks that this disk can move files safely.\n";
    let step =
        |step: &'static str| move |error: io::Error| Unsupported::Probe(step, error.to_string());
    let [file, link, other] = PROBE_NAMES.map(|name| folder.join(name));
    files
        .write_new(&file, BYTES)
        .map_err(step("writing a file"))?;
    files
        .write_new(&other, b"another file\n")
        .map_err(step("writing a file"))?;
    files
        .link(&file, &link)
        .map_err(step("giving a file a second name"))?;
    let named = lookup(&file).map_err(step("reading a file's identity"))?;
    if !matches!(named, Entry::File(identity) if holds(&link, identity)) {
        return Err(Unsupported::Probe(
            "giving a file a second name",
            "the second name is another file".to_owned(),
        ));
    }
    let refuses = |result: io::Result<()>| match result {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
        Ok(()) => Err(io::Error::other("a name that was taken was replaced")),
    };
    refuses(files.link(&file, &other)).map_err(step("refusing a link onto a taken name"))?;
    refuses(files.rename(&file, &other)).map_err(step("refusing a rename onto a taken name"))?;
    files.unlink(&file).map_err(step("removing a name"))?;
    files
        .sync_folder(folder)
        .map_err(step("syncing a folder"))?;
    match fs::read(&link) {
        Ok(bytes) if bytes == BYTES => Ok(()),
        Ok(_) => Err(Unsupported::Probe(
            "keeping a file by its second name",
            "it holds other bytes".to_owned(),
        )),
        Err(error) => Err(step("keeping a file by its second name")(error)),
    }
}
