// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! `glister --library-root DIR --import-shotwell PATH`: adopt a Shotwell
//! library's files in place. Nothing is copied, moved or written but the
//! Glister database; the Shotwell database is opened read-only.

use std::path::Path;

use glister_library_store::LibraryStore;
use glister_shotwell_import::{ImportOptions, ImportSummary, import_shotwell};

/// Import the Shotwell database `shotwell` into the library database at
/// `database`, whose root is `library_root`, or the one it already has.
pub fn import(
    database: &Path,
    library_root: Option<&Path>,
    shotwell: &Path,
) -> Result<ImportSummary, String> {
    if !shotwell.is_file() {
        return Err(format!("no Shotwell database at {}", shotwell.display()));
    }
    let mut store = LibraryStore::open(database).map_err(|error| error.to_string())?;
    let root = match library_root {
        Some(root) => {
            if !root.is_dir() {
                return Err(format!(
                    "the library root {} is not a folder",
                    root.display()
                ));
            }
            store
                .set_library_root(root)
                .map_err(|error| error.to_string())?;
            root.to_owned()
        }
        None => store
            .library_root()
            .map_err(|error| error.to_string())?
            .ok_or("the library has no root yet: give one with --library-root")?,
    };
    import_shotwell(shotwell, &mut store, &ImportOptions::new(root))
        .map_err(|error| error.to_string())
}
