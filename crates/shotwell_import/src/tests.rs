// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use glister_domain::{GeoPoint, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize};
use glister_library_store::{LibraryStore, TagSummary};

use super::*;
use crate::synthetic::{
    SyntheticEvent, SyntheticPhoto, SyntheticShotwellLibrary, SyntheticTag, SyntheticVideo,
    photo_source_id, video_source_id, write_synthetic_shotwell_db,
};

const ROOT: &str = "/home/user/Pictures/Library";
/// 2024-06-15 12:00:00 UTC: 14:00 in Paris (summer time).
const JUNE_NOON_UTC: i64 = 1_718_452_800;
/// 2024-01-15 12:00:00 UTC: 13:00 in Paris.
const JANUARY_NOON_UTC: i64 = 1_705_320_000;

/// A scratch folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "glister-shotwell-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("scratch folder");
        Self(path)
    }

    fn shotwell(&self, library: &SyntheticShotwellLibrary) -> PathBuf {
        let path = self.0.join("photo.db");
        write_synthetic_shotwell_db(&path, library).expect("synthetic Shotwell database");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn options() -> ImportOptions {
    ImportOptions {
        library_root: PathBuf::from(ROOT),
        time_zone: TimeZone::get("Europe/Paris").expect("the system time zone database"),
    }
}

fn in_root(path: &str) -> String {
    format!("{ROOT}/{path}")
}

fn import(shotwell: &Path, store: &mut LibraryStore) -> ImportSummary {
    import_shotwell(shotwell, store, &options()).expect("import")
}

fn all_items(store: &LibraryStore) -> Vec<(MediaItemId, MediaItem)> {
    store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| {
            (
                entry.id,
                store.item(entry.id).expect("item").expect("exists"),
            )
        })
        .collect()
}

fn item_at(store: &LibraryStore, path: &str) -> MediaItem {
    all_items(store)
        .into_iter()
        .map(|(_, item)| item)
        .find(|item| item.path.as_path() == Path::new(path))
        .expect("an item at the path")
}

/// Two events, three photos, a video, two tags, and a photo outside the
/// library root.
fn sample_library() -> SyntheticShotwellLibrary {
    let mut summer = SyntheticPhoto::new(1, in_root("2024/06/15/summer.jpg"));
    summer.event_id = 10;
    summer.orientation = 6;
    summer.title = Some("Title".to_owned());
    summer.comment = Some("Comment".to_owned());
    summer.gps = Some((48.8566, 2.3522));
    summer.transformations = Some("[straighten]\nangle=1.5\n".to_owned());
    let mut winter = SyntheticPhoto::new(2, in_root("2024/01/15/winter.png"));
    winter.event_id = 10;
    winter.exposure_time = Some(JANUARY_NOON_UTC);
    winter.file_format = 2;
    let mut undated = SyntheticPhoto::new(3, in_root("scans/undated.tif"));
    undated.event_id = 11;
    undated.exposure_time = None;
    undated.file_format = 3;
    let mut clip = SyntheticVideo::new(4, in_root("2024/06/15/clip.MOV"));
    clip.event_id = 11;
    clip.clip_duration = 12.5;
    let mut elsewhere = SyntheticPhoto::new(5, "/home/user/Elsewhere/outside.jpg");
    elsewhere.event_id = 12;
    SyntheticShotwellLibrary {
        photos: vec![summer, winter, undated, elsewhere],
        videos: vec![clip],
        events: vec![
            SyntheticEvent {
                id: 10,
                name: Some("Holidays".to_owned()),
                primary_source_id: Some(photo_source_id(2)),
                primary_photo_id: -1,
            },
            SyntheticEvent {
                id: 11,
                name: None,
                primary_source_id: Some(video_source_id(4)),
                primary_photo_id: -1,
            },
            SyntheticEvent {
                id: 12,
                name: None,
                primary_source_id: Some(photo_source_id(5)),
                primary_photo_id: -1,
            },
        ],
        tags: vec![
            SyntheticTag {
                id: 1,
                name: "family".to_owned(),
                source_ids: vec![photo_source_id(1), video_source_id(4), photo_source_id(5)],
            },
            SyntheticTag {
                id: 2,
                name: "/places/Paris".to_owned(),
                // A bare photo id, as early Shotwell versions stored it.
                source_ids: vec!["2".to_owned()],
            },
        ],
    }
}

