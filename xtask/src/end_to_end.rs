// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! End to end on a small generated library: test library, synthetic
//! Shotwell database, `glister --import-shotwell`, reading the files,
//! thumbnails. Checks that the facts come from the files, that a new
//! Shotwell import keeps them, and that neither the originals nor the
//! Shotwell database are ever written.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    time::SystemTime,
};

use glister_domain::{MediaItem, MediaKind};
use glister_library_store::LibraryStore;
use glister_media::{PoolConfig, ThumbnailCache, ThumbnailPool};
use serde::Deserialize;

/// A file's length, modification time and content hash.
type Fingerprint = (u64, SystemTime, u64);

/// Every file under `root`, by path.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Fingerprint> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("read folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let metadata = fs::metadata(&path).expect("metadata");
            let mut hasher = DefaultHasher::new();
            fs::read(&path).expect("read").hash(&mut hasher);
            files.insert(
                path,
                (
                    metadata.len(),
                    metadata.modified().expect("mtime"),
                    hasher.finish(),
                ),
            );
        }
    }
    files
}

#[derive(Deserialize)]
struct Manifest {
    items: Vec<Expected>,
}

/// What the generator wrote into one file.
#[derive(Deserialize)]
struct Expected {
    path: String,
    width: u32,
    height: u32,
    orientation: u16,
    captured: Option<String>,
    camera_model: Option<String>,
    duration_ms: Option<u64>,
    bytes: u64,
}

/// Every item, by its path relative to the library root.
fn items_by_path(store: &LibraryStore) -> HashMap<String, MediaItem> {
    store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| {
            let item = store.item(entry.id).expect("item").expect("present");
            (entry.path.as_path().to_string_lossy().into_owned(), item)
        })
        .collect()
}

#[test]
fn a_generated_library_goes_from_shotwell_to_thumbnails_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let library = dir.path().join("library");
    crate::test_library::run(&[
        "--count".to_owned(),
        "40".to_owned(),
        "--out".to_owned(),
        library.to_string_lossy().into_owned(),
    ])
    .expect("test library");
    let shotwell = dir.path().join("shotwell").join("photo.db");
    let written = crate::synthetic_shotwell::write(&library, &shotwell).expect("Shotwell db");
    assert!(written.events.len() > 1 && !written.tags.is_empty());
    let manifest: Manifest =
        serde_json::from_slice(&fs::read(library.join("manifest.json")).expect("manifest"))
            .expect("parse manifest");
    let originals = snapshot(&library);
    let shotwell_before = snapshot(shotwell.parent().expect("folder"));
    let database = glister_app::database_path(&dir.path().join("data"));

    let summary =
        glister_app::import::import(&database, Some(&library), &shotwell).expect("import");

    assert_eq!(summary.skipped_outside_root, 0);
    assert_eq!(summary.merged.items_inserted as usize, manifest.items.len());
    assert_eq!(
        snapshot(shotwell.parent().expect("folder")),
        shotwell_before
    );

    // The indexer's work: read every file, store what it says.
    let mut store = LibraryStore::open(&database).expect("library");
    let unread = store.unread_files().expect("unread");
    assert_eq!(unread.len(), manifest.items.len());
    let facts = glister_app::facts::read_files(&library, &unread);
    assert_eq!(facts.len(), unread.len());
    store.record_file_facts(&facts).expect("record");
    assert_eq!(store.unread_files().expect("unread"), Vec::new());

    let items = items_by_path(&store);
    for expected in &manifest.items {
        let item = &items[&expected.path];
        let size = item.pixel_size.expect("pixel size");
        assert_eq!(
            (size.width(), size.height()),
            (expected.width, expected.height),
            "{}",
            expected.path
        );
        assert_eq!(item.file_size, expected.bytes);
        assert_eq!(item.orientation.exif(), expected.orientation);
        assert_eq!(item.facts.camera_model, expected.camera_model);
        match item.kind {
            MediaKind::Photo => {
                // `2024-07-14T18:30:05+02:00`: the wall clock and the offset
                // come from the file, which Shotwell's time lacks.
                let captured = item.captured.map(|captured| {
                    (
                        captured.local.seconds(),
                        captured.utc_offset.map(|offset| offset.seconds()),
                    )
                });
                let expected_time = expected.captured.as_deref().map(wall_clock_and_offset);
                if expected_time.is_some() {
                    assert_eq!(captured, expected_time, "{}", expected.path);
                }
            }
            MediaKind::Video => {
                let duration = item.video_duration.expect("duration").as_millis() as u64;
                let expected = expected.duration_ms.expect("expected duration");
                assert!(duration.abs_diff(expected) <= 100, "{duration} ms");
            }
        }
    }

    // A new Shotwell import leaves what the files said.
    glister_app::import::import(&database, None, &shotwell).expect("import again");
    let store = LibraryStore::open(&database).expect("library");
    assert_eq!(items_by_path(&store), items);
    assert_eq!(
        snapshot(shotwell.parent().expect("folder")),
        shotwell_before
    );

    // Every item gets a thumbnail.
    let cache = ThumbnailCache::new(dir.path().join("thumbnails"));
    let (pool, results) = ThumbnailPool::new(cache, PoolConfig::default());
    let tickets: Vec<_> = store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| {
            let kind = match entry.kind {
                MediaKind::Photo => glister_media::MediaKind::Photo,
                MediaKind::Video => glister_media::MediaKind::Video,
            };
            pool.request(
                entry.id.get().to_string(),
                entry.path.resolve(&library),
                kind,
                256,
            )
        })
        .collect();
    for _ in &tickets {
        let result = results.recv_blocking().expect("a thumbnail result");
        assert!(
            result.outcome.is_ok(),
            "{}: {:?}",
            result.key,
            result.outcome
        );
    }
    drop(tickets);
    drop(pool);

    // No original was written, moved, renamed or deleted, and nothing new
    // appeared among them.
    assert_eq!(snapshot(&library), originals);
}

/// A manifest time, `2024-07-14T18:30:05`, maybe with milliseconds and an
/// offset (`+02:00`), as the library stores it: wall-clock seconds, and the
/// offset in seconds.
fn wall_clock_and_offset(iso: &str) -> (i64, Option<i32>) {
    let wall_clock: jiff::civil::DateTime = iso[..19].parse().expect("manifest time");
    let seconds = jiff::tz::Offset::UTC
        .to_timestamp(wall_clock)
        .expect("in range")
        .as_second();
    let offset = iso
        .get(19..)
        .and_then(|rest| rest.get(rest.len().checked_sub(6)?..))
        .filter(|offset| offset.starts_with(['+', '-']))
        .map(|offset| {
            let hours: i32 = offset[1..3].parse().expect("hours");
            let minutes: i32 = offset[4..6].parse().expect("minutes");
            let seconds = hours * 3600 + minutes * 60;
            if offset.starts_with('-') {
                -seconds
            } else {
                seconds
            }
        });
    (seconds, offset)
}
