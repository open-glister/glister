// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Measures a folder import: reading the folder, then copying it into a
//! new library in a temporary folder, each copy verified as Glister makes
//! it.
//!
//! ```sh
//! tools/isolated cargo run --release -p glister-app --example folder_import_throughput -- FOLDER
//! ```
//!
//! FOLDER is only read. Give it synthetic or demo pictures, never a real
//! library or card: the library made is deleted afterwards, but the run
//! reads every file.

use std::{path::PathBuf, sync::atomic::AtomicBool, time::Instant};

use glister_app::{
    folder_import::{self, Disk},
    library::Library,
};

fn main() {
    let Some(source) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("usage: folder_import_throughput FOLDER");
        std::process::exit(2);
    };
    let dir = tempfile::tempdir().expect("temporary folder");
    let root = dir.path().join("library");
    std::fs::create_dir(&root).expect("library folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");
    folder_import::set_library_folder(&library, root).expect("library folder");
    let cancel = AtomicBool::new(false);

    // Outside the timing: the application has GIO set up long before.
    let source = gtk::gio::File::for_path(source);
    let started = Instant::now();
    let scan =
        folder_import::scan(&library, &source, false, false, &cancel, &|_| {}).expect("scan");
    let scanned = started.elapsed();
    let bytes = scan.bytes();
    let started = Instant::now();
    let report =
        folder_import::import(&library, &scan, 1, &Disk, false, &cancel, &|_| {}).expect("import");
    let copied = started.elapsed().as_secs_f64();

    println!(
        "scan: {} new, {} in the library, {} repeated, {} unsupported in {:.1} ms",
        scan.new.len(),
        scan.in_library,
        scan.repeated,
        scan.unsupported,
        scanned.as_secs_f64() * 1000.0
    );
    println!(
        "import: {} imported, {} failed, {:.1} MB in {copied:.2} s: {:.1} files/s, {:.1} MB/s",
        report.imported,
        report.failed.len(),
        bytes as f64 / 1e6,
        report.imported as f64 / copied,
        bytes as f64 / 1e6 / copied
    );
}