#[test]
fn an_import_maps_items_events_and_tags() {
    let scratch = Scratch::new("maps");
    let shotwell = scratch.shotwell(&sample_library());
    let mut store = LibraryStore::open_in_memory().expect("store");

    let summary = import(&shotwell, &mut store);

    assert_eq!(
        summary,
        ImportSummary {
            photos_read: 4,
            videos_read: 1,
            events_read: 3,
            tags_read: 2,
            skipped_outside_root: 1,
            events_without_items: 1,
            with_edits: 1,
            // No file exists under ROOT.
            missing: 4,
            added: ImportCounts {
                items_added: 4,
                events_added: 2,
                tags_created: 3,
                tag_links_added: 3,
                ..ImportCounts::default()
            },
            ..ImportSummary::default()
        }
    );

    // Its edits are the photo's own from then on, in Glister's form.
    let edited = store.edited_photos().expect("edited photos");
    assert_eq!(edited.len(), 1);
    assert_eq!(
        glister_edits::Edits::from_text(&edited[0].transformations).straighten_degrees,
        Some(1.5)
    );

    let summer = item_at(&store, "2024/06/15/summer.jpg");
    assert_eq!(summer.kind, MediaKind::Photo);
    assert_eq!(summer.mime_type, "image/jpeg");
    assert_eq!(summer.file_size, 3_400_000);
    let captured = summer.captured.expect("capture time");
    assert_eq!(captured.local.seconds(), JUNE_NOON_UTC + 2 * 3600);
    assert_eq!(captured.utc_offset, None);
    assert_eq!(summer.imported_at_unix, 1_718_539_200);
    assert_eq!(summer.pixel_size, PixelSize::new(4000, 3000));
    assert_eq!(summer.orientation, Orientation::Rotate90);
    assert_eq!(summer.displayed_aspect_ratio(), 0.75);
    assert_eq!(summer.title.as_deref(), Some("Title"));
    assert_eq!(summer.comment.as_deref(), Some("Comment"));
    assert_eq!(summer.facts.location, GeoPoint::new(48.8566, 2.3522));
    assert!(!summer.favourite);
    assert_eq!(summer.trashed_at_unix, None);

    let winter = item_at(&store, "2024/01/15/winter.png");
    assert_eq!(winter.mime_type, "image/png");
    assert_eq!(
        winter.captured.map(|captured| captured.local.seconds()),
        Some(JANUARY_NOON_UTC + 3600)
    );
    assert_eq!(winter.facts.location, None);

    let undated = item_at(&store, "scans/undated.tif");
    assert_eq!(undated.mime_type, "image/tiff");
    assert_eq!(undated.captured, None);

    let clip = item_at(&store, "2024/06/15/clip.MOV");
    assert_eq!(clip.kind, MediaKind::Video);
    assert_eq!(clip.mime_type, "video/quicktime");
    assert_eq!(clip.video_duration, Some(Duration::from_millis(12_500)));
    assert_eq!(clip.pixel_size, PixelSize::new(1920, 1080));

    let events = store.events().expect("events");
    assert_eq!(events.len(), 2);
    let holidays = events
        .iter()
        .find(|event| event.name.as_deref() == Some("Holidays"))
        .expect("holidays");
    assert_eq!(holidays.item_count, 2);
    assert_eq!(summer.event, Some(holidays.id));
    assert_eq!(winter.event, Some(holidays.id));
    let unnamed = events
        .iter()
        .find(|event| event.name.is_none())
        .expect("unnamed event");
    assert_eq!(unnamed.item_count, 2);
    assert_eq!(clip.event, Some(unnamed.id));
    let ids: Vec<_> = all_items(&store);
    let id_of = |path: &str| {
        ids.iter()
            .find(|(_, item)| item.path.as_path() == Path::new(path))
            .map(|(id, _)| *id)
    };
    assert_eq!(holidays.key_item, id_of("2024/01/15/winter.png"));
    assert_eq!(unnamed.key_item, id_of("2024/06/15/clip.MOV"));

    // Shotwell's path "/places/Paris" is "Paris" under "places", which
    // Shotwell did not list: it has no item of its own.
    let tags = store.tags().expect("tags");
    let counts: Vec<_> = tags
        .iter()
        .map(
            |TagSummary {
                 name,
                 parent,
                 item_count,
                 ..
             }| (name.as_str(), parent.is_some(), *item_count),
        )
        .collect();
    assert_eq!(
        counts,
        [
            ("family", false, 2),
            ("places", false, 0),
            ("Paris", true, 1)
        ]
    );
}

