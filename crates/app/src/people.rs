// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! People (faces) from the command line, and the background face scanner.
//! Everything printed is a count or a rate: never a name, a file or a box.

use std::path::{Path, PathBuf};
use std::time::Instant;

use glister_face_scanner::{Outcome, Progress, ScanConfig, Scanner, WORKER_NAME};
use glister_faces::Models;
use glister_library_store::LibraryStore;

/// Where the packaged face models live (`docs/models.md`).
pub const DEFAULT_MODELS: &str = "/usr/share/glister/models";

/// The scanner's settings: the worker beside the running executable.
fn config(database: &Path, models: Option<PathBuf>) -> Result<ScanConfig, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("cannot locate the running executable: {error}"))?;
    Ok(ScanConfig {
        database: database.to_owned(),
        worker: executable.with_file_name(WORKER_NAME),
        models: models.unwrap_or_else(|| PathBuf::from(DEFAULT_MODELS)),
        threads: None,
        on_battery: glister_face_scanner::power::on_battery,
    })
}

/// Scans in the background while the window is open, if People is on.
/// Stops when dropped.
pub fn background_scanner(database: &Path, models: Option<PathBuf>) -> Option<Scanner> {
    let config = match config(database, models) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("glister: the face scanner cannot start: {error}");
            return None;
        }
    };
    Some(Scanner::start(config, |progress| {
        glister_profiler::profile!(
            "people: {} of {} photos scanned, {} faces, {} failed{}",
            progress.scanned,
            progress.total,
            progress.faces,
            progress.failed,
            if progress.paused {
                ", paused on battery"
            } else {
                ""
            }
        );
    }))
}

/// `glister --people-scan`: turns People on and scans every photo not
/// scanned yet, printing counts and rates.
pub fn scan(database: &Path, models: Option<PathBuf>) -> Result<(), String> {
    let config = config(database, models)?;
    LibraryStore::open(database)
        .and_then(|mut store| store.set_people_enabled(true))
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    let report = glister_face_scanner::scan(&config, |progress: &Progress| {
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{} of {} photos scanned ({:.1} photos/s), {} faces, {} failed{}",
            progress.scanned,
            progress.total,
            progress.scanned as f64 / seconds,
            progress.faces,
            progress.failed,
            if progress.paused {
                "; paused on battery"
            } else {
                ""
            }
        );
    })
    .map_err(|error| error.to_string())?;
    let progress = report.progress;
    let seconds = report.elapsed.as_secs_f64();
    match report.outcome {
        Outcome::Finished => println!(
            "Scanned {} photos in {:.1} s ({:.2} photos/s): {} faces found, {} photos could \
             not be read.",
            progress.scanned,
            seconds,
            progress.scanned as f64 / seconds,
            progress.faces,
            progress.failed
        ),
        Outcome::Off | Outcome::TurnedOff => println!("People was turned off; the scan stopped."),
        Outcome::Stopped => println!("The scan stopped."),
    }
    Ok(())
}

/// `glister --people-stats`: counts only.
pub fn stats(database: &Path) -> Result<(), String> {
    let store = LibraryStore::open(database).map_err(|error| error.to_string())?;
    let stats = store
        .face_stats(Models::EMBEDDER_ID)
        .map_err(|error| error.to_string())?;
    println!(
        "People recognition: {}\n\
         Photos scanned: {} of {} ({})\n\
         Faces: {} ({} named by you, {} named automatically, {} in {} unnamed groups, \
         {} not faces, {} ignored)\n\
         People: {}; \"not this person\" corrections: {}",
        if stats.enabled { "on" } else { "off" },
        stats.scanned_photos,
        stats.photos,
        Models::EMBEDDER_ID,
        stats.faces,
        stats.faces_named_by_user,
        stats.faces_named_automatically,
        stats.faces_in_unnamed_clusters,
        stats.unnamed_clusters,
        stats.not_faces,
        stats.ignored_faces,
        stats.people,
        stats.rejections,
    );
    Ok(())
}

/// `glister --people-delete`: deletes all face data and turns People off.
pub fn delete(database: &Path) -> Result<(), String> {
    let emptied = LibraryStore::open(database)
        .and_then(|mut store| store.delete_all_face_data())
        .map_err(|error| error.to_string())?;
    println!("All face data deleted; People is off.");
    if !emptied {
        println!(
            "Glister is open elsewhere: the database's write-ahead log keeps older pages \
             until it closes."
        );
    }
    Ok(())
}
