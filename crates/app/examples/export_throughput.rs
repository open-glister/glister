// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Measures an export: imports a folder into a new library in a temporary
//! folder, then exports COUNT copies of its photos, taken in turn, at a
//! long edge of EDGE pixels without the location, into another temporary
//! folder. Copies of the same photo get `name-1.jpg` and so on.
//!
//! ```sh
//! tools/isolated cargo run --release -p glister-app --example export_throughput -- FOLDER [COUNT] [EDGE]
//! ```
//!
//! FOLDER is only read. Give it synthetic or demo pictures, never a real
//! library or card: everything made is deleted afterwards. COUNT is 100
//! and EDGE 2048 unless given.

use std::{path::PathBuf, sync::atomic::AtomicBool, time::Instant};

use glister_app::{
    export::{self, MetadataChoice, Settings},
    folder_import::{self, Disk},
    library::Library,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(source) = args.next().map(PathBuf::from) else {
        eprintln!("usage: export_throughput FOLDER [COUNT] [EDGE]");
        std::process::exit(2);
    };
    let count: usize = args
        .next()
        .map_or(100, |count| count.parse().expect("COUNT"));
    let edge: u32 = args.next().map_or(2048, |edge| edge.parse().expect("EDGE"));
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().join("library");
    let folder = dir.path().join("exported");
    std::fs::create_dir(&root).expect("library folder");
    std::fs::create_dir(&folder).expect("export folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");
    folder_import::set_library_folder(&library, root).expect("library folder");
    let cancel = AtomicBool::new(false);
    let source = gtk::gio::File::for_path(source);
    let scan =
        folder_import::scan(&library, &source, false, false, &cancel, &|_| {}).expect("scan");
    folder_import::import(&library, &scan, 1, &Disk, false, &cancel, &|_| {}).expect("import");

    let ids = library
        .run(|opened| opened.store.timeline().expect("timeline"))
        .recv_blocking()
        .expect("library")
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    let photos = export::originals(&library, ids).expect("originals");
    assert!(!photos.is_empty(), "no photo imported");
    let originals: Vec<_> = photos.iter().cycle().take(count).cloned().collect();
    let settings = Settings {
        long_edge: Some(edge),
        video_short_side: None,
        quality: glister_media::export::DEFAULT_QUALITY,
        metadata: MetadataChoice::RemoveLocation,
        folder: folder.clone(),
    };

    let started = Instant::now();
    let report = export::export(&originals, &settings, &Disk, &cancel, &|_| {}).expect("export");
    let seconds = started.elapsed().as_secs_f64();
    let bytes: u64 = std::fs::read_dir(&folder)
        .expect("exported")
        .map(|entry| entry.expect("entry").metadata().expect("metadata").len())
        .sum();
    println!(
        "export: {} copies of {} photos at {edge} px, {} failed, {:.1} MB in {seconds:.2} s: \
         {:.1} copies/s, {:.0} ms a copy",
        report.photos,
        photos.len(),
        report.failed.len(),
        bytes as f64 / 1e6,
        report.photos as f64 / seconds,
        seconds * 1000.0 / report.photos.max(1) as f64
    );
}