#[test]
fn flags_and_ratings_follow_shotwell() {
    let photo = |id: i64, flags: i64, rating: i64| {
        let mut photo = SyntheticPhoto::new(id, in_root(&format!("p{id}.jpg")));
        photo.flags = flags;
        photo.rating = rating;
        photo
    };
    let video = |id: i64, flags: i64| {
        let mut video = SyntheticVideo::new(id, in_root(&format!("v{id}.mp4")));
        video.flags = flags;
        video
    };
    let library = SyntheticShotwellLibrary {
        photos: vec![
            photo(1, flags::photo::TRASH, 0),
            photo(2, flags::photo::FLAGGED, 0),
            photo(3, flags::photo::FAVORITE, 0),
            photo(4, 0, 5),
            photo(5, flags::photo::HIDDEN, 0),
            photo(6, flags::photo::OFFLINE, flags::RATING_REJECTED),
            photo(7, 0, flags::RATING_FOUR),
            photo(8, 0, 3),
        ],
        videos: vec![
            video(1, flags::video::TRASH),
            video(2, flags::video::FLAGGED),
            video(3, flags::video::OFFLINE),
        ],
        ..SyntheticShotwellLibrary::default()
    };
    let scratch = Scratch::new("flags");
    let shotwell = scratch.shotwell(&library);
    let mut store = LibraryStore::open_in_memory().expect("store");

    let summary = import(&shotwell, &mut store);

    assert_eq!(summary.trashed, 2);
    assert_eq!(summary.favourites, 5);
    assert_eq!(summary.hidden, 2);
    assert_eq!(summary.offline, 2);
    // Trashed items leave the timeline but stay in the library.
    let visible: Vec<_> = all_items(&store)
        .into_iter()
        .map(|(_, item)| item.path.as_path().to_owned())
        .collect();
    assert_eq!(visible.len(), 9);
    assert!(!visible.contains(&PathBuf::from("p1.jpg")));
    assert!(!visible.contains(&PathBuf::from("v1.mp4")));
    // Flagged, or four stars and more.
    let favourites: Vec<_> = ["p2.jpg", "p3.jpg", "p4.jpg", "p7.jpg", "v2.mp4"]
        .iter()
        .map(|path| item_at(&store, path).favourite)
        .collect();
    assert_eq!(favourites, [true; 5]);
    assert!(!item_at(&store, "p8.jpg").favourite);
    assert!(!item_at(&store, "p5.jpg").favourite);
    // The deprecated flag and a rejected rating hide it.
    let hidden: Vec<_> = ["p5.jpg", "p6.jpg", "p2.jpg", "p7.jpg", "v2.mp4"]
        .iter()
        .map(|path| item_at(&store, path).hidden)
        .collect();
    assert_eq!(hidden, [true, true, false, false, false]);
}

