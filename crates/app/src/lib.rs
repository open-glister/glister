// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The application: the library, its files and the user interface wired
//! together. The `glister` binary parses its command line and calls in.

#![forbid(unsafe_code)]

mod changed;
mod details;
pub mod devices;
mod duplicates;
mod editor;
pub mod export;
mod face_crops;
pub mod facts;
pub mod folder_import;
pub mod heavy;
pub mod heavy_videos;
pub mod import;
pub mod library;
pub mod missing;
pub mod organise;
pub mod people;
pub mod people_source;
mod photo_edits;
mod pictures;
pub mod places;
pub mod replace;
mod scanned_thumbnails;
pub mod sidecars;
pub mod source;
mod themes;
pub mod trash;
pub mod video_edits;

use std::{path::PathBuf, time::SystemTime};

use gtk::glib;

/// Where Glister keeps its data: `$XDG_DATA_HOME/glister`.
pub fn data_dir() -> PathBuf {
    glib::user_data_dir().join("glister")
}

/// The library database in `data_dir`.
pub fn database_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("library.db")
}

/// The current time, in Unix seconds.
pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}
