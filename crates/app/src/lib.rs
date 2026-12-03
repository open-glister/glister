// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The application: the library, its files and the user interface wired
//! together. The `glister` binary parses its command line and calls in.

#![forbid(unsafe_code)]

mod details;
mod face_crops;
pub mod facts;
pub mod import;
pub mod library;
pub mod people;
pub mod people_source;
mod pictures;
pub mod sidecars;
pub mod source;
pub mod trash;

use std::path::PathBuf;

use gtk::glib;

/// Where Glister keeps its data: `$XDG_DATA_HOME/glister`.
pub fn data_dir() -> PathBuf {
    glib::user_data_dir().join("glister")
}

/// The library database in `data_dir`.
pub fn database_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("library.db")
}