#[test]
fn an_import_counts_the_files_not_on_disk_and_imports_them_all_the_same() {
    let scratch = Scratch::new("missing");
    let root = scratch.0.join("Pictures");
    std::fs::create_dir_all(root.join("2024")).expect("folders");
    let path = |name: &str| root.join(name).to_string_lossy().into_owned();
    std::fs::write(root.join("2024/here.jpg"), b"photo").expect("a file");
    std::fs::write(root.join("clip.mp4"), b"video").expect("a file");
    let library = SyntheticShotwellLibrary {
        photos: vec![
            SyntheticPhoto::new(1, path("2024/here.jpg")),
            SyntheticPhoto::new(2, path("2024/gone.jpg")),
            // Its whole folder is gone.
            SyntheticPhoto::new(3, path("2023/gone.jpg")),
        ],
        videos: vec![
            SyntheticVideo::new(1, path("clip.mp4")),
            SyntheticVideo::new(2, path("gone.mp4")),
        ],
        ..SyntheticShotwellLibrary::default()
    };
    let shotwell = scratch.shotwell(&library);
    let mut store = LibraryStore::open_in_memory().expect("store");

    let summary = import_shotwell(
        &shotwell,
        &mut store,
        &ImportOptions {
            library_root: root.clone(),
            ..options()
        },
    )
    .expect("import");

    assert_eq!(summary.missing, 3);
    assert_eq!(summary.offline, 0, "Shotwell did not know");
    assert_eq!(summary.added.items_added, 5);
    assert_eq!(all_items(&store).len(), 5);
}

#[test]
fn a_second_import_adds_what_is_new_and_changes_nothing_else() {
    let scratch = Scratch::new("rerun");
    let mut library = sample_library();
    let shotwell = scratch.shotwell(&library);
    let mut store = LibraryStore::open_in_memory().expect("store");
    import(&shotwell, &mut store);
    let first = all_items(&store);

    // Changed in Shotwell since, and one photo more, in an event and
    // with a tag the library has.
    library.photos[0].flags = flags::photo::FLAGGED;
    library.photos[1].title = Some("New title".to_owned());
    let mut new = SyntheticPhoto::new(9, in_root("2024/06/15/new.jpg"));
    new.event_id = library.photos[0].event_id;
    library.photos.push(new);
    library.tags[1].source_ids.push("9".to_owned());
    std::fs::remove_file(&shotwell).expect("remove");
    let shotwell = scratch.shotwell(&library);
    let summary = import(&shotwell, &mut store);

    assert_eq!(
        summary.added,
        ImportCounts {
            items_added: 1,
            items_already_there: 4,
            events_added: 1,
            tag_links_added: 1,
            ..ImportCounts::default()
        }
    );
    // What the library held is as it was.
    let now = all_items(&store);
    assert_eq!(now.len(), first.len() + 1);
    for held in &first {
        assert!(now.contains(held));
    }
    assert!(!item_at(&store, "2024/06/15/summer.jpg").favourite);
    item_at(&store, "2024/06/15/new.jpg");
}

#[test]
fn each_item_keeps_shotwells_import_or_else_its_own_import_time() {
    let scratch = Scratch::new("imports");
    let mut library = SyntheticShotwellLibrary::default();
    for (id, import_id) in [
        (1, 1_600_000_000),
        (2, 1_600_000_000),
        (3, 1_700_000_000),
        (4, 0),
    ] {
        library.photos.push(SyntheticPhoto {
            import_id,
            time_created: 1_700_000_000 + id,
            ..SyntheticPhoto::new(id, in_root(&format!("{id}.jpg")))
        });
    }
    library.videos.push(SyntheticVideo {
        import_id: 1_700_000_000,
        ..SyntheticVideo::new(1, in_root("clip.mp4"))
    });
    let mut store = LibraryStore::open_in_memory().expect("store");

    import(&scratch.shotwell(&library), &mut store);

    let batch = |path: &str| item_at(&store, path).import_batch;
    assert_eq!(
        [
            batch("1.jpg"),
            batch("2.jpg"),
            batch("3.jpg"),
            batch("clip.mp4")
        ],
        [1_600_000_000, 1_600_000_000, 1_700_000_000, 1_700_000_000]
    );
    // No import id (Shotwell's 0): its own import time.
    assert_eq!(batch("4.jpg"), 1_700_000_004);
}

#[test]
fn the_shotwell_database_is_never_written() {
    // `?`, `#` and `%` in the folder name exercise the URI escaping.
    let scratch = Scratch::new("read only ?#%");
    let shotwell = scratch.shotwell(&sample_library());
    let before = std::fs::read(&shotwell).expect("read");
    let modified = std::fs::metadata(&shotwell)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    let mut store = LibraryStore::open_in_memory().expect("store");

    import(&shotwell, &mut store);
    import(&shotwell, &mut store);

    assert_eq!(std::fs::read(&shotwell).expect("read again"), before);
    assert_eq!(
        std::fs::metadata(&shotwell)
            .and_then(|metadata| metadata.modified())
            .expect("mtime again"),
        modified
    );
    let mut names: Vec<_> = std::fs::read_dir(&scratch.0)
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["photo.db"]);
}

