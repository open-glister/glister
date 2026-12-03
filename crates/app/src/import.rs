// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `glister --library-root DIR --import-shotwell PATH`: adopt a Shotwell
//! library's files in place. Nothing is copied, moved or written but the
//! Glister database; the Shotwell database is read from a private copy.

use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

use glister_library_store::{EditCounts, LibraryStore};
use glister_shotwell_import::{ImportOptions, ImportSummary, import_shotwell};
use gtk::glib;
use jiff::tz::TimeZone;
use sha2::{Digest, Sha256};

use crate::{facts, library::INDEX_BATCH};

/// Where Shotwell keeps its library for this user: its own data folder,
/// then the Flatpak's.
pub fn shotwell_databases() -> Vec<PathBuf> {
    vec![
        glib::user_data_dir().join("shotwell/data/photo.db"),
        glib::home_dir().join(".var/app/org.gnome.Shotwell/data/shotwell/data/photo.db"),
    ]
}

/// A file's size, modification time and SHA-256.
type FileState = (u64, SystemTime, [u8; 32]);

/// A SQLite database's state on disk: its file's and its write-ahead
/// log's, each absent or as its size, modification time and SHA-256.
/// Equal before and after an import, the import wrote nothing. The `-shm`
/// index is left out: it is shared memory, which every reader updates as
/// it takes its locks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint([Option<FileState>; 2]);

/// The state of the database at `database` on disk.
pub fn fingerprint(database: &Path) -> io::Result<Fingerprint> {
    let state = |path: &Path| -> io::Result<Option<FileState>> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 1 << 20];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(Some((
            metadata.len(),
            metadata.modified()?,
            hasher.finalize().into(),
        )))
    };
    let mut log = OsString::from(database.as_os_str());
    log.push("-wal");
    Ok(Fingerprint([state(database)?, state(Path::new(&log))?]))
}

/// What reading the files the library had not read yet found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FilesRead {
    pub read: usize,
    /// Files not found now (an unmounted disk): left to read later.
    pub not_found: usize,
    /// The values, across the library, kept from Shotwell as the user's
    /// corrections because the files say otherwise or nothing.
    pub kept: EditCounts,
}

/// Read the files the library at `database` has not read yet, as the
/// window does in the background, and store what they say. A library with
/// none, such as one an empty import left without a root, reads nothing.
pub fn read_new_files(database: &Path) -> Result<FilesRead, String> {
    let mut store = LibraryStore::open(database).map_err(|error| error.to_string())?;
    let unread = store.unread_files().map_err(|error| error.to_string())?;
    let kept = |store: &LibraryStore| store.edit_counts().map_err(|error| error.to_string());
    if unread.is_empty() {
        return Ok(FilesRead {
            kept: kept(&store)?,
            ..FilesRead::default()
        });
    }
    let root = store
        .library_root()
        .map_err(|error| error.to_string())?
        .ok_or("the library has no root yet")?;
    let zone = TimeZone::system();
    let mut read = 0;
    for batch in unread.chunks(INDEX_BATCH) {
        let facts = facts::read_files(&root, batch, &zone);
        read += facts.len();
        store
            .record_file_facts(&facts, &zone)
            .map_err(|error| error.to_string())?;
    }
    Ok(FilesRead {
        read,
        not_found: unread.len() - read,
        kept: kept(&store)?,
    })
}

/// Import the Shotwell database `shotwell` into the library database at
/// `database`, whose root is `library_root`, or the one it already has.
///
/// The first import records the root only once Shotwell had items under
/// it, so a mistyped root can be corrected by importing again.
pub fn import(
    database: &Path,
    library_root: Option<&Path>,
    shotwell: &Path,
) -> Result<ImportSummary, String> {
    if !shotwell.is_file() {
        return Err(format!("no Shotwell database at {}", shotwell.display()));
    }
    if let Some(root) = library_root.filter(|root| !root.is_dir()) {
        return Err(format!(
            "the library root {} is not a folder",
            root.display()
        ));
    }
    let mut store = LibraryStore::open(database).map_err(|error| error.to_string())?;
    let recorded = store.library_root().map_err(|error| error.to_string())?;
    let root = match (library_root, recorded.as_deref()) {
        (Some(root), Some(recorded)) if root != recorded => {
            return Err(format!(
                "the library root is already {}, not {}",
                recorded.display(),
                root.display()
            ));
        }
        (Some(root), _) | (None, Some(root)) => root,
        (None, None) => {
            return Err("the library has no root yet: give one with --library-root".to_owned());
        }
    };
    let summary = import_shotwell(shotwell, &mut store, &ImportOptions::new(root))
        .map_err(|error| error.to_string())?;
    let read = summary.photos_read + summary.videos_read;
    if recorded.is_none() && read > 0 && summary.skipped_outside_root == read {
        return Err(format!(
            "none of Shotwell's {read} items lies under {}: no root recorded",
            root.display()
        ));
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use glister_shotwell_import::synthetic::{
        SyntheticPhoto, SyntheticShotwellLibrary, write_synthetic_shotwell_db,
    };

    use super::*;

    #[test]
    fn a_root_holding_no_item_is_not_recorded() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (right, wrong) = (dir.path().join("photos"), dir.path().join("other"));
        std::fs::create_dir_all(&right).expect("photos");
        std::fs::create_dir_all(&wrong).expect("other");
        let shotwell = dir.path().join("photo.db");
        write_synthetic_shotwell_db(
            &shotwell,
            &SyntheticShotwellLibrary {
                photos: vec![SyntheticPhoto::new(
                    1,
                    right.join("a.jpg").to_string_lossy().into_owned(),
                )],
                ..SyntheticShotwellLibrary::default()
            },
        )
        .expect("Shotwell db");
        let database = dir.path().join("library.db");

        assert!(import(&database, Some(&wrong), &shotwell).is_err());
        let summary = import(&database, Some(&right), &shotwell).expect("import");

        assert_eq!(summary.merged.items_inserted, 1);
        assert_eq!(
            LibraryStore::open(&database).expect("store").library_root(),
            Ok(Some(right))
        );
    }

    #[test]
    fn an_empty_first_import_reads_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let shotwell = dir.path().join("photo.db");
        write_synthetic_shotwell_db(&shotwell, &SyntheticShotwellLibrary::default())
            .expect("Shotwell db");
        let database = dir.path().join("library.db");

        import(&database, Some(dir.path()), &shotwell).expect("import");

        assert_eq!(read_new_files(&database), Ok(FilesRead::default()));
    }
}
