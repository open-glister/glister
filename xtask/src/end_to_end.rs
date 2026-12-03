// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! End to end on a small generated library: test library, synthetic
//! Shotwell database, `glister --import-shotwell`, reading the files,
//! thumbnails. Checks that the facts come from the files, except the values
//! corrected in Shotwell, which are kept as the user's; that a new Shotwell
//! import and a restart keep all of them; and that neither the originals
//! nor the Shotwell database are ever written.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    time::SystemTime,
};

use glister_domain::{MediaItem, MediaKind};
use glister_library_store::{EditCounts, EditedFacts, LibraryStore};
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
    gps: Option<Gps>,
    title: Option<String>,
    comment: Option<String>,
    duration_ms: Option<u64>,
    bytes: u64,
}

#[derive(Deserialize)]
struct Gps {
    latitude: f64,
    longitude: f64,
}

/// What Shotwell holds for one file.
struct InShotwell {
    exposure_time: Option<i64>,
    gps: Option<(f64, f64)>,
    title: Option<String>,
    comment: Option<String>,
}

/// Shotwell's values, by path relative to `library`.
fn shotwell_values(
    library: &Path,
    written: &glister_shotwell_import::synthetic::SyntheticShotwellLibrary,
) -> HashMap<String, InShotwell> {
    let relative = |filename: &str| {
        Path::new(filename)
            .strip_prefix(library)
            .expect("inside the library")
            .to_string_lossy()
            .into_owned()
    };
    let photos = written.photos.iter().map(|photo| {
        (
            relative(&photo.filename),
            InShotwell {
                exposure_time: photo.exposure_time,
                gps: photo.gps,
                title: photo.title.clone(),
                comment: photo.comment.clone(),
            },
        )
    });
    let videos = written.videos.iter().map(|video| {
        (
            relative(&video.filename),
            InShotwell {
                exposure_time: video.exposure_time,
                gps: None,
                title: video.title.clone(),
                comment: video.comment.clone(),
            },
        )
    });
    photos.chain(videos).collect()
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
    let facts = glister_app::facts::read_files(&library, &unread, &jiff::tz::TimeZone::system());
    assert_eq!(facts.len(), unread.len());
    store
        .record_file_facts(&facts, &jiff::tz::TimeZone::system())
        .expect("record");
    assert_eq!(store.unread_files().expect("unread"), Vec::new());

    let zone = jiff::tz::TimeZone::system();
    let in_shotwell = shotwell_values(&library, &written);
    let items = items_by_path(&store);
    let mut corrected = EditCounts::default();
    for expected in &manifest.items {
        let item = &items[&expected.path];
        let shotwell = &in_shotwell[&expected.path];
        let path = &expected.path;
        let size = item.pixel_size.expect("pixel size");
        assert_eq!(
            (size.width(), size.height()),
            (expected.width, expected.height),
            "{path}"
        );
        assert_eq!(item.file_size, expected.bytes);
        assert_eq!(item.orientation.exif(), expected.orientation);
        assert_eq!(item.facts.camera_model, expected.camera_model);
        if item.kind == MediaKind::Video {
            let duration = item.video_duration.expect("duration").as_millis() as u64;
            let expected = expected.duration_ms.expect("expected duration");
            assert!(duration.abs_diff(expected) <= 100, "{duration} ms");
        }

        // The time Shotwell stored for the file's: the wall clock read on
        // this computer's clock, or a clip's instant. Any other was set by
        // the user.
        let (file_time, file_time_in_shotwell) =
            match (item.kind, expected.captured.as_deref()) {
                (_, None) => (None, None),
                (MediaKind::Photo, Some(iso)) => {
                    let (wall_clock, offset) = wall_clock_and_offset(iso);
                    let in_shotwell = zone
                        .to_ambiguous_timestamp(jiff::tz::Offset::UTC.to_datetime(
                            jiff::Timestamp::from_second(wall_clock).expect("in range"),
                        ))
                        .compatible()
                        .expect("resolved")
                        .as_second();
                    (Some((wall_clock, offset)), Some(in_shotwell))
                }
                (MediaKind::Video, Some(iso)) => {
                    let instant: jiff::Timestamp = iso.parse().expect("clip time");
                    (
                        Some((on_clock(instant.as_second(), &zone), None)),
                        Some(instant.as_second()),
                    )
                }
            };
        let time_corrected = shotwell.exposure_time != file_time_in_shotwell;
        let expected_time = if time_corrected {
            shotwell
                .exposure_time
                .map(|time| (on_clock(time, &zone), None))
        } else {
            file_time
        };
        let captured = item.captured.map(|captured| {
            (
                captured.local.seconds(),
                captured.utc_offset.map(|offset| offset.seconds()),
            )
        });
        assert_eq!(captured, expected_time, "{path}");

        let file_place = expected
            .gps
            .as_ref()
            .map(|gps| (gps.latitude, gps.longitude));
        let place_corrected = file_place.is_none() && shotwell.gps.is_some();
        let place = item
            .facts
            .location
            .map(|point| (point.latitude, point.longitude));
        match (place, file_place.or(shotwell.gps)) {
            (Some(place), Some(expected)) => assert!(
                (place.0 - expected.0).abs() < 1e-6 && (place.1 - expected.1).abs() < 1e-6,
                "{path}: {place:?}"
            ),
            (place, expected) => assert_eq!(place, expected, "{path}"),
        }
        // Shotwell's title and comment are the file's unless the user
        // changed them.
        assert_eq!(item.title, shotwell.title, "{path}");
        assert_eq!(item.comment, shotwell.comment, "{path}");
        let title_corrected = shotwell.title != expected.title;
        let comment_corrected = shotwell.comment != expected.comment;

        let edited = [
            (time_corrected, EditedFacts::CAPTURE_TIME),
            (place_corrected, EditedFacts::LOCATION),
            (title_corrected, EditedFacts::TITLE),
            (comment_corrected, EditedFacts::COMMENT),
        ]
        .into_iter()
        .filter(|(corrected, _)| *corrected)
        .fold(EditedFacts::empty(), |edited, (_, fact)| edited.union(fact));
        let id = store
            .timeline()
            .expect("timeline")
            .into_iter()
            .find(|entry| entry.path.as_path() == Path::new(path))
            .expect("listed")
            .id;
        assert_eq!(store.edited_facts(id), Ok(edited), "{path}");
        corrected.capture_time += u32::from(time_corrected);
        corrected.location += u32::from(place_corrected);
        corrected.title += u32::from(title_corrected);
        corrected.comment += u32::from(comment_corrected);
    }
    assert_eq!(store.edit_counts(), Ok(corrected));
    assert!(
        corrected.capture_time > 1
            && corrected.location > 0
            && corrected.title > 1
            && corrected.comment > 1,
        "{corrected:?}"
    );
    drop(store);

    // After a restart, a new Shotwell import leaves what the files said
    // and what the user corrected.
    glister_app::import::import(&database, None, &shotwell).expect("import again");
    let store = LibraryStore::open(&database).expect("library");
    assert_eq!(items_by_path(&store), items);
    assert_eq!(store.edit_counts(), Ok(corrected));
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

/// The wall-clock time, as the library stores it, a clock in `zone`
/// showed at `unix`.
fn on_clock(unix: i64, zone: &jiff::tz::TimeZone) -> i64 {
    let offset = zone.to_offset(jiff::Timestamp::from_second(unix).expect("in range"));
    unix + i64::from(offset.seconds())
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