#[test]
fn a_missing_or_foreign_database_is_reported() {
    let scratch = Scratch::new("foreign");
    let mut store = LibraryStore::open_in_memory().expect("store");

    let missing = import_shotwell(&scratch.0.join("absent.db"), &mut store, &options());
    assert!(matches!(missing, Err(ImportError::Shotwell(_))));
    assert!(!scratch.0.join("absent.db").exists());

    let foreign = scratch.0.join("foreign.db");
    rusqlite::Connection::open(&foreign)
        .and_then(|connection| connection.execute_batch("CREATE TABLE other (id INTEGER);"))
        .expect("foreign database");
    let result = import_shotwell(&foreign, &mut store, &options());
    assert!(matches!(result, Err(ImportError::Shotwell(_))));

    let relative = ImportOptions {
        library_root: PathBuf::from("Pictures"),
        ..options()
    };
    assert_eq!(
        import_shotwell(&foreign, &mut store, &relative),
        Err(ImportError::LibraryRootNotAbsolute(PathBuf::from(
            "Pictures"
        )))
    );
}

#[test]
fn an_externally_edited_photo_keeps_its_original_and_the_edit_path() {
    let mut edited = SyntheticPhoto::new(1, in_root("a.jpg"));
    edited.editable = Some(in_root("a_modified.jpg"));
    let library = SyntheticShotwellLibrary {
        photos: vec![edited, SyntheticPhoto::new(2, in_root("b.jpg"))],
        ..SyntheticShotwellLibrary::default()
    };
    let scratch = Scratch::new("editable");
    let shotwell = scratch.shotwell(&library);

    let read = source::read(&shotwell).expect("read");

    let paths: Vec<_> = read
        .items
        .iter()
        .map(|item| (item.filename.clone(), item.editable_path.clone()))
        .collect();
    assert_eq!(
        paths,
        [
            (
                PathBuf::from(in_root("a.jpg")),
                Some(PathBuf::from(in_root("a_modified.jpg")))
            ),
            (PathBuf::from(in_root("b.jpg")), None),
        ]
    );
    let mut store = LibraryStore::open_in_memory().expect("store");
    let summary = import(&shotwell, &mut store);
    assert_eq!(summary.added.items_added, 2);
    item_at(&store, "a.jpg");
}

#[test]
fn a_library_never_edited_externally_has_no_backing_photo_table() {
    let library = SyntheticShotwellLibrary {
        photos: vec![SyntheticPhoto::new(1, in_root("a.jpg"))],
        ..SyntheticShotwellLibrary::default()
    };
    let scratch = Scratch::new("no-backing");
    let shotwell = scratch.shotwell(&library);
    rusqlite::Connection::open(&shotwell)
        .expect("open")
        .execute_batch("DROP TABLE BackingPhotoTable")
        .expect("drop");

    let read = source::read(&shotwell).expect("read");

    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].editable_path, None);
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(import(&shotwell, &mut store).added.items_added, 1);
}

#[test]
fn a_legacy_event_key_is_a_photo_id() {
    let mut photo = SyntheticPhoto::new(7, in_root("a.jpg"));
    photo.event_id = 1;
    let library = SyntheticShotwellLibrary {
        photos: vec![photo],
        events: vec![SyntheticEvent {
            id: 1,
            name: None,
            primary_source_id: None,
            primary_photo_id: 7,
        }],
        ..SyntheticShotwellLibrary::default()
    };
    let scratch = Scratch::new("legacy-key");
    let shotwell = scratch.shotwell(&library);
    let mut store = LibraryStore::open_in_memory().expect("store");

    import(&shotwell, &mut store);

    let id = store.timeline().expect("timeline")[0].id;
    assert_eq!(store.events().expect("events")[0].key_item, Some(id));
}

#[test]
fn shotwells_place_at_zero_zero_is_no_place() {
    let mut nowhere = SyntheticPhoto::new(1, in_root("a.jpg"));
    nowhere.gps = Some((0.0, 0.0));
    let mut placed = SyntheticPhoto::new(2, in_root("b.jpg"));
    placed.gps = Some((0.0, 2.35));
    let scratch = Scratch::new("zero-zero");
    let shotwell = scratch.shotwell(&SyntheticShotwellLibrary {
        photos: vec![nowhere, placed],
        ..SyntheticShotwellLibrary::default()
    });
    let mut store = LibraryStore::open_in_memory().expect("store");

    import(&shotwell, &mut store);

    assert_eq!(item_at(&store, "a.jpg").facts.location, None);
    assert_eq!(
        item_at(&store, "b.jpg").facts.location,
        GeoPoint::new(0.0, 2.35)
    );
}

#[test]
fn a_survey_counts_what_an_import_reads_and_finds_the_common_folder() {
    let scratch = Scratch::new("survey");
    let shotwell = scratch.shotwell(&sample_library());

    let survey = survey_shotwell(&shotwell).expect("survey");

    assert_eq!(
        (survey.photos, survey.videos, survey.events, survey.tags),
        (4, 1, 3, 2)
    );
    // One photo lies outside the library root.
    assert_eq!(
        survey.common_folder.as_deref(),
        Some(Path::new("/home/user"))
    );

    let in_root = SyntheticShotwellLibrary {
        photos: vec![
            SyntheticPhoto::new(1, in_root("2024/06/a.jpg")),
            SyntheticPhoto::new(2, in_root("2024/07/b.jpg")),
        ],
        ..SyntheticShotwellLibrary::default()
    };
    let survey = survey_shotwell(&Scratch::new("survey-root").shotwell(&in_root)).expect("survey");
    assert_eq!(
        survey.common_folder.as_deref(),
        Some(Path::new(ROOT).join("2024").as_path())
    );
    assert_eq!(
        survey_shotwell(
            &Scratch::new("survey-empty").shotwell(&SyntheticShotwellLibrary::default())
        )
        .expect("survey")
        .common_folder,
        None
    );
}

#[test]
fn nothing_appears_beside_a_shotwell_database_in_wal_mode() {
    let scratch = Scratch::new("wal");
    let shotwell = scratch.shotwell(&sample_library());
    let events = survey_shotwell(&shotwell).expect("survey").events;
    let folder = |path: &Path| -> Vec<(std::ffi::OsString, u64)> {
        let mut entries: Vec<_> = std::fs::read_dir(path.parent().expect("folder"))
            .expect("list")
            .map(|entry| {
                let entry = entry.expect("entry");
                (entry.file_name(), entry.metadata().expect("metadata").len())
            })
            .collect();
        entries.sort();
        entries
    };
    let mut store = LibraryStore::open_in_memory().expect("store");

    // As Shotwell left it: in WAL mode, its log checkpointed and removed.
    let writer = rusqlite::Connection::open(&shotwell).expect("open");
    writer
        .execute_batch("PRAGMA journal_mode = WAL;")
        .expect("WAL");
    drop(writer);
    let alone = folder(&shotwell);
    assert_eq!(alone.len(), 1);
    assert_eq!(survey_shotwell(&shotwell).expect("survey").events, events);
    import(&shotwell, &mut store);
    assert_eq!(folder(&shotwell), alone);

    // As a running Shotwell holds it: a commit still in the log.
    let writer = rusqlite::Connection::open(&shotwell).expect("open");
    writer
        .execute_batch(
            "PRAGMA wal_autocheckpoint = 0;
             INSERT INTO EventTable (id, name, primary_photo_id, time_created) \
                 VALUES (99, 'In the log', -1, 0);",
        )
        .expect("commit to the log");
    let running = folder(&shotwell);
    assert_eq!(running.len(), 3);
    assert_eq!(
        survey_shotwell(&shotwell).expect("survey").events,
        events + 1
    );
    import(&shotwell, &mut store);
    assert_eq!(folder(&shotwell), running);
    drop(writer);
}
