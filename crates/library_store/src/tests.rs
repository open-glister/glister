// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use glister_domain::{
    Album, AlbumId, CaptureFacts, CaptureModes, CaptureTime, Event, EventId, GeoPoint,
    LocalDateTime, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize, RelativePath, Tag,
    UtcOffset,
};

use jiff::tz::TimeZone;
use rusqlite::params;

use super::*;

/// 2026-11-28 00:00:00 on the wall clock.
const NOV_28_2026: i64 = 1_795_824_000;
const DAY: i64 = 24 * 3600;

fn photo(path: &str, captured_local: Option<i64>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 3_400_000,
        mime_type: "image/jpeg".to_owned(),
        captured: captured_local.map(|seconds| CaptureTime {
            local: LocalDateTime::from_seconds(seconds),
            utc_offset: None,
        }),
        imported_at_unix: NOV_28_2026 + 10 * DAY,
        import_batch: NOV_28_2026 + 10 * DAY,
        pixel_size: PixelSize::new(4000, 3000),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

fn video(path: &str, captured_local: i64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Video,
        mime_type: "video/mp4".to_owned(),
        pixel_size: PixelSize::new(1920, 1080),
        video_duration: Some(Duration::from_millis(12_345)),
        ..photo(path, Some(captured_local))
    }
}

fn store_with(items: &[MediaItem]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let ids = store.insert_items(items).expect("insert");
    (store, ids)
}

#[test]
fn a_new_library_is_empty_and_current() {
    let store = LibraryStore::open_in_memory().expect("store");

    assert_eq!(
        store.schema_version(),
        Ok(migrations::CURRENT_SCHEMA_VERSION)
    );
    assert_eq!(store.timeline(), Ok(Vec::new()));
    assert_eq!(store.month_counts(), Ok(Vec::new()));
    assert_eq!(store.events(), Ok(Vec::new()));
    assert_eq!(store.tags(), Ok(Vec::new()));
}

#[test]
fn the_viewer_fill_is_on_until_turned_off() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.viewer_blurred_fill(), Ok(true));
    store.set_viewer_blurred_fill(false).expect("stored");
    assert_eq!(store.viewer_blurred_fill(), Ok(false));
}

#[test]
fn tags_stay_out_of_exports_until_turned_on() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.export_tags(), Ok(false));
    store.set_export_tags(true).expect("stored");
    assert_eq!(store.export_tags(), Ok(true));
}

#[test]
fn shared_copies_leave_without_location_until_turned_off() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.remove_location(), Ok(true));
    store.set_remove_location(false).expect("stored");
    assert_eq!(store.remove_location(), Ok(false));
}

#[test]
fn exports_keep_their_metadata_until_told_to_remove_it_all() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.remove_all_metadata(), Ok(false));
    store.set_remove_all_metadata(true).expect("stored");
    assert_eq!(store.remove_all_metadata(), Ok(true));
}

#[test]
fn videos_play_on_hover_until_turned_off() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.play_videos_on_hover(), Ok(true));
    store.set_play_videos_on_hover(false).expect("stored");
    assert_eq!(store.play_videos_on_hover(), Ok(false));

    assert_eq!(
        store.background_usage(),
        Ok(glister_domain::BackgroundUsage::Balanced)
    );
    store
        .set_background_usage(glister_domain::BackgroundUsage::Aggressive)
        .expect("stored");
    assert_eq!(
        store.background_usage(),
        Ok(glister_domain::BackgroundUsage::Aggressive)
    );
}

#[test]
fn a_persons_page_opens_on_the_view_last_chosen() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.person_page_faces(), Ok(false));
    store.set_person_page_faces(true).expect("stored");
    assert_eq!(store.person_page_faces(), Ok(true));
}

#[test]
fn a_library_file_uses_wal_and_reopens() {
    let folder = std::env::temp_dir().join(format!("glister-store-{}", std::process::id()));
    let path = folder.join("nested").join("library.sqlite");
    let id = {
        let mut store = LibraryStore::open(&path).expect("create");
        let mode: String = store
            .connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(mode, "wal");
        let foreign_keys: bool = store
            .connection
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("foreign keys");
        assert!(foreign_keys);
        store.insert_items(&[photo("a.jpg", None)]).expect("insert")[0]
    };

    let reopened = LibraryStore::open(&path).expect("reopen");

    assert_eq!(
        reopened.schema_version(),
        Ok(migrations::CURRENT_SCHEMA_VERSION)
    );
    assert!(reopened.item(id).expect("read").is_some());
    drop(reopened);
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[test]
fn changes_made_durable_are_in_the_database_file_unless_an_older_reader_holds_them() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("library.sqlite");
    let mut store = LibraryStore::open(&path).expect("create");
    store
        .set_busy_timeout(Duration::from_millis(20))
        .expect("timeout");
    // The database file alone, without its log, opened as a library.
    let file_alone = || {
        let copy = folder.path().join("copy.sqlite");
        std::fs::copy(&path, &copy).expect("copy");
        LibraryStore::open(&copy).expect("open the copy")
    };
    let reader = rusqlite::Connection::open(&path).expect("reader");
    reader.execute_batch("BEGIN").expect("begin");
    let _: i64 = reader
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .expect("read");
    let id = store.insert_items(&[photo("a.jpg", None)]).expect("insert")[0];

    assert!(store.make_durable().is_err());

    reader.execute_batch("COMMIT").expect("commit");
    store.make_durable().expect("durable");
    assert!(file_alone().item(id).expect("read").is_some());
}

#[test]
fn an_item_round_trips_every_field() {
    let item = MediaItem {
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(NOV_28_2026 + 14 * 3600 + 15 * 60),
            utc_offset: UtcOffset::from_seconds(3600),
        }),
        import_batch: NOV_28_2026 + 9 * DAY,
        orientation: Orientation::Rotate270,
        favourite: true,
        trashed_at_unix: Some(NOV_28_2026 + 20 * DAY),
        title: Some("Title".to_owned()),
        comment: Some("Comment".to_owned()),
        facts: CaptureFacts {
            camera_make: Some("Google".to_owned()),
            camera_model: Some("Pixel 9 Pro".to_owned()),
            lens: Some("Main".to_owned()),
            f_number: Some(1.68),
            exposure_time_seconds: Some(1.0 / 640.0),
            iso: Some(50),
            focal_length_mm: Some(6.9),
            focal_length_35mm: Some(24),
            location: GeoPoint::new(48.8566, 2.3522),
            modes: CaptureModes::ULTRA_HDR.union(CaptureModes::MOTION_PHOTO),
        },
        ..photo("2026/11/28/PXL_20261128_141522.jpg", None)
    };
    let mut store = LibraryStore::open_in_memory().expect("store");
    let event = store
        .insert_event(&Event {
            name: Some("Trip".to_owned()),
            key_item: None,
        })
        .expect("event");
    let item = MediaItem {
        event: Some(event),
        ..item
    };

    let id = store
        .insert_items(std::slice::from_ref(&item))
        .expect("insert")[0];

    assert_eq!(store.item(id), Ok(Some(item)));
    assert_eq!(
        store.item(MediaItemId::new(id.get() + 1).expect("id")),
        Ok(None)
    );
}

#[test]
fn a_set_of_items_reads_in_one_call() {
    let first = photo("a.jpg", Some(NOV_28_2026));
    let second = video("b.mp4", NOV_28_2026 + DAY);
    let (mut store, ids) = store_with(&[first.clone(), second.clone(), photo("c.jpg", None)]);
    store.move_to_trash(&[ids[1]], NOV_28_2026).expect("trash");
    let gone = MediaItemId::new(ids[2].get() + 1).expect("id");

    let mut read = store.items(&[ids[0], ids[1], gone]).expect("items");
    read.sort_by_key(|(id, _)| *id);

    let trashed = MediaItem {
        trashed_at_unix: Some(NOV_28_2026),
        ..second
    };
    assert_eq!(read, [(ids[0], first), (ids[1], trashed)]);
    assert_eq!(store.items(&[]), Ok(Vec::new()));
}

#[test]
fn a_failed_batch_inserts_nothing() {
    let mut store = LibraryStore::open_in_memory().expect("store");

    let result = store.insert_items(&[photo("same.jpg", None), photo("same.jpg", None)]);

    assert!(matches!(result, Err(StoreError::Database(_))));
    assert_eq!(store.timeline(), Ok(Vec::new()));
}

#[test]
fn the_timeline_is_newest_first_and_skips_the_trash() {
    let mut rotated = photo("rotated.jpg", Some(NOV_28_2026 + 3 * DAY));
    rotated.orientation = Orientation::Rotate90;
    rotated.favourite = true;
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026 + 5 * DAY));
    trashed.trashed_at_unix = Some(NOV_28_2026 + 6 * DAY);
    let mut unknown_size = photo("unknown-size.png", Some(NOV_28_2026 - DAY));
    unknown_size.pixel_size = None;
    // No capture time: placed at its import time, 10 days after the 28th.
    let undated = photo("undated.jpg", None);
    let items = [
        photo("first-of-two.jpg", Some(NOV_28_2026)),
        photo("second-of-two.jpg", Some(NOV_28_2026)),
        rotated,
        trashed,
        video("clip.mp4", NOV_28_2026 + DAY),
        unknown_size,
        undated,
    ];
    let (store, ids) = store_with(&items);

    let timeline = store.timeline().expect("timeline");

    let order: Vec<_> = timeline.iter().map(|entry| entry.id).collect();
    // Items of the same second: the later id first.
    assert_eq!(order, [ids[6], ids[2], ids[4], ids[1], ids[0], ids[5]]);
    let rotated = &timeline[1];
    assert_eq!(rotated.aspect_ratio, 3000.0 / 4000.0);
    assert!(rotated.favourite);
    assert_eq!(rotated.kind, MediaKind::Photo);
    let clip = &timeline[2];
    assert_eq!(clip.kind, MediaKind::Video);
    assert_eq!(clip.video_duration, Some(Duration::from_millis(12_345)));
    assert_eq!(clip.aspect_ratio, 1920.0 / 1080.0);
    assert_eq!(timeline[5].aspect_ratio, 1.0);
    assert_eq!(timeline[0].time.seconds(), NOV_28_2026 + 10 * DAY);
}

#[test]
fn one_timeline_entry_reads_as_the_timeline_lists_it() {
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026));
    trashed.trashed_at_unix = Some(NOV_28_2026 + DAY);
    let (store, ids) = store_with(&[video("clip.mp4", NOV_28_2026), trashed]);
    let timeline = store.timeline().expect("timeline");
    assert_eq!(store.timeline_entry(ids[0]), Ok(Some(timeline[0].clone())));
    assert_eq!(store.timeline_entry(ids[1]), Ok(None), "in the Trash");
}

#[test]
fn a_library_with_only_trashed_items_is_not_empty() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.is_empty(), Ok(true));
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026));
    trashed.trashed_at_unix = Some(NOV_28_2026 + DAY);
    store.insert_items(&[trashed]).expect("insert");

    assert_eq!(store.timeline(), Ok(Vec::new()));
    assert_eq!(store.is_empty(), Ok(false));
}

#[test]
fn the_timeline_walks_its_index_without_sorting() {
    let store = LibraryStore::open_in_memory().expect("store");
    let sql = format!("EXPLAIN QUERY PLAN {}", items::TIMELINE_SQL);
    let mut statement = store.connection.prepare(&sql).expect("prepare");
    let plan: Vec<String> = statement
        .query_map([], |row| row.get(3))
        .expect("plan")
        .collect::<rusqlite::Result<_>>()
        .expect("plan rows");

    assert!(
        plan.iter()
            .any(|step| step.contains("media_items_timeline")),
        "{plan:?}"
    );
    assert!(
        !plan.iter().any(|step| step.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn months_count_photos_and_videos_newest_first() {
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026));
    trashed.trashed_at_unix = Some(NOV_28_2026);
    let items = [
        photo("nov-a.jpg", Some(NOV_28_2026)),
        // 23:59:59 on 30 November stays in November.
        photo("nov-b.jpg", Some(NOV_28_2026 + 3 * DAY - 1)),
        video("nov.mp4", NOV_28_2026 + DAY),
        trashed,
        // Undated, imported 8 December.
        photo("undated.jpg", None),
        photo("2020.jpg", Some(1_580_000_000)),
    ];
    let (store, _) = store_with(&items);

    assert_eq!(
        store.month_counts(),
        Ok(vec![
            MonthCount {
                year: 2026,
                month: 12,
                photos: 1,
                videos: 0,
            },
            MonthCount {
                year: 2026,
                month: 11,
                photos: 2,
                videos: 1,
            },
            MonthCount {
                year: 2020,
                month: 1,
                photos: 1,
                videos: 0,
            },
        ])
    );
}

#[test]
fn events_list_what_the_timeline_shows_newest_first() {
    let year = 365 * DAY;
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026 - year - 31 * DAY));
    trashed.trashed_at_unix = Some(NOV_28_2026);
    let mut hidden = photo("hidden.jpg", Some(NOV_28_2026 - 2 * year - DAY));
    hidden.hidden = true;
    let items = [
        // Last year's event: its key is in the Trash.
        trashed,
        photo("old-a.jpg", Some(NOV_28_2026 - year - 30 * DAY)),
        video("old-b.mp4", NOV_28_2026 - year - 29 * DAY),
        // This year's, named, with its key shown.
        photo("new-a.jpg", Some(NOV_28_2026)),
        photo("new-b.jpg", Some(NOV_28_2026 + 60)),
        // Two years back: its earliest is hidden, and it has no key.
        hidden,
        photo("older.jpg", Some(NOV_28_2026 - 2 * year)),
        // Only hidden or trashed items: not listed.
        MediaItem {
            hidden: true,
            ..photo("gone.jpg", Some(NOV_28_2026 + DAY))
        },
        photo("loose.jpg", Some(NOV_28_2026)),
    ];
    let (mut store, ids) = store_with(&items);
    let mut event = |name: Option<&str>, key: Option<usize>, members: std::ops::Range<usize>| {
        let event = store
            .insert_event(&Event {
                name: name.map(str::to_owned),
                key_item: key.map(|index| ids[index]),
            })
            .expect("event");
        store
            .set_items_event(Some(event), &ids[members])
            .expect("fill");
        event
    };
    let old = event(None, Some(0), 0..3);
    let new = event(Some("Named"), Some(4), 3..5);
    let older = event(None, None, 5..7);
    let gone = event(Some("Gone"), Some(7), 7..8);
    event(None, None, 0..0);

    let events = store.events().expect("events");

    assert_eq!(
        events,
        [
            EventSummary {
                id: new,
                name: Some("Named".to_owned()),
                key_item: Some(ids[4]),
                cover: ids[4],
                item_count: 2,
                videos: 0,
                first: LocalDateTime::from_seconds(NOV_28_2026),
            },
            EventSummary {
                id: old,
                name: None,
                key_item: Some(ids[0]),
                cover: ids[1],
                item_count: 2,
                videos: 1,
                first: LocalDateTime::from_seconds(NOV_28_2026 - year - 30 * DAY),
            },
            EventSummary {
                id: older,
                name: None,
                key_item: None,
                cover: ids[6],
                item_count: 1,
                videos: 0,
                first: LocalDateTime::from_seconds(NOV_28_2026 - 2 * year),
            },
        ]
    );
    // The year each is listed under comes from its first item.
    let years: Vec<i16> = events
        .iter()
        .map(|event| {
            let time = jiff::Timestamp::from_second(event.first.seconds()).expect("a time");
            jiff::tz::Offset::UTC.to_datetime(time).date().year()
        })
        .collect();
    assert_eq!(years, [2026, 2025, 2024]);
    assert_eq!(store.event_items(old), Ok(vec![ids[2], ids[1]]));
    assert_eq!(store.event_items(older), Ok(vec![ids[6]]));
    assert_eq!(store.event_items(gone), Ok(Vec::new()));
    assert_eq!(
        store.item(ids[1]).expect("item").map(|item| item.event),
        Some(Some(old))
    );
}

#[test]
fn an_event_is_renamed_and_given_another_cover() {
    let items = [
        photo("a.jpg", Some(NOV_28_2026)),
        photo("b.jpg", Some(NOV_28_2026 + 60)),
    ];
    let (mut store, ids) = store_with(&items);
    let event = store
        .insert_event(&Event {
            name: None,
            key_item: None,
        })
        .expect("event");
    store.set_items_event(Some(event), &ids).expect("fill");
    let summary = |store: &LibraryStore| store.events().expect("events")[0].clone();
    assert_eq!(summary(&store).cover, ids[0]);

    store.rename_event(event, Some("Picnic")).expect("rename");
    store.set_event_key(event, Some(ids[1])).expect("key");
    assert_eq!(summary(&store).name.as_deref(), Some("Picnic"));
    assert_eq!(summary(&store).cover, ids[1]);

    // Undone, as the interface undoes it.
    store.rename_event(event, None).expect("unname");
    store.set_event_key(event, None).expect("no key");
    assert_eq!(summary(&store).name, None);
    assert_eq!(summary(&store).cover, ids[0]);

    let unknown = EventId::new(event.get() + 1).expect("an id");
    assert_eq!(
        store.rename_event(unknown, Some("Lost")),
        Err(StoreError::UnknownEvent(unknown))
    );
    assert_eq!(
        store.set_event_key(unknown, None),
        Err(StoreError::UnknownEvent(unknown))
    );
}

#[test]
fn moving_an_event_key_item_out_hands_the_key_on() {
    let items = [
        photo("a.jpg", Some(NOV_28_2026)),
        photo("b.jpg", Some(NOV_28_2026 + 60)),
        photo("c.jpg", Some(NOV_28_2026 + 120)),
    ];
    let (mut store, ids) = store_with(&items);
    let first = store
        .insert_event(&Event {
            name: None,
            key_item: Some(ids[0]),
        })
        .expect("first event");
    let second = store
        .insert_event(&Event {
            name: None,
            key_item: Some(ids[2]),
        })
        .expect("second event");
    store
        .set_items_event(Some(first), &ids[0..2])
        .expect("fill first");
    store
        .set_items_event(Some(second), &ids[2..3])
        .expect("fill second");
    let key_of = |store: &LibraryStore, event: EventId| {
        store
            .events()
            .expect("events")
            .into_iter()
            .find(|summary| summary.id == event)
            .and_then(|summary| summary.key_item)
    };

    store
        .set_items_event(Some(second), &ids[0..1])
        .expect("move key");
    assert_eq!(key_of(&store, first), Some(ids[1]));
    assert_eq!(key_of(&store, second), Some(ids[2]));

    store.set_items_event(None, &ids[1..3]).expect("empty both");
    assert_eq!(key_of(&store, first), None);
    assert_eq!(key_of(&store, second), Some(ids[0]));
}

fn shotwell_photo(id: i64, path: &str) -> ShotwellItem {
    ShotwellItem {
        source: ShotwellSourceId {
            kind: MediaKind::Photo,
            id,
        },
        item: photo(path, Some(NOV_28_2026)),
        exposure_time: Some(NOV_28_2026),
        shotwell_event: Some(1),
        shotwell_path: format!("/shotwell/{path}").into(),
        flags: 0,
        rating: 0,
        transformations: None,
        editable_path: None,
    }
}

pub(crate) fn shotwell_batch() -> ShotwellBatch {
    let mut edited = shotwell_photo(2, "b.jpg");
    edited.transformations = Some("[adjustments]\nexposure=0.5\n".to_owned());
    ShotwellBatch {
        items: vec![shotwell_photo(1, "a.jpg"), edited],
        events: vec![ShotwellEvent {
            id: 1,
            name: None,
            key: Some(ShotwellSourceId {
                kind: MediaKind::Photo,
                id: 2,
            }),
        }],
        tags: vec![ShotwellTag {
            name: "tag".to_owned(),
            members: vec![ShotwellSourceId {
                kind: MediaKind::Photo,
                id: 1,
            }],
        }],
    }
}

#[test]
fn shotwell_tag_paths_become_a_tree_and_a_removed_tag_stays_off() {
    let mut batch = shotwell_batch();
    let member = |id| ShotwellSourceId {
        kind: MediaKind::Photo,
        id,
    };
    batch.tags = vec![
        ShotwellTag {
            name: "/Places/Paris".to_owned(),
            members: vec![member(1), member(2)],
        },
        ShotwellTag {
            name: "/Places".to_owned(),
            members: vec![member(1)],
        },
        // A tag without a name is left out, the import going on.
        ShotwellTag {
            name: String::new(),
            members: vec![member(1)],
        },
    ];
    let mut store = LibraryStore::open_in_memory().expect("store");
    let counts = store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    assert_eq!((counts.tags_created, counts.tag_links_added), (2, 3));
    let tags = store.tags().expect("tags");
    let names: Vec<(&str, bool, u32)> = tags
        .iter()
        .map(|tag| (tag.name.as_str(), tag.parent.is_some(), tag.item_count))
        .collect();
    assert_eq!(names, [("Places", false, 1), ("Paris", true, 2)]);
    assert_eq!(tags[1].parent, Some(tags[0].id));

    // Taken off in Glister: a new import leaves it off, but adds what is
    // new in Shotwell.
    let paris = tags[1].id;
    let items = store.tag_items(paris).expect("items");
    store.remove_tag(paris, &items[..1]).expect("remove");
    batch.tags[1].members.push(member(2));
    let counts = store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");
    assert_eq!((counts.tags_created, counts.tag_links_added), (0, 1));
    let counts: Vec<u32> = store
        .tags()
        .expect("tags")
        .iter()
        .map(|tag| tag.item_count)
        .collect();
    assert_eq!(counts, [2, 1]);
}

#[test]
fn a_tag_renamed_in_glister_is_still_the_one_a_new_shotwell_import_finds() {
    let mut batch = shotwell_batch();
    let member = |id| ShotwellSourceId {
        kind: MediaKind::Photo,
        id,
    };
    batch.tags = vec![
        ShotwellTag {
            name: "/Trips".to_owned(),
            members: vec![member(1), member(2)],
        },
        ShotwellTag {
            name: "/Trips/Day".to_owned(),
            members: vec![member(1), member(2)],
        },
    ];
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let tags = store.tags().expect("tags");
    let (trips, day) = (tags[0].id, tags[1].id);
    store.rename_tag(trips, "Travel").expect("rename");
    let items = store.tag_items(day).expect("items");
    store.remove_tag(day, &items[..1]).expect("remove");
    let before = store.tags().expect("tags");

    // The same Shotwell library again: nothing changes.
    let counts = store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");

    assert_eq!((counts.tags_created, counts.tag_links_added), (0, 0));
    assert_eq!(store.tags().expect("tags"), before);
    assert_eq!(store.keywords_due().map(|due| due.len()), Ok(2));

    // A tag new under it in Shotwell goes under the renamed one.
    batch.tags.push(ShotwellTag {
        name: "/Trips/Night".to_owned(),
        members: vec![member(1)],
    });
    let counts = store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge a new tag");
    assert_eq!((counts.tags_created, counts.tag_links_added), (1, 1));
    let names: Vec<(String, Option<glister_domain::TagId>)> = store
        .tags()
        .expect("tags")
        .into_iter()
        .map(|tag| (tag.name, tag.parent))
        .collect();
    assert_eq!(
        names,
        [
            ("Travel".to_owned(), None),
            ("Day".to_owned(), Some(trips)),
            ("Night".to_owned(), Some(trips)),
        ]
    );
}

#[test]
fn merging_shotwell_again_updates_instead_of_duplicating() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let first = store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("first merge");
    assert_eq!(
        first,
        ShotwellMergeCounts {
            items_inserted: 2,
            events_inserted: 1,
            tags_created: 1,
            tag_links_added: 1,
            ..ShotwellMergeCounts::default()
        }
    );
    let mut renamed = shotwell_batch();
    renamed.items[0].item.favourite = true;
    renamed.events[0].name = Some("Renamed".to_owned());

    let second = store
        .merge_shotwell(&renamed, Path::new("/shotwell"))
        .expect("second merge");

    assert_eq!(
        second,
        ShotwellMergeCounts {
            items_updated: 2,
            events_updated: 1,
            ..ShotwellMergeCounts::default()
        }
    );
    let timeline = store.timeline().expect("timeline");
    assert_eq!(timeline.len(), 2);
    let events = store.events().expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name.as_deref(), Some("Renamed"));
    assert_eq!(events[0].item_count, 2);
    assert_eq!(events[0].key_item, Some(timeline[0].id));
    assert_eq!(store.tags().expect("tags")[0].item_count, 1);
    assert_eq!(timeline.iter().filter(|entry| entry.favourite).count(), 1);
    let transformations: String = store
        .connection
        .query_row(
            "SELECT transformations FROM shotwell_items WHERE shotwell_id = 2",
            [],
            |row| row.get(0),
        )
        .expect("transformations");
    assert_eq!(transformations, "[adjustments]\nexposure=0.5\n");
}

#[test]
fn a_merge_keeps_the_trash_date_and_what_glister_deleted() {
    let mut batch = shotwell_batch();
    batch.items[0].item.trashed_at_unix = Some(1_000);
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("first merge");
    let deleted = store.timeline().expect("timeline")[0].id;
    store
        .connection
        .execute("DELETE FROM media_items WHERE id = ?1", [deleted.get()])
        .expect("delete");
    store
        .connection
        .execute("DELETE FROM events", [])
        .expect("delete events");
    batch.items[0].item.trashed_at_unix = Some(2_000);

    let counts = store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("second merge");

    assert_eq!(counts.items_updated, 1);
    assert_eq!(counts.items_deleted_in_glister, 1);
    assert_eq!(counts.events_deleted_in_glister, 1);
    assert_eq!(store.timeline().expect("timeline").len(), 0);
    let trashed_at: i64 = store
        .connection
        .query_row(
            "SELECT trashed_at_unix FROM media_items WHERE trashed_at_unix IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("trashed item");
    assert_eq!(trashed_at, 1_000);
}

#[test]
fn a_reused_shotwell_id_is_a_new_item() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("first merge");
    let old = store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| store.item(entry.id).expect("item").expect("exists"))
        .find(|item| item.path.as_path() == std::path::Path::new("a.jpg"))
        .expect("a.jpg");
    // Shotwell deleted photo 1 and gave its id to another file.
    let mut reused = shotwell_batch();
    reused.items[0].shotwell_path = "/shotwell/other.jpg".into();
    reused.items[0].item.path = RelativePath::new("other.jpg").expect("path");
    reused.items[0].item.title = Some("Other".to_owned());

    let counts = store
        .merge_shotwell(&reused, Path::new("/shotwell"))
        .expect("second merge");

    assert_eq!(counts.items_inserted, 1);
    assert_eq!(counts.items_updated, 1);
    let items: Vec<_> = store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| store.item(entry.id).expect("item").expect("exists"))
        .collect();
    assert_eq!(items.len(), 3);
    assert!(items.contains(&old));
    let other = items
        .iter()
        .find(|item| item.path.as_path() == std::path::Path::new("other.jpg"))
        .expect("other.jpg");
    assert_eq!(other.title.as_deref(), Some("Other"));
    let mapped: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM shotwell_items AS s JOIN media_items AS m ON m.id = s.item_id \
             WHERE s.shotwell_id = 1 AND m.relative_path = CAST('other.jpg' AS BLOB)",
            [],
            |row| row.get(0),
        )
        .expect("mapping");
    assert_eq!(mapped, 1);
}

#[test]
fn reusing_a_shotwell_id_preserves_each_photos_import_metadata() {
    // Start with an edited photo Shotwell gave its id to.
    let mut connection = Connection::open_in_memory().expect("open");
    migrations::apply_pending(&mut connection).expect("library");
    connection
        .execute(
            "INSERT INTO media_items (kind, relative_path, file_size, mime_type, \
                imported_at_unix) VALUES (0, CAST('old.jpg' AS BLOB), 10, 'image/jpeg', 0)",
            [],
        )
        .expect("old photo");
    let old = connection.last_insert_rowid();
    connection
        .execute(
            "INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, shotwell_path, \
         flags, rating, transformations, editable_path) \
         VALUES (0, 1, ?1, CAST('/shotwell/old.jpg' AS BLOB), 0, 0, 'old crop', \
                 CAST('/shotwell/old-edit.jpg' AS BLOB))",
            [old],
        )
        .expect("old edits");
    let mut store = LibraryStore::from_connection(connection, None).expect("open");

    let mut new = shotwell_photo(1, "new.jpg");
    new.transformations = Some("new crop".into());
    new.editable_path = Some("/shotwell/new-edit.jpg".into());
    let batch = ShotwellBatch {
        items: vec![new],
        events: Vec::new(),
        tags: Vec::new(),
    };
    let root = Path::new("/shotwell");
    assert_eq!(
        store
            .merge_shotwell(&batch, root)
            .expect("reuse")
            .items_inserted,
        1
    );
    assert_eq!(
        store
            .merge_shotwell(&batch, root)
            .expect("repeat")
            .items_updated,
        1
    );

    let edits = |path: &[u8]| {
        store
            .connection
            .query_row(
                "SELECT s.transformations, s.editable_path FROM shotwell_items s \
             JOIN media_items m ON m.id = s.item_id WHERE m.relative_path = ?1",
                [path],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .expect("edits belonging to the photo")
    };
    assert_eq!(
        edits(b"old.jpg"),
        ("old crop".into(), b"/shotwell/old-edit.jpg".to_vec())
    );
    assert_eq!(
        edits(b"new.jpg"),
        ("new crop".into(), b"/shotwell/new-edit.jpg".to_vec())
    );
}

#[test]
fn an_item_glister_moved_is_still_matched_by_its_mapping() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("first merge");
    // Glister files a.jpg elsewhere; Shotwell still knows the old path.
    store
        .connection
        .execute(
            "UPDATE media_items SET relative_path = CAST('2026/11/a.jpg' AS BLOB) \
             WHERE relative_path = CAST('a.jpg' AS BLOB)",
            [],
        )
        .expect("move");

    let counts = store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("re-run");

    assert_eq!(counts.items_inserted, 0);
    assert_eq!(counts.items_updated, 2);
    let paths: Vec<_> = store
        .timeline()
        .expect("timeline")
        .into_iter()
        .map(|entry| store.item(entry.id).expect("item").expect("exists").path)
        .collect();
    assert_eq!(paths.len(), 2);
    assert!(paths.contains(&RelativePath::new("2026/11/a.jpg").expect("path")));
}

#[test]
fn a_merge_keeps_the_externally_edited_path_verbatim() {
    let mut batch = shotwell_batch();
    batch.items[1].editable_path = Some("/photos/b_modified.jpg".into());
    let mut store = LibraryStore::open_in_memory().expect("store");

    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");

    let stored: Vec<u8> = store
        .connection
        .query_row(
            "SELECT editable_path FROM shotwell_items WHERE shotwell_id = 2",
            [],
            |row| row.get(0),
        )
        .expect("editable path");
    assert_eq!(stored, b"/photos/b_modified.jpg");
}

#[test]
fn a_merge_skips_a_path_already_in_the_library() {
    let (mut store, _) = store_with(&[photo("a.jpg", None)]);
    let mut batch = shotwell_batch();
    batch.items.truncate(1);
    let skipped = store
        .merge_shotwell(&batch, Path::new("/first"))
        .expect("skip");
    assert_eq!(skipped.items_path_taken, 1);
    assert_eq!(store.library_root(), Ok(None));

    let counts = store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("merge");

    assert_eq!(counts.items_path_taken, 1);
    assert_eq!(counts.items_inserted, 1);
    assert_eq!(store.timeline().expect("timeline").len(), 2);
}

#[test]
fn a_failed_root_write_rolls_back_the_shotwell_merge() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER fail_root BEFORE INSERT ON library BEGIN \
         SELECT RAISE(ABORT, 'interrupted'); END;",
        )
        .expect("interrupt the root write");
    let batch = shotwell_batch();

    assert!(store.merge_shotwell(&batch, Path::new("/first")).is_err());
    assert_eq!(store.library_root(), Ok(None));
    assert!(store.timeline().expect("timeline").is_empty());

    store
        .connection
        .execute_batch("DROP TRIGGER fail_root")
        .expect("allow writes");
    let root = Path::new("/shotwell");
    assert_eq!(
        store
            .merge_shotwell(&batch, root)
            .expect("retry")
            .items_inserted,
        2
    );
    assert_eq!(store.library_root(), Ok(Some(root.into())));
    assert_eq!(
        store.merge_shotwell(&batch, Path::new("/other")),
        Err(StoreError::LibraryRootDiffers {
            recorded: root.into()
        })
    );
}

#[test]
fn the_library_root_is_set_once() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.library_root(), Ok(None));

    store
        .set_library_root(Path::new("/photos"))
        .expect("first root");
    store
        .set_library_root(Path::new("/photos"))
        .expect("same root again");

    assert_eq!(store.library_root(), Ok(Some(PathBuf::from("/photos"))));
    assert_eq!(
        store.set_library_root(Path::new("/elsewhere")),
        Err(StoreError::LibraryRootDiffers {
            recorded: PathBuf::from("/photos")
        })
    );
    assert_eq!(
        store.set_library_root(Path::new("relative")),
        Err(StoreError::LibraryRootNotAbsolute(PathBuf::from(
            "relative"
        )))
    );
}

/// What reading `a.jpg` of [`shotwell_batch`] finds: another time, with
/// its offset, a quarter turn, the camera and a Motion Photo.
fn read_facts() -> FileFacts {
    FileFacts {
        file_size: Some(3_500_000),
        modified_unix: None,
        mime_type: Some("image/jpeg".to_owned()),
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(NOV_28_2026 + 3600),
            utc_offset: UtcOffset::from_seconds(3600),
        }),
        pixel_size: PixelSize::new(4000, 3000),
        orientation: Some(Orientation::Normal),
        video_duration: None,
        capture: Some(CaptureFacts {
            camera_make: Some("Google".to_owned()),
            camera_model: Some("Pixel 8".to_owned()),
            iso: Some(100),
            modes: CaptureModes::MOTION_PHOTO,
            ..CaptureFacts::default()
        }),
        title: None,
        comment: None,
        sidecar_captured: None,
        sidecar_title: None,
        sidecar_comment: None,
        sidecar_orientation: None,
        sidecar_edits: None,
    }
}

#[test]
fn file_facts_replace_what_the_file_records_and_keep_the_rest() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut batch = shotwell_batch();
    batch.items[0].item.facts.location = GeoPoint::new(48.85, 2.35);
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let unread = store.unread_files().expect("unread");
    assert_eq!(unread.len(), 2);
    let a = unread
        .iter()
        .find(|file| file.path.as_path() == Path::new("a.jpg"))
        .expect("a.jpg")
        .id;

    assert_eq!(
        store.record_file_facts(&[(a, read_facts())], &TimeZone::UTC),
        Ok(true)
    );

    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!(item.file_size, 3_500_000);
    assert_eq!(item.captured, read_facts().captured);
    // Shotwell's orientation holds the rotations made there: it stays.
    assert_eq!(item.orientation, batch.items[0].item.orientation);
    assert_eq!(item.facts.camera_model.as_deref(), Some("Pixel 8"));
    assert_eq!(item.facts.modes, CaptureModes::MOTION_PHOTO);
    // The file has no location: Shotwell's stays, as the user's.
    assert_eq!(item.facts.location, GeoPoint::new(48.85, 2.35));
    assert_eq!(store.edited_facts(a), Ok(EditedFacts::LOCATION));
    assert_eq!(store.unread_files().expect("unread").len(), 1);
    // The same facts again change nothing on the timeline.
    assert_eq!(
        store.record_file_facts(&[(a, read_facts())], &TimeZone::UTC),
        Ok(false)
    );
}

#[test]
fn an_item_not_from_shotwell_takes_the_files_orientation() {
    let (mut store, ids) = store_with(&[photo("a.jpg", Some(NOV_28_2026))]);

    let file = FileFacts {
        orientation: Some(Orientation::Rotate90),
        ..read_facts()
    };
    store
        .record_file_facts(&[(ids[0], file)], &TimeZone::UTC)
        .expect("facts");

    let item = store.item(ids[0]).expect("item").expect("a.jpg");
    assert_eq!(item.orientation, Orientation::Rotate90);
    // Nothing rotated it.
    assert_eq!(store.edited_facts(ids[0]), Ok(EditedFacts::empty()));
}

#[test]
fn a_video_from_shotwell_takes_the_files_orientation() {
    // Shotwell does not rotate videos: a phone's portrait video is
    // known only from its file.
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut clip = shotwell_photo(3, "c.mp4");
    clip.source.kind = MediaKind::Video;
    clip.item = video("c.mp4", NOV_28_2026);
    let batch = ShotwellBatch {
        items: vec![clip],
        events: Vec::new(),
        tags: Vec::new(),
    };
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let id = store.unread_files().expect("unread")[0].id;

    let facts = FileFacts {
        mime_type: Some("video/mp4".to_owned()),
        pixel_size: PixelSize::new(1920, 1080),
        orientation: Some(Orientation::Rotate90),
        ..FileFacts::default()
    };
    store
        .record_file_facts(&[(id, facts)], &TimeZone::UTC)
        .expect("facts");

    let item = store.item(id).expect("item").expect("c.mp4");
    assert_eq!(item.orientation, Orientation::Rotate90);

    // Importing the same Shotwell library again keeps it.
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");
    let item = store.item(id).expect("item").expect("c.mp4");
    assert_eq!(item.orientation, Orientation::Rotate90);
}

#[test]
fn an_unreadable_file_keeps_every_stored_fact() {
    let (mut store, ids) = store_with(&[photo("a.raw", Some(NOV_28_2026))]);
    let before = store.item(ids[0]).expect("item");

    let unreadable = FileFacts {
        file_size: Some(3_400_000),
        ..FileFacts::default()
    };
    assert_eq!(
        store.record_file_facts(&[(ids[0], unreadable)], &TimeZone::UTC),
        Ok(false)
    );

    assert_eq!(store.item(ids[0]).expect("item"), before);
    assert_eq!(store.unread_files(), Ok(Vec::new()));
}

#[test]
fn a_shotwell_import_never_overwrites_file_facts() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("merge");
    let a = store
        .unread_files()
        .expect("unread")
        .into_iter()
        .find(|file| file.path.as_path() == Path::new("a.jpg"))
        .expect("a.jpg")
        .id;
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("facts");
    let mut again = shotwell_batch();
    again.items[0].item.favourite = true;
    again.items[0].item.file_size = 1;
    again.items[0].item.orientation = Orientation::Rotate180;

    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("merge again");

    let item = store.item(a).expect("item").expect("a.jpg");
    assert!(item.favourite);
    assert_eq!(item.file_size, 3_500_000);
    // A rotation made in Shotwell is an edit, not a file fact.
    assert_eq!(item.orientation, Orientation::Rotate180);
    assert_eq!(item.captured, read_facts().captured);
    assert_eq!(item.facts.camera_model.as_deref(), Some("Pixel 8"));
    // The unread item still follows Shotwell.
    let b = store.unread_files().expect("unread")[0].id;
    assert_eq!(
        store.item(b).expect("item").expect("b.jpg").orientation,
        Orientation::Normal
    );
}

fn path_id(store: &LibraryStore, path: &str) -> MediaItemId {
    store
        .timeline()
        .expect("timeline")
        .into_iter()
        .find(|entry| entry.path.as_path() == Path::new(path))
        .expect("the item")
        .id
}

/// `a.jpg` of [`shotwell_batch`] as the user corrected it in Shotwell
/// without writing to the file: re-dated a year back, placed, titled and
/// commented.
fn corrected_in_shotwell() -> ShotwellBatch {
    let mut batch = shotwell_batch();
    batch.items[0].exposure_time = Some(NOV_28_2026 - 365 * DAY);
    let item = &mut batch.items[0].item;
    item.captured = Some(CaptureTime {
        local: LocalDateTime::from_seconds(NOV_28_2026 - 365 * DAY),
        utc_offset: None,
    });
    item.facts.location = GeoPoint::new(48.85, 2.35);
    item.title = Some("Beach".to_owned());
    item.comment = Some("Everyone came".to_owned());
    batch
}

#[test]
fn values_corrected_in_shotwell_survive_reading_and_importing_again() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let database = folder.path().join("library.db");
    let batch = corrected_in_shotwell();
    let mut store = LibraryStore::open(&database).expect("store");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let (a, b) = (path_id(&store, "a.jpg"), path_id(&store, "b.jpg"));
    let corrected = store.item(a).expect("item").expect("a.jpg");
    let all = EditedFacts::CAPTURE_TIME
        .union(EditedFacts::LOCATION)
        .union(EditedFacts::TITLE)
        .union(EditedFacts::COMMENT);

    // The file has another time and nothing else: Shotwell's values stay.
    // b.jpg's file agrees with Shotwell: its own time, with its offset.
    store
        .record_file_facts(&[(a, read_facts()), (b, read_facts())], &TimeZone::UTC)
        .expect("first read");
    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!(item.captured, corrected.captured);
    assert_eq!(item.facts.location, corrected.facts.location);
    assert_eq!(item.title.as_deref(), Some("Beach"));
    assert_eq!(item.comment.as_deref(), Some("Everyone came"));
    assert_eq!(item.facts.camera_model.as_deref(), Some("Pixel 8"));
    assert_eq!(store.edited_facts(a), Ok(all));
    let other = store.item(b).expect("item").expect("b.jpg");
    assert_eq!(other.captured, read_facts().captured);
    assert_eq!(store.edited_facts(b), Ok(EditedFacts::empty()));

    // Reading the file again, even one that now has values, replaces none.
    let mut rewritten = read_facts();
    rewritten.title = Some("From the file".to_owned());
    rewritten.capture.as_mut().expect("capture").location = GeoPoint::new(1.0, 1.0);
    store
        .record_file_facts(&[(a, rewritten)], &TimeZone::UTC)
        .expect("read again");
    assert_eq!(store.item(a).expect("item").expect("a.jpg"), item);

    // Nor does importing the same Shotwell library again, after a restart.
    drop(store);
    let mut store = LibraryStore::open(&database).expect("reopen");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");
    assert_eq!(store.item(a).expect("item").expect("a.jpg"), item);
    assert_eq!(store.edited_facts(a), Ok(all));
    assert_eq!(store.item(b).expect("item").expect("b.jpg"), other);
    assert_eq!(
        store.edit_counts(),
        Ok(EditCounts {
            capture_time: 1,
            location: 1,
            title: 1,
            comment: 1,
        })
    );
}

#[test]
fn a_title_and_comment_from_shotwell_win_over_another_programs_sidecar() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let database = folder.path().join("library.db");
    let batch = corrected_in_shotwell();
    let mut store = LibraryStore::open(&database).expect("store");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    // darktable's sidecar beside the file, read for the first time.
    let beside = FileFacts {
        sidecar_title: Some("Untitled".to_owned()),
        sidecar_comment: Some("OLYMPUS DIGITAL CAMERA".to_owned()),
        ..read_facts()
    };

    store
        .record_file_facts(&[(a, beside.clone())], &TimeZone::UTC)
        .expect("first read");
    let item = item_of(&store, a);
    assert_eq!(
        (item.title.as_deref(), item.comment.as_deref()),
        (Some("Beach"), Some("Everyone came"))
    );

    // Nor does reading it again, or importing the same Shotwell library.
    store
        .record_file_facts(&[(a, beside)], &TimeZone::UTC)
        .expect("read again");
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");
    assert_eq!(item_of(&store, a), item);
}

#[test]
fn a_correction_made_in_shotwell_after_the_first_read_replaces_the_files_value() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    let mut file = read_facts();
    file.title = Some("Shore".to_owned());
    store
        .record_file_facts(&[(a, file)], &TimeZone::UTC)
        .expect("read");
    assert_eq!(store.edited_facts(a), Ok(EditedFacts::empty()));

    // Shotwell has the file's title, and a time the user changed since.
    let mut again = corrected_in_shotwell();
    again.items[0].item.title = Some("Shore".to_owned());
    again.items[0].item.comment = None;
    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("merge again");

    // Shotwell's new values are taken, and the file is compared with them
    // again: it lacks the place and has another time.
    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!(item.captured, again.items[0].item.captured);
    assert_eq!(item.facts.location, GeoPoint::new(48.85, 2.35));
    assert_eq!(item.title.as_deref(), Some("Shore"));
    assert_eq!(item.comment, None);
    assert!(
        store
            .unread_files()
            .expect("unread")
            .iter()
            .any(|file| file.id == a)
    );
    let mut file = read_facts();
    file.title = Some("Shore".to_owned());
    store
        .record_file_facts(&[(a, file)], &TimeZone::UTC)
        .expect("read again");
    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!(item.captured, again.items[0].item.captured);
    assert_eq!(
        store.edited_facts(a),
        Ok(EditedFacts::CAPTURE_TIME.union(EditedFacts::LOCATION))
    );
}

#[test]
fn a_correction_undone_in_shotwell_gives_back_the_files_time_and_offset() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let batch = corrected_in_shotwell();
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("read");
    assert!(
        store
            .edited_facts(a)
            .expect("edited")
            .contains(EditedFacts::CAPTURE_TIME)
    );

    // Back in Shotwell to the file's time: 2026-11-28 01:00 at +01:00.
    let mut undone = batch;
    undone.items[0].exposure_time = Some(NOV_28_2026);
    undone.items[0].item.captured = Some(CaptureTime {
        local: LocalDateTime::from_seconds(NOV_28_2026),
        utc_offset: None,
    });
    store
        .merge_shotwell(&undone, Path::new("/shotwell"))
        .expect("merge again");
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("compared again");

    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!(item.captured, read_facts().captured);
    assert!(
        !store
            .edited_facts(a)
            .expect("edited")
            .contains(EditedFacts::CAPTURE_TIME)
    );
}

#[test]
fn a_title_or_comment_cleared_in_shotwell_is_cleared() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&corrected_in_shotwell(), Path::new("/shotwell"))
        .expect("merge");
    let (a, b) = (path_id(&store, "a.jpg"), path_id(&store, "b.jpg"));
    // b.jpg's file is still unread; a.jpg's file has a title.
    let mut file = read_facts();
    file.title = Some("From the file".to_owned());
    store
        .record_file_facts(&[(a, file.clone())], &TimeZone::UTC)
        .expect("read");

    let mut cleared = corrected_in_shotwell();
    cleared.items[0].item.title = None;
    cleared.items[0].item.comment = None;
    cleared.items[1].item.title = None;
    store
        .merge_shotwell(&cleared, Path::new("/shotwell"))
        .expect("merge again");
    // Reading the file again does not bring its title back.
    store
        .record_file_facts(&[(a, file)], &TimeZone::UTC)
        .expect("read again");

    let item = store.item(a).expect("item").expect("a.jpg");
    assert_eq!((item.title, item.comment), (None, None));
    let marks = store.edited_facts(a).expect("edited");
    assert!(marks.contains(EditedFacts::TITLE.union(EditedFacts::COMMENT)));
    assert_eq!(store.item(b).expect("item").expect("b.jpg").title, None);
}

#[test]
fn importing_again_in_another_time_zone_moves_no_time() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let batch = corrected_in_shotwell();
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("read");
    let before = (
        store.item(a).expect("item"),
        store.item(path_id(&store, "b.jpg")).expect("item"),
    );

    // The same Shotwell library, this computer now nine hours east: the
    // same `exposure_time`, shown as other wall-clock times.
    let mut east = batch;
    for shotwell in &mut east.items {
        let captured = shotwell.item.captured.as_mut().expect("captured");
        captured.local = LocalDateTime::from_seconds(captured.local.seconds() + 9 * 3600);
    }
    store
        .merge_shotwell(&east, Path::new("/shotwell"))
        .expect("merge again");

    let after = (
        store.item(a).expect("item"),
        store.item(path_id(&store, "b.jpg")).expect("item"),
    );
    assert_eq!(after, before);
    assert!(
        !store
            .unread_files()
            .expect("unread")
            .iter()
            .any(|file| file.id == a)
    );
}

#[test]
fn a_photo_taken_abroad_keeps_its_offset_whatever_zone_shotwell_read_it_in() {
    let paris = TimeZone::get("Europe/Paris").expect("Paris");
    // 2024-07-14 18:30:05 in Tokyo (+09:00), 11:30:05 in Paris (+02:00).
    let tokyo_wall_clock = 1_720_981_805;
    let file = FileFacts {
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(tokyo_wall_clock),
            utc_offset: UtcOffset::from_seconds(9 * 3600),
        }),
        ..FileFacts::default()
    };
    // Shotwell read the EXIF wall clock as Paris time, or the XMP instant.
    for shotwell_wall_clock in [tokyo_wall_clock, tokyo_wall_clock - 7 * 3600] {
        let mut batch = shotwell_batch();
        batch.items[0].item.captured = Some(CaptureTime {
            local: LocalDateTime::from_seconds(shotwell_wall_clock),
            utc_offset: None,
        });
        let mut store = LibraryStore::open_in_memory().expect("store");
        store
            .merge_shotwell(&batch, Path::new("/shotwell"))
            .expect("merge");
        let a = path_id(&store, "a.jpg");

        store
            .record_file_facts(&[(a, file.clone())], &paris)
            .expect("read");

        let item = store.item(a).expect("item").expect("a.jpg");
        assert_eq!(item.captured, file.captured);
        assert_eq!(store.edited_facts(a), Ok(EditedFacts::empty()));
    }
}

#[test]
fn timeline_and_trash_entries_say_whether_dated_and_from_which_import() {
    let mut undated = photo("undated.jpg", None);
    undated.import_batch = NOV_28_2026 + 9 * DAY;
    let mut trashed = photo("trashed.jpg", None);
    trashed.trashed_at_unix = Some(NOV_28_2026 + 11 * DAY);
    let (store, ids) = store_with(&[photo("dated.jpg", Some(NOV_28_2026)), undated, trashed]);

    let timeline = store.timeline().expect("timeline");
    let trash = store.trash().expect("trash");

    let summary: Vec<_> = timeline
        .iter()
        .chain(&trash)
        .map(|entry| (entry.id, entry.dated, entry.import_batch))
        .collect();
    assert_eq!(
        summary,
        [
            (ids[1], false, NOV_28_2026 + 9 * DAY),
            (ids[0], true, NOV_28_2026 + 10 * DAY),
            (ids[2], false, NOV_28_2026 + 10 * DAY),
        ]
    );
}

#[test]
fn a_reimport_takes_shotwells_import_of_each_item() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("first merge");
    let mut again = shotwell_batch();
    for shotwell in &mut again.items {
        shotwell.item.import_batch = NOV_28_2026 + 2 * DAY;
    }

    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("second merge");

    let batches: Vec<i64> = store
        .timeline()
        .expect("timeline")
        .iter()
        .map(|entry| entry.import_batch)
        .collect();
    assert_eq!(batches, [NOV_28_2026 + 2 * DAY; 2]);
}

#[test]
fn timeline_entries_name_their_file() {
    let (store, _) = store_with(&[photo("2026/a.jpg", Some(NOV_28_2026))]);

    let timeline = store.timeline().expect("timeline");

    assert_eq!(timeline[0].path.as_path(), Path::new("2026/a.jpg"));
}

#[test]
fn a_reimport_changes_a_favourite_only_where_shotwell_changed_it() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let favourite = |store: &LibraryStore| -> bool {
        store
            .connection
            .query_row(
                "SELECT favourite FROM media_items WHERE relative_path = CAST('a.jpg' AS BLOB)",
                [],
                |row| row.get(0),
            )
            .expect("favourite")
    };
    let set_in_glister = |store: &LibraryStore, on: bool| {
        store
            .connection
            .execute(
                "UPDATE media_items SET favourite = ?1 WHERE relative_path = CAST('a.jpg' AS BLOB)",
                [on],
            )
            .expect("set the favourite");
    };
    let import = |store: &mut LibraryStore, shotwell_favourite: bool| {
        let mut batch = shotwell_batch();
        batch.items[0].item.favourite = shotwell_favourite;
        store
            .merge_shotwell(&batch, Path::new("/shotwell"))
            .expect("merge");
    };
    import(&mut store, false);
    assert!(!favourite(&store));

    // Marked in Glister, kept while Shotwell's mark stays as it was.
    set_in_glister(&store, true);
    import(&mut store, false);
    assert!(favourite(&store));
    // Marked in Shotwell too, then cleared in Glister: still cleared.
    import(&mut store, true);
    assert!(favourite(&store));
    set_in_glister(&store, false);
    import(&mut store, true);
    assert!(!favourite(&store));
    // Shotwell's own change wins.
    set_in_glister(&store, true);
    import(&mut store, false);
    assert!(!favourite(&store));
}

#[test]
fn a_reimport_changes_the_trash_only_where_shotwell_changed_it() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let trashed = |store: &LibraryStore| -> Option<i64> {
        store
            .connection
            .query_row(
                "SELECT trashed_at_unix FROM media_items \
                 WHERE relative_path = CAST('a.jpg' AS BLOB)",
                [],
                |row| row.get(0),
            )
            .expect("trashed")
    };
    let set_in_glister = |store: &LibraryStore, at: Option<i64>| {
        store
            .connection
            .execute(
                "UPDATE media_items SET trashed_at_unix = ?1 \
                 WHERE relative_path = CAST('a.jpg' AS BLOB)",
                [at],
            )
            .expect("set the Trash");
    };
    // Shotwell's trash as an import at `now` reads it.
    let import = |store: &mut LibraryStore, in_shotwells_trash: bool, now: i64| {
        let mut batch = shotwell_batch();
        batch.items[0].item.trashed_at_unix = in_shotwells_trash.then_some(now);
        store
            .merge_shotwell(&batch, Path::new("/shotwell"))
            .expect("merge");
    };
    import(&mut store, false, 100);
    assert_eq!(trashed(&store), None);

    // Trashed in Glister: survives re-imports while Shotwell's mark stays.
    set_in_glister(&store, Some(150));
    import(&mut store, false, 200);
    assert_eq!(trashed(&store), Some(150));
    // Restored in Glister, then newly trashed in Shotwell: trashed at the
    // import's time.
    set_in_glister(&store, None);
    import(&mut store, true, 300);
    assert_eq!(trashed(&store), Some(300));
    // Restored in Glister while still in Shotwell's trash: stays restored.
    set_in_glister(&store, None);
    import(&mut store, true, 400);
    assert_eq!(trashed(&store), None);
    // Trashed in Glister, then restored in Shotwell: Shotwell's change wins.
    set_in_glister(&store, Some(450));
    import(&mut store, false, 500);
    assert_eq!(trashed(&store), None);
}

/// A wall-clock time as the library stores it.
fn wall_clock(year: i16, month: i8, day: i8, hour: i8, minute: i8) -> LocalDateTime {
    let civil = jiff::civil::datetime(year, month, day, hour, minute, 0, 0);
    LocalDateTime::from_seconds(
        jiff::tz::Offset::UTC
            .to_timestamp(civil)
            .expect("in range")
            .as_second(),
    )
}

fn captured_at(local: LocalDateTime, offset_hours: Option<i32>) -> CaptureTime {
    CaptureTime {
        local,
        utc_offset: offset_hours.and_then(|hours| UtcOffset::from_seconds(hours * 3600)),
    }
}

/// Three photos: one with an offset, one without, and one without a
/// capture time, which the timeline shows at its import time.
fn dated_photos() -> (LibraryStore, Vec<MediaItemId>) {
    let mut tokyo = photo("tokyo.jpg", None);
    tokyo.captured = Some(captured_at(wall_clock(2012, 3, 12, 18, 30), Some(9)));
    let mut scan = photo("scan.jpg", None);
    scan.captured = Some(captured_at(wall_clock(2012, 3, 12, 9, 0), None));
    let mut undated = photo("undated.jpg", None);
    undated.imported_at_unix = wall_clock(2014, 6, 1, 12, 0).seconds();
    store_with(&[tokyo, scan, undated])
}

fn item_of(store: &LibraryStore, id: MediaItemId) -> MediaItem {
    store.item(id).expect("item").expect("the item")
}

/// The changes, in the order of `ids`.
fn in_order(mut changed: Vec<CaptureTimeChanged>, ids: &[MediaItemId]) -> Vec<CaptureTimeChanged> {
    changed.sort_by_key(|change| ids.iter().position(|id| *id == change.id));
    changed
}

#[test]
fn setting_a_date_gives_every_item_it_and_keeps_each_offset() {
    let (mut store, ids) = dated_photos();
    let time = wall_clock(1990, 7, 14, 10, 0);

    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Set(time))
        .expect("change");

    let set_in_glister = EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);
    assert_eq!(
        in_order(changed, &ids),
        [
            CaptureTimeChanged {
                id: ids[0],
                captured: captured_at(time, Some(9)),
                previous: Some(captured_at(wall_clock(2012, 3, 12, 18, 30), Some(9))),
                previous_edited: EditedFacts::empty(),
            },
            CaptureTimeChanged {
                id: ids[1],
                captured: captured_at(time, None),
                previous: Some(captured_at(wall_clock(2012, 3, 12, 9, 0), None)),
                previous_edited: EditedFacts::empty(),
            },
            CaptureTimeChanged {
                id: ids[2],
                captured: captured_at(time, None),
                previous: None,
                previous_edited: EditedFacts::empty(),
            },
        ]
    );
    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(time, Some(9)))
    );
    assert_eq!(
        item_of(&store, ids[2]).captured,
        Some(captured_at(time, None))
    );
    for id in &ids {
        assert_eq!(store.edited_facts(*id), Ok(set_in_glister));
    }
    // The items moved to July 1990 on the timeline.
    let months = store.month_counts().expect("months");
    assert_eq!(
        (months[0].year, months[0].month, months[0].photos),
        (1990, 7, 3)
    );
}

#[test]
fn shifting_keeps_the_order_and_spacing_from_the_timeline_time() {
    let (mut store, ids) = dated_photos();
    let to = wall_clock(1990, 3, 12, 18, 30);
    let back = to.seconds() - wall_clock(2012, 3, 12, 18, 30).seconds();

    store
        .change_capture_times(
            &ids,
            CaptureTimeChange::Shift {
                reference: ids[0],
                to,
            },
        )
        .expect("shift");

    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(wall_clock(1990, 3, 12, 18, 30), Some(9)))
    );
    assert_eq!(
        item_of(&store, ids[1]).captured,
        Some(captured_at(wall_clock(1990, 3, 12, 9, 0), None))
    );
    // The undated photo moved from its import time, by the same amount.
    assert_eq!(
        item_of(&store, ids[2]).captured,
        Some(captured_at(
            LocalDateTime::from_seconds(wall_clock(2014, 6, 1, 12, 0).seconds() + back),
            None
        ))
    );
    let timeline: Vec<MediaItemId> = store
        .timeline()
        .expect("timeline")
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(timeline, [ids[2], ids[0], ids[1]]);
}

#[test]
fn a_shift_starts_from_the_reference_as_it_is_when_written() {
    let (mut store, ids) = dated_photos();
    // The dialog showed the undated photo at its import time; meanwhile,
    // reading its file found it was taken on 2013-05-01 at 10:00.
    let found = wall_clock(2013, 5, 1, 10, 0);
    store
        .connection
        .execute(
            "UPDATE media_items SET captured_local = ?1 WHERE id = ?2",
            params![found.seconds(), ids[2].get()],
        )
        .expect("read meanwhile");
    let to = wall_clock(1990, 1, 1, 10, 0);

    store
        .change_capture_times(
            &ids,
            CaptureTimeChange::Shift {
                reference: ids[2],
                to,
            },
        )
        .expect("shift");

    // The reference took the time chosen, and the others moved by as much.
    assert_eq!(
        item_of(&store, ids[2]).captured.map(|time| time.local),
        Some(to)
    );
    let moved = to.seconds() - found.seconds();
    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(
            LocalDateTime::from_seconds(wall_clock(2012, 3, 12, 18, 30).seconds() + moved),
            Some(9)
        ))
    );

    // A reference gone meanwhile: nothing changes.
    let before: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    let gone = MediaItemId::new(999_999).expect("an id");
    assert_eq!(
        store.change_capture_times(
            &ids,
            CaptureTimeChange::Shift {
                reference: gone,
                to
            }
        ),
        Err(StoreError::UnknownItem(999_999))
    );
    let after: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    assert_eq!(after, before);
}

#[test]
fn setting_the_year_keeps_each_day_and_time() {
    let (mut store, ids) = dated_photos();

    store
        .change_capture_times(&ids, CaptureTimeChange::Year(1990))
        .expect("year");

    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(wall_clock(1990, 3, 12, 18, 30), Some(9)))
    );
    assert_eq!(
        item_of(&store, ids[1]).captured,
        Some(captured_at(wall_clock(1990, 3, 12, 9, 0), None))
    );
    assert_eq!(
        item_of(&store, ids[2]).captured,
        Some(captured_at(wall_clock(1990, 6, 1, 12, 0), None))
    );
}

#[test]
fn a_leap_day_becomes_the_28th_in_a_common_year() {
    let mut leap = photo("leap.jpg", None);
    leap.captured = Some(captured_at(wall_clock(2012, 2, 29, 23, 59), Some(1)));
    let (mut store, ids) = store_with(&[leap, photo("march.jpg", Some(NOV_28_2026))]);

    store
        .change_capture_times(&ids, CaptureTimeChange::Year(1990))
        .expect("common year");
    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(wall_clock(1990, 2, 28, 23, 59), Some(1)))
    );
    assert_eq!(
        item_of(&store, ids[1])
            .captured
            .map(|captured| captured.local),
        Some(LocalDateTime::from_seconds(
            NOV_28_2026 - wall_clock(2026, 1, 1, 0, 0).seconds()
                + wall_clock(1990, 1, 1, 0, 0).seconds()
        ))
    );

    // Back to the original: 29 February again, in a leap year.
    store
        .change_capture_times(
            &ids[..1],
            CaptureTimeChange::Set(wall_clock(2012, 2, 29, 8, 0)),
        )
        .expect("set");
    store
        .change_capture_times(&ids[..1], CaptureTimeChange::Year(1992))
        .expect("leap year");
    assert_eq!(
        item_of(&store, ids[0]).captured,
        Some(captured_at(wall_clock(1992, 2, 29, 8, 0), Some(1)))
    );
}

#[test]
fn a_year_out_of_range_changes_nothing() {
    let (mut store, ids) = dated_photos();
    let before: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();

    for year in [0, 10_000, -5] {
        assert_eq!(
            store.change_capture_times(&ids, CaptureTimeChange::Year(year)),
            Err(StoreError::YearOutOfRange(year))
        );
    }

    let after: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    assert_eq!(after, before);
    assert_eq!(store.edited_facts(ids[0]), Ok(EditedFacts::empty()));
}

#[test]
fn a_shift_past_year_1_or_9999_changes_nothing() {
    let (mut store, ids) = dated_photos();
    let before: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    // The first to 0001-01-01 05:00 takes the second, 9 h 30 min earlier,
    // to the year 0.
    let back = CaptureTimeChange::Shift {
        reference: ids[0],
        to: wall_clock(1, 1, 1, 5, 0),
    };
    // The undated one to 10000-01-01 12:00, past jiff's last timestamp,
    // takes the others to 9997.
    let forward = CaptureTimeChange::Shift {
        reference: ids[2],
        to: LocalDateTime::from_seconds(253_402_300_800 + 12 * 3600),
    };

    for (change, year) in [(back, 0), (forward, 10_000)] {
        assert_eq!(
            store.change_capture_times(&ids, change),
            Err(StoreError::YearOutOfRange(year))
        );
    }

    let after: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    assert_eq!(after, before);
    assert_eq!(store.edited_facts(ids[0]), Ok(EditedFacts::empty()));
    // The first second of year 1 and the last of 9999 are fine.
    let first = wall_clock(1, 1, 1, 0, 0);
    store
        .change_capture_times(&ids[..1], CaptureTimeChange::Set(first))
        .expect("year 1");
    // 9999-12-31 23:59:59.
    let last = LocalDateTime::from_seconds(253_402_300_799);
    store
        .change_capture_times(&ids[..1], CaptureTimeChange::Set(last))
        .expect("year 9999");
    assert_eq!(
        store.change_capture_times(
            &ids[..1],
            CaptureTimeChange::Set(LocalDateTime::from_seconds(last.seconds() + 1))
        ),
        Err(StoreError::YearOutOfRange(10_000))
    );
    assert_eq!(
        item_of(&store, ids[0]).captured.map(|time| time.local),
        Some(last)
    );
}

#[test]
fn the_previous_values_restore_each_item_exactly() {
    let (mut store, ids) = dated_photos();
    // One time already corrected, with a newer build's bit.
    let newer_bit = EditedFacts::from_bits(1 << 20);
    store
        .connection
        .execute(
            "UPDATE media_items SET edited = ?2 WHERE id = ?1",
            params![ids[1].get(), EditedFacts::LOCATION.union(newer_bit).bits()],
        )
        .expect("mark");
    let before: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();

    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Year(1950))
        .expect("change");

    let previous_of = |id| {
        changed
            .iter()
            .find(|change| change.id == id)
            .expect("changed")
    };
    assert_eq!(
        previous_of(ids[1]).previous_edited,
        EditedFacts::LOCATION.union(newer_bit)
    );
    assert_eq!(
        store.edited_facts(ids[1]),
        Ok(EditedFacts::LOCATION
            .union(newer_bit)
            .union(EditedFacts::CAPTURE_TIME)
            .union(EditedFacts::CAPTURE_TIME_IN_GLISTER))
    );
    // Writing the previous values back gives the items as they were.
    for change in &changed {
        store
            .connection
            .execute(
                "UPDATE media_items SET captured_local = ?2, captured_utc_offset = ?3, \
                    edited = ?4 WHERE id = ?1",
                params![
                    change.id.get(),
                    change.previous.map(|captured| captured.local.seconds()),
                    change
                        .previous
                        .and_then(|captured| captured.utc_offset)
                        .map(UtcOffset::seconds),
                    change.previous_edited.bits(),
                ],
            )
            .expect("restore");
    }
    let after: Vec<_> = ids.iter().map(|id| store.item(*id)).collect();
    assert_eq!(after, before);
}

#[test]
fn ids_that_are_gone_are_skipped() {
    let (mut store, ids) = dated_photos();
    let gone = MediaItemId::new(999).expect("id");

    let changed = store
        .change_capture_times(&[ids[0], gone], CaptureTimeChange::Year(2000))
        .expect("change");

    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, ids[0]);
    assert_eq!(
        store.change_capture_times(&[], CaptureTimeChange::Year(2000)),
        Ok(Vec::new())
    );
}

#[test]
fn a_year_set_on_thousands_of_items_is_one_quick_change() {
    let items: Vec<MediaItem> = (0..5000)
        .map(|index| photo(&format!("{index}.jpg"), Some(NOV_28_2026 + index * 60)))
        .collect();
    let (mut store, ids) = store_with(&items);

    let started = std::time::Instant::now();
    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Year(1990))
        .expect("change");
    let elapsed = started.elapsed();

    assert_eq!(changed.len(), 5000);
    let months = store.month_counts().expect("months");
    assert_eq!(months.len(), 2);
    assert_eq!((months[0].year, months[0].month), (1990, 12));
    // Generous for a debug build on a loaded machine; a release build
    // takes a few milliseconds.
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

/// `a.jpg` of [`shotwell_batch`] imported, its time set in Glister to
/// `set`, then imported again with Shotwell holding `shotwell`, read
/// first when `read`. The capture time that results.
fn reimported_after_a_change_in_glister(
    read: bool,
    set: LocalDateTime,
    shotwell: Option<LocalDateTime>,
) -> (Option<CaptureTime>, EditedFacts) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    if read {
        store
            .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
            .expect("read");
    }
    store
        .change_capture_times(&[a], CaptureTimeChange::Set(set))
        .expect("set in Glister");
    // Shotwell's time, as it stores it (the import reads it in UTC here).
    let mut again = shotwell_batch();
    again.items[0].item.captured = shotwell.map(|time| captured_at(time, None));
    again.items[0].exposure_time = shotwell.map(LocalDateTime::seconds);
    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("merge again");
    if !read {
        // Its first read, after the import, keeps it too.
        store
            .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
            .expect("read");
    }
    (
        item_of(&store, a).captured,
        store.edited_facts(a).expect("edited"),
    )
}

#[test]
fn a_time_set_in_glister_wins_over_a_shotwell_reimport() {
    let set = wall_clock(1990, 7, 14, 10, 0);
    let set_in_glister = EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);
    let unchanged = Some(LocalDateTime::from_seconds(NOV_28_2026));
    let corrected_since = Some(wall_clock(1985, 1, 1, 0, 0));
    let cleared_since = None;
    for read in [true, false] {
        for shotwell in [unchanged, corrected_since, cleared_since] {
            let (captured, edited) = reimported_after_a_change_in_glister(read, set, shotwell);
            // The file read had an offset: it stays with the time set.
            let offset = read.then_some(1);
            assert_eq!(
                captured,
                Some(captured_at(set, offset)),
                "read first: {read}, Shotwell: {shotwell:?}"
            );
            assert_eq!(edited, set_in_glister);
        }
    }
}

#[test]
fn a_time_corrected_in_shotwell_still_follows_shotwell() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&corrected_in_shotwell(), Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("read");
    assert!(
        !store
            .edited_facts(a)
            .expect("edited")
            .contains(EditedFacts::CAPTURE_TIME_IN_GLISTER)
    );

    let mut again = corrected_in_shotwell();
    let later = captured_at(wall_clock(1985, 1, 1, 0, 0), None);
    again.items[0].item.captured = Some(later);
    again.items[0].exposure_time = Some(later.local.seconds());
    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("merge again");

    assert_eq!(item_of(&store, a).captured, Some(later));
}

#[test]
fn hidden_items_stay_on_the_timeline_marked_and_report_what_changed() {
    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026 + DAY)),
        photo("b.jpg", Some(NOV_28_2026)),
        video("c.mp4", NOV_28_2026 + 2 * DAY),
    ]);
    let hidden = |store: &LibraryStore| -> Vec<bool> {
        let timeline = store.timeline().expect("timeline");
        ids.iter()
            .map(|id| {
                timeline
                    .iter()
                    .find(|entry| entry.id == *id)
                    .expect("on the timeline, hidden or not")
                    .hidden
            })
            .collect()
    };
    assert_eq!(hidden(&store), [false, false, false]);

    let mut changed = store.set_hidden(&ids[..2], true).expect("hide");

    changed.sort_unstable();
    assert_eq!(changed, [ids[0], ids[1]]);
    assert_eq!(hidden(&store), [true, true, false]);
    assert!(item_of(&store, ids[0]).hidden);
    // Hiding again changes nothing; showing again reports only those.
    assert_eq!(store.set_hidden(&ids[..1], true), Ok(Vec::new()));
    assert_eq!(store.set_hidden(&ids[1..], false), Ok(vec![ids[1]]));
    assert_eq!(hidden(&store), [true, false, false]);
    // The Trash keeps it, and gives it back.
    store.move_to_trash(&ids[..1], NOV_28_2026).expect("trash");
    assert!(store.trash().expect("trash")[0].hidden);
    store.restore_from_trash(&ids[..1]).expect("restore");
    assert_eq!(hidden(&store), [true, false, false]);
    // A gone item is skipped.
    assert_eq!(
        store.set_hidden(&[MediaItemId::new(999).expect("id")], true),
        Ok(Vec::new())
    );
}

#[test]
fn a_reimport_changes_hidden_only_where_shotwell_changed_it() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let hidden = |store: &LibraryStore| -> bool {
        store
            .connection
            .query_row(
                "SELECT hidden FROM media_items WHERE relative_path = CAST('a.jpg' AS BLOB)",
                [],
                |row| row.get(0),
            )
            .expect("hidden")
    };
    let set_in_glister = |store: &mut LibraryStore, on: bool| {
        let id = store.timeline().expect("timeline")[0].id;
        store.set_hidden(&[id], on).expect("set hidden");
    };
    let import = |store: &mut LibraryStore, shotwell_hidden: bool| {
        let mut batch = shotwell_batch();
        batch.items.truncate(1);
        batch.items[0].item.hidden = shotwell_hidden;
        store
            .merge_shotwell(&batch, Path::new("/shotwell"))
            .expect("merge");
    };
    // Hidden in Shotwell, hidden here.
    import(&mut store, true);
    assert!(hidden(&store));

    // Shown again in Glister, kept while Shotwell's state stays as it was.
    set_in_glister(&mut store, false);
    import(&mut store, true);
    assert!(!hidden(&store));
    // Shotwell's own change wins.
    set_in_glister(&mut store, true);
    import(&mut store, false);
    assert!(!hidden(&store));
    // Hidden in Glister, kept while Shotwell's state stays as it was.
    set_in_glister(&mut store, true);
    import(&mut store, false);
    assert!(hidden(&store));
}

#[test]
fn favourites_change_in_one_call_and_report_what_changed() {
    let mut already = photo("already.jpg", Some(NOV_28_2026));
    already.favourite = true;
    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026 + DAY)),
        already,
        photo("b.jpg", Some(NOV_28_2026 + 2 * DAY)),
    ]);
    let favourites = |store: &LibraryStore| -> Vec<bool> {
        let timeline = store.timeline().expect("timeline");
        ids.iter()
            .map(|id| {
                timeline
                    .iter()
                    .find(|entry| entry.id == *id)
                    .expect("entry")
                    .favourite
            })
            .collect()
    };

    let mut changed = store.set_favourite(&ids[..2], true).expect("favourite");

    // The one already a favourite did not change.
    assert_eq!(changed, [ids[0]]);
    assert_eq!(favourites(&store), [true, true, false]);
    changed = store.set_favourite(&ids, false).expect("not favourite");
    changed.sort_unstable();
    assert_eq!(changed, [ids[0], ids[1]]);
    assert_eq!(favourites(&store), [false, false, false]);
    // A gone item is skipped.
    assert_eq!(
        store.set_favourite(&[MediaItemId::new(999).expect("id")], true),
        Ok(Vec::new())
    );
}

fn album(name: &str) -> Album {
    Album {
        name: name.to_owned(),
        query: None,
    }
}

#[test]
fn an_album_holds_items_in_timeline_order_without_the_trash() {
    let mut trashed = photo("trashed.jpg", Some(NOV_28_2026 + 5 * DAY));
    trashed.trashed_at_unix = Some(NOV_28_2026 + 6 * DAY);
    let (mut store, ids) = store_with(&[
        photo("old.jpg", Some(NOV_28_2026)),
        photo("new.jpg", Some(NOV_28_2026 + 2 * DAY)),
        trashed,
        photo("outside.jpg", Some(NOV_28_2026 + DAY)),
    ]);

    let holiday = store
        .create_album(&album("holiday"), &ids[..3])
        .expect("create");
    let empty = store.create_album(&album("Empty"), &[]).expect("create");

    assert_eq!(store.album_items(holiday), Ok(vec![ids[1], ids[0]]));
    assert_eq!(store.album_items(empty), Ok(Vec::new()));
    assert_eq!(
        store.albums(),
        Ok(vec![
            AlbumSummary {
                id: empty,
                name: "Empty".to_owned(),
                query: None,
                item_count: 0,
            },
            AlbumSummary {
                id: holiday,
                name: "holiday".to_owned(),
                query: None,
                item_count: 2,
            },
        ])
    );
}

#[test]
fn adding_and_removing_report_the_items_that_changed() {
    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026)),
        photo("b.jpg", Some(NOV_28_2026 + DAY)),
        photo("c.jpg", Some(NOV_28_2026 + 2 * DAY)),
    ]);
    let id = store.create_album(&album("A"), &ids[..1]).expect("create");
    let gone = MediaItemId::new(999).expect("id");

    let mut added = store
        .add_to_album(id, &[ids[0], ids[1], ids[2], gone])
        .expect("add");
    added.sort_unstable();

    // Already in it, or gone from the library: not added.
    assert_eq!(added, [ids[1], ids[2]]);
    assert_eq!(store.album_items(id), Ok(vec![ids[2], ids[1], ids[0]]));
    let mut removed = store
        .remove_from_album(id, &[ids[0], ids[2], gone])
        .expect("remove");
    removed.sort_unstable();
    assert_eq!(removed, [ids[0], ids[2]]);
    assert_eq!(store.album_items(id), Ok(vec![ids[1]]));
    // The items stay in the library.
    assert_eq!(store.timeline().expect("timeline").len(), 3);
}

#[test]
fn deleting_an_album_keeps_its_items_and_its_id_is_never_reused() {
    let (mut store, ids) = store_with(&[photo("a.jpg", Some(NOV_28_2026))]);
    let first = store.create_album(&album("First"), &ids).expect("create");

    store.rename_album(first, "Renamed").expect("rename");
    assert_eq!(store.albums().expect("albums")[0].name, "Renamed");
    store.delete_album(first).expect("delete");

    assert_eq!(store.albums(), Ok(Vec::new()));
    assert!(store.item(ids[0]).expect("read").is_some());
    assert_eq!(store.timeline().expect("timeline").len(), 1);
    let second = store.create_album(&album("Second"), &[]).expect("create");
    assert_ne!(second, first);
    // A change to the deleted album fails and changes nothing.
    for result in [
        store.rename_album(first, "Again"),
        store.delete_album(first).map(|_| ()),
        store.add_to_album(first, &ids).map(|_| ()),
        store.remove_from_album(first, &ids).map(|_| ()),
    ] {
        assert_eq!(result, Err(StoreError::UnknownAlbum(first)));
    }
    assert_eq!(store.album_items(second), Ok(Vec::new()));
}

#[test]
fn an_album_needs_a_name_and_a_failed_creation_stores_nothing() {
    let (mut store, ids) = store_with(&[photo("a.jpg", Some(NOV_28_2026))]);

    assert!(matches!(
        store.create_album(&album(""), &ids),
        Err(StoreError::Database(_))
    ));
    assert_eq!(store.albums(), Ok(Vec::new()));
    let id = store.create_album(&album("A"), &ids).expect("create");
    assert!(matches!(
        store.rename_album(id, ""),
        Err(StoreError::Database(_))
    ));
    assert_eq!(store.albums().expect("albums")[0].name, "A");
}

fn smart_album(name: &str, query: &str) -> Album {
    Album {
        name: name.to_owned(),
        query: Some(query.to_owned()),
    }
}

/// What `album` holds now, sorted: a smart album's come in no order.
fn held(store: &LibraryStore, album: AlbumId) -> Vec<MediaItemId> {
    let mut items = store.album_items(album).expect("the album's items");
    items.sort_unstable();
    items
}

#[test]
fn a_smart_album_saves_its_search_and_follows_the_library() {
    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026)),
        photo("b.jpg", Some(NOV_28_2026 + DAY)),
        photo("c.jpg", Some(NOV_28_2026 + 2 * DAY)),
    ]);
    let beach = store
        .create_album(&smart_album("By the sea", "beach"), &ids)
        .expect("save");

    // It takes no item by hand, at creation or later.
    assert_eq!(held(&store, beach), Vec::new());
    assert_eq!(store.add_to_album(beach, &ids), Ok(Vec::new()));
    assert_eq!(store.remove_from_album(beach, &ids), Ok(Vec::new()));
    assert_eq!(
        store.albums(),
        Ok(vec![AlbumSummary {
            id: beach,
            name: "By the sea".to_owned(),
            query: Some("beach".to_owned()),
            item_count: 0,
        }])
    );

    // What it holds is what its search finds now.
    let tag = store
        .create_tag(
            &Tag {
                name: "Beach".to_owned(),
                parent: None,
            },
            &ids[..2],
        )
        .expect("tag");
    assert_eq!(held(&store, beach), ids[..2]);
    store.remove_tag(tag, &[ids[0]]).expect("untag");
    store
        .connection
        .execute(
            "UPDATE media_items SET title = 'Beach day' WHERE id = ?1",
            [ids[2].get()],
        )
        .expect("title");
    assert_eq!(held(&store, beach), [ids[1], ids[2]]);
    store.move_to_trash(&[ids[1]], NOV_28_2026).expect("trash");
    assert_eq!(held(&store, beach), [ids[2]]);
    // Hand albums keep their own items.
    let hand = store
        .create_album(&album("Hand"), &ids[..1])
        .expect("create");
    assert_eq!(held(&store, hand), [ids[0]]);
}

#[test]
fn a_smart_album_is_renamed_and_deleted_without_its_items_and_comes_back() {
    let (mut store, ids) = store_with(&[
        photo("beach.jpg", Some(NOV_28_2026)),
        photo("city.jpg", Some(NOV_28_2026 + DAY)),
    ]);
    let beach = store
        .create_album(&smart_album("Beach", "beach"), &[])
        .expect("save");
    assert_eq!(held(&store, beach), [ids[0]]);

    store.rename_album(beach, "Seaside").expect("rename");
    assert_eq!(store.albums().expect("albums")[0].name, "Seaside");
    assert_eq!(held(&store, beach), [ids[0]], "the search stays");

    assert_eq!(store.delete_album(beach), Ok(Vec::new()));
    assert_eq!(store.albums(), Ok(Vec::new()));
    assert_eq!(store.timeline().expect("timeline").len(), 2);
    store
        .restore_album(beach, &smart_album("Seaside", "beach"), &[])
        .expect("restore");
    assert_eq!(
        store.albums().expect("albums")[0].query.as_deref(),
        Some("beach")
    );
    assert_eq!(held(&store, beach), [ids[0]]);

    assert!(matches!(
        store.create_album(&smart_album("Empty", ""), &[]),
        Err(StoreError::Database(_))
    ));
}

/// The capture time `due` is to write.
fn to_write(due: &SidecarDue) -> CaptureTime {
    due.wanted.captured.expect("a write, not a removal")
}

/// Sidecar values holding `captured` alone.
fn dated(captured: CaptureTime) -> SidecarValues {
    SidecarValues {
        captured: Some(captured),
        ..SidecarValues::default()
    }
}

#[test]
fn edited_capture_times_are_due_in_sidecars_until_written() {
    let (mut store, ids) = dated_photos();
    assert_eq!(store.sidecars_due().expect("due"), []);
    let time = wall_clock(1990, 7, 14, 10, 0);

    store
        .change_capture_times(&ids[..2], CaptureTimeChange::Set(time))
        .expect("change");

    let due = store.sidecars_due().expect("due");
    assert_eq!(
        due,
        [
            SidecarDue {
                id: ids[0],
                path: RelativePath::new("tokyo.jpg").expect("path"),
                pixel_size: PixelSize::new(4000, 3000),
                wanted: dated(captured_at(time, Some(9))),
                written: SidecarValues::default(),
            },
            SidecarDue {
                id: ids[1],
                path: RelativePath::new("scan.jpg").expect("path"),
                pixel_size: PixelSize::new(4000, 3000),
                wanted: dated(captured_at(time, None)),
                written: SidecarValues::default(),
            },
        ]
    );

    // Written, then changed again before the second write is recorded.
    store
        .record_sidecars(&[
            (ids[0], due[0].wanted.clone()),
            (ids[1], due[1].wanted.clone()),
        ])
        .expect("record");
    assert_eq!(store.sidecars_due().expect("due"), []);
    store
        .change_capture_times(
            &ids[1..2],
            CaptureTimeChange::Shift {
                reference: ids[1],
                to: wall_clock(1990, 7, 14, 10, 1),
            },
        )
        .expect("change");
    store
        .record_sidecars(&[(ids[1], due[1].wanted.clone())])
        .expect("record the older write");

    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, ids[1]);
    assert_eq!(
        to_write(&due[0]),
        captured_at(wall_clock(1990, 7, 14, 10, 1), None)
    );
}

#[test]
fn a_capture_time_corrected_in_shotwell_is_due_in_its_sidecar() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&corrected_in_shotwell(), Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    assert_eq!(store.sidecars_due().expect("due"), []);

    // The file holds another time: Shotwell's is the user's correction.
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("first read");

    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, a);
    assert_eq!(Some(to_write(&due[0])), item_of(&store, a).captured);
}

#[test]
fn a_date_from_the_sidecar_survives_a_lost_database_and_a_shotwell_import() {
    // A new library, the old database lost: Shotwell's items come first.
    let mut store = LibraryStore::open_in_memory().expect("store");
    let batch = corrected_in_shotwell();
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    // The sidecar holds the date the user set in Glister before.
    let set_before = captured_at(wall_clock(1990, 7, 14, 10, 0), None);
    let facts = FileFacts {
        sidecar_captured: Some(set_before),
        ..read_facts()
    };

    store
        .record_file_facts(&[(a, facts)], &TimeZone::UTC)
        .expect("first read");

    let set_in_glister = EditedFacts::CAPTURE_TIME.union(EditedFacts::CAPTURE_TIME_IN_GLISTER);
    assert_eq!(item_of(&store, a).captured, Some(set_before));
    assert!(
        store
            .edited_facts(a)
            .expect("edited")
            .contains(set_in_glister)
    );
    // The sidecar holds it already.
    assert_eq!(store.sidecars_due().expect("due"), []);
    // Importing from Shotwell again keeps it.
    store
        .merge_shotwell(&batch, Path::new("/shotwell"))
        .expect("merge again");
    assert_eq!(item_of(&store, a).captured, Some(set_before));
}

#[test]
fn a_sidecar_equal_to_the_file_is_no_edit_and_a_date_set_in_glister_wins() {
    let (mut store, ids) = dated_photos();
    let file = captured_at(wall_clock(2012, 3, 12, 18, 30), Some(9));
    let same = FileFacts {
        captured: Some(file),
        sidecar_captured: Some(captured_at(file.local, None)),
        ..FileFacts::default()
    };
    store
        .record_file_facts(&[(ids[0], same)], &TimeZone::UTC)
        .expect("read");
    assert_eq!(item_of(&store, ids[0]).captured, Some(file));
    assert_eq!(store.edited_facts(ids[0]), Ok(EditedFacts::empty()));

    // A date set in Glister, not yet written, beats an older sidecar.
    let set = wall_clock(1990, 1, 1, 0, 0);
    store
        .change_capture_times(&ids[1..2], CaptureTimeChange::Set(set))
        .expect("change");
    let stale = FileFacts {
        sidecar_captured: Some(captured_at(wall_clock(1985, 1, 1, 0, 0), None)),
        ..FileFacts::default()
    };
    store
        .record_file_facts(&[(ids[1], stale)], &TimeZone::UTC)
        .expect("read");
    assert_eq!(
        item_of(&store, ids[1]).captured,
        Some(captured_at(set, None))
    );
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(to_write(&due[0]), captured_at(set, None));
}

#[test]
fn a_sidecar_glister_wrote_never_overrides_a_newer_shotwell_correction() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&corrected_in_shotwell(), Path::new("/shotwell"))
        .expect("merge");
    let a = path_id(&store, "a.jpg");
    store
        .record_file_facts(&[(a, read_facts())], &TimeZone::UTC)
        .expect("first read");
    // Glister mirrored Shotwell's correction to the sidecar.
    let mirrored = to_write(&store.sidecars_due().expect("due")[0]);
    store
        .record_sidecars(&[(a, dated(mirrored))])
        .expect("record the write");

    // The user corrects the time again in Shotwell, and imports it.
    let corrected_again = NOV_28_2026 - 2 * 365 * DAY;
    let mut again = corrected_in_shotwell();
    again.items[0].exposure_time = Some(corrected_again);
    again.items[0].item.captured = Some(CaptureTime {
        local: LocalDateTime::from_seconds(corrected_again),
        utc_offset: None,
    });
    store
        .merge_shotwell(&again, Path::new("/shotwell"))
        .expect("merge again");
    assert!(
        store
            .unread_files()
            .expect("unread")
            .iter()
            .any(|file| file.id == a)
    );

    // The file is compared again, its sidecar still holding the old time.
    let stale = FileFacts {
        sidecar_captured: Some(mirrored),
        ..read_facts()
    };
    store
        .record_file_facts(&[(a, stale)], &TimeZone::UTC)
        .expect("read again");

    let newer = again.items[0].item.captured;
    assert_eq!(item_of(&store, a).captured, newer);
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(Some(to_write(&due[0])), newer);
}

/// Deletes `items` for good, as emptying the Trash does.
fn delete_for_good(store: &mut LibraryStore, items: &[MediaItemId]) {
    store.move_to_trash(items, NOV_28_2026).expect("trash");
    let deleted = store.delete_from_trash(items, |_, _| true).expect("delete");
    assert_eq!(deleted.len(), items.len());
}

fn item_count(store: &LibraryStore) -> i64 {
    store
        .connection
        .query_row("SELECT COUNT(*) FROM media_items", [], |row| row.get(0))
        .expect("count")
}

#[test]
fn restoring_capture_times_puts_each_item_back_exactly_then_forward_again() {
    let (mut store, ids) = dated_photos();
    // One time already corrected in Shotwell, besides its location, with
    // a newer build's bit.
    let newer_bit = EditedFacts::from_bits(1 << 20);
    let marks = EditedFacts::CAPTURE_TIME
        .union(EditedFacts::LOCATION)
        .union(newer_bit);
    store
        .connection
        .execute(
            "UPDATE media_items SET edited = ?2 WHERE id = ?1",
            params![ids[1].get(), marks.bits()],
        )
        .expect("mark");
    let before: Vec<_> = ids.iter().map(|id| item_of(&store, *id)).collect();
    let edited_before: Vec<_> = ids.iter().map(|id| store.edited_facts(*id)).collect();

    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Year(1950))
        .expect("change");
    let after: Vec<_> = ids.iter().map(|id| item_of(&store, *id)).collect();
    let edited_after: Vec<_> = ids.iter().map(|id| store.edited_facts(*id)).collect();
    let undo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::before).collect();
    let redo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::after).collect();

    // Undone: as before, the undated item back on its import time.
    let mut restored = store.restore_capture_times(&undo).expect("undo");
    restored.sort_by_key(|(id, _)| ids.iter().position(|known| known == id));
    assert_eq!(
        restored,
        [
            (ids[0], wall_clock(2012, 3, 12, 18, 30)),
            (ids[1], wall_clock(2012, 3, 12, 9, 0)),
            (ids[2], wall_clock(2014, 6, 1, 12, 0)),
        ]
    );
    let items: Vec<_> = ids.iter().map(|id| item_of(&store, *id)).collect();
    let edited: Vec<_> = ids.iter().map(|id| store.edited_facts(*id)).collect();
    assert_eq!((items, edited), (before, edited_before));

    // Redone: as the change left them.
    assert_eq!(store.restore_capture_times(&redo).expect("redo").len(), 3);
    let items: Vec<_> = ids.iter().map(|id| item_of(&store, *id)).collect();
    let edited: Vec<_> = ids.iter().map(|id| store.edited_facts(*id)).collect();
    assert_eq!((items, edited), (after, edited_after));
}

#[test]
fn restoring_capture_times_skips_deleted_items_and_recreates_none() {
    let (mut store, ids) = dated_photos();
    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Year(1950))
        .expect("change");
    let undo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::before).collect();
    delete_for_good(&mut store, &ids[..2]);

    let restored = store.restore_capture_times(&undo).expect("undo");

    assert_eq!(restored, [(ids[2], wall_clock(2014, 6, 1, 12, 0))]);
    assert_eq!(item_count(&store), 1);
    assert_eq!(store.item(ids[0]), Ok(None));
    assert_eq!(store.restore_capture_times(&[]), Ok(Vec::new()));
}

#[test]
fn restoring_thousands_of_capture_times_is_one_quick_change() {
    let items: Vec<MediaItem> = (0..5000)
        .map(|index| photo(&format!("{index}.jpg"), Some(NOV_28_2026 + index * 60)))
        .collect();
    let (mut store, ids) = store_with(&items);
    let months_before = store.month_counts().expect("months");
    let changed = store
        .change_capture_times(&ids, CaptureTimeChange::Year(1990))
        .expect("change");
    let undo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::before).collect();

    let started = std::time::Instant::now();
    let restored = store.restore_capture_times(&undo).expect("undo");
    let elapsed = started.elapsed();

    assert_eq!(restored.len(), 5000);
    assert_eq!(store.month_counts(), Ok(months_before));
    assert_eq!(store.edit_counts().expect("counts").capture_time, 0);
    // Generous for a debug build on a loaded machine.
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

/// The indexer read `ids`' files, which agree with the library's dates.
fn files_read(store: &mut LibraryStore, ids: &[MediaItemId]) {
    let facts: Vec<(MediaItemId, FileFacts)> = ids
        .iter()
        .map(|id| {
            let facts = FileFacts {
                captured: item_of(store, *id).captured,
                ..FileFacts::default()
            };
            (*id, facts)
        })
        .collect();
    store
        .record_file_facts(&facts, &TimeZone::UTC)
        .expect("read");
}

#[test]
fn an_undone_capture_time_comes_back_out_of_its_sidecar() {
    let (mut store, ids) = dated_photos();
    files_read(&mut store, &ids);
    let time = wall_clock(1990, 7, 14, 10, 0);
    let changed = store
        .change_capture_times(&ids[..2], CaptureTimeChange::Set(time))
        .expect("change");
    let undo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::before).collect();
    let redo: Vec<CaptureTimeState> = changed.iter().map(CaptureTimeChanged::after).collect();
    // Only the first sidecar was written before the undo.
    let written = captured_at(time, Some(9));
    store
        .record_sidecars(&[(ids[0], dated(written))])
        .expect("record");

    store.restore_capture_times(&undo).expect("undo");

    // The first sidecar is to lose the date written there; the second
    // never held one.
    assert_eq!(
        store.sidecars_due().expect("due"),
        [SidecarDue {
            id: ids[0],
            path: RelativePath::new("tokyo.jpg").expect("path"),
            pixel_size: PixelSize::new(4000, 3000),
            wanted: SidecarValues::default(),
            written: dated(written),
        }]
    );
    store
        .record_sidecars(&[(ids[0], SidecarValues::default())])
        .expect("record");
    assert_eq!(store.sidecars_due().expect("due"), []);

    // Redone, both are due again.
    store.restore_capture_times(&redo).expect("redo");
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 2);
    assert_eq!(to_write(&due[0]), written);
}

#[test]
fn a_sidecar_waits_for_its_file_to_be_read_before_losing_its_date() {
    let (mut store, ids) = dated_photos();
    let time = wall_clock(1990, 7, 14, 10, 0);
    let changed = store
        .change_capture_times(&ids[..1], CaptureTimeChange::Set(time))
        .expect("change");
    let written = captured_at(time, Some(9));
    store
        .record_sidecars(&[(ids[0], dated(written))])
        .expect("record");
    store
        .restore_capture_times(&[changed[0].before()])
        .expect("undo");

    // Not read yet (as after a Shotwell import): reading may bring an
    // edit back, so nothing is due.
    assert_eq!(store.sidecars_due().expect("due"), []);
    files_read(&mut store, &ids[..1]);
    assert_eq!(
        store.sidecars_due().expect("due"),
        [SidecarDue {
            id: ids[0],
            path: RelativePath::new("tokyo.jpg").expect("path"),
            pixel_size: PixelSize::new(4000, 3000),
            wanted: SidecarValues::default(),
            written: dated(written),
        }]
    );
}

#[test]
fn undoing_back_to_an_earlier_edit_rewrites_the_sidecar() {
    let (mut store, ids) = dated_photos();
    files_read(&mut store, &ids);
    let first = wall_clock(1990, 7, 14, 10, 0);
    store
        .change_capture_times(&ids[1..2], CaptureTimeChange::Set(first))
        .expect("first change");
    store
        .record_sidecars(&[(ids[1], dated(captured_at(first, None)))])
        .expect("record");
    let second = store
        .change_capture_times(
            &ids[1..2],
            CaptureTimeChange::Set(wall_clock(1991, 1, 1, 0, 0)),
        )
        .expect("second change");
    let second_time = captured_at(wall_clock(1991, 1, 1, 0, 0), None);
    store
        .record_sidecars(&[(ids[1], dated(second_time))])
        .expect("record");

    store
        .restore_capture_times(&[second[0].before()])
        .expect("undo");

    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].wanted, dated(captured_at(first, None)));
}

#[test]
fn a_deleted_album_comes_back_with_its_id_and_the_items_still_there() {
    let items: Vec<MediaItem> = (0..4)
        .map(|index| photo(&format!("{index}.jpg"), Some(NOV_28_2026 + index)))
        .collect();
    let (mut store, ids) = store_with(&items);
    let trip = store.create_album(&album("Trip"), &ids).expect("create");
    let other = store
        .create_album(&album("Other"), &ids[..1])
        .expect("create");
    store.move_to_trash(&ids[3..], NOV_28_2026).expect("trash");

    let mut held = store.delete_album(trip).expect("delete");
    held.sort_unstable();
    // The item in the Trash was in it too.
    assert_eq!(held, ids);
    assert_eq!(store.album_items(other), Ok(vec![ids[0]]));
    delete_for_good(&mut store, &ids[2..3]);

    let mut restored = store
        .restore_album(trip, &album("Trip"), &held)
        .expect("restore");

    restored.sort_unstable();
    assert_eq!(restored, [ids[0], ids[1], ids[3]]);
    assert_eq!(store.album_items(trip), Ok(vec![ids[1], ids[0]]));
    store.restore_from_trash(&ids[3..]).expect("restore");
    assert_eq!(store.album_items(trip), Ok(vec![ids[3], ids[1], ids[0]]));
    assert_eq!(item_count(&store), 3);
    // Restored once only; a new album still gets a new id.
    assert!(store.restore_album(trip, &album("Trip"), &[]).is_err());
    let names: Vec<String> = store
        .albums()
        .expect("albums")
        .into_iter()
        .map(|album| album.name)
        .collect();
    assert_eq!(names, ["Other", "Trip"]);
    let new = store.create_album(&album("New"), &[]).expect("create");
    assert!(new.get() > other.get());
}

/// `count` photos with the title and comment a Shotwell import gave them,
/// which their files lack: each is the user's edit, read and marked so.
fn titled_photos(count: usize) -> (LibraryStore, Vec<MediaItemId>) {
    let items: Vec<MediaItem> = (0..count)
        .map(|index| {
            let mut item = photo(&format!("{index}.jpg"), Some(NOV_28_2026));
            item.title = Some(format!("Harbour {index}"));
            item.comment = Some("Boats at dusk".to_owned());
            item
        })
        .collect();
    let (mut store, ids) = store_with(&items);
    files_read(&mut store, &ids);
    let edited = store.edited_facts(ids[0]).expect("edited");
    assert!(edited.contains(EditedFacts::TITLE.union(EditedFacts::COMMENT)));
    (store, ids)
}

fn untagged(name: &str) -> Tag {
    Tag {
        name: name.to_owned(),
        parent: None,
    }
}

#[test]
fn titles_and_comments_are_due_only_once_the_user_changes_the_item() {
    let (mut store, ids) = titled_photos(3);
    // No backfill: edited titles and comments alone write nothing.
    assert_eq!(store.sidecars_due(), Ok(Vec::new()));
    assert_eq!(store.keywords_due(), Ok(Vec::new()));

    // A date changed, a tag added: those items' sidecars carry all their
    // mirrored values.
    let time = wall_clock(1990, 7, 14, 10, 0);
    store
        .change_capture_times(&ids[..1], CaptureTimeChange::Set(time))
        .expect("date");
    store
        .create_tag(&untagged("Trip"), &ids[1..2])
        .expect("tag");

    let due = store.sidecars_due().expect("due");
    assert_eq!(
        due,
        [
            SidecarDue {
                id: ids[0],
                path: RelativePath::new("0.jpg").expect("path"),
                pixel_size: PixelSize::new(4000, 3000),
                wanted: SidecarValues {
                    captured: Some(captured_at(time, None)),
                    title: Some("Harbour 0".to_owned()),
                    comment: Some("Boats at dusk".to_owned()),
                    orientation: None,
                    transformations: None,
                },
                written: SidecarValues::default(),
            },
            SidecarDue {
                id: ids[1],
                path: RelativePath::new("1.jpg").expect("path"),
                pixel_size: PixelSize::new(4000, 3000),
                wanted: SidecarValues {
                    captured: None,
                    title: Some("Harbour 1".to_owned()),
                    comment: Some("Boats at dusk".to_owned()),
                    orientation: None,
                    transformations: None,
                },
                written: SidecarValues::default(),
            },
        ]
    );
    let keywords: Vec<_> = store
        .keywords_due()
        .expect("keywords")
        .into_iter()
        .map(|due| (due.id, due.wanted.names))
        .collect();
    assert_eq!(keywords, [(ids[1], vec!["Trip".to_owned()])]);

    let written: Vec<_> = due.iter().map(|due| (due.id, due.wanted.clone())).collect();
    store.record_sidecars(&written).expect("recorded");
    assert_eq!(store.sidecars_due(), Ok(Vec::new()));
    // The untouched item never was.
    assert!(
        store
            .sidecars_due()
            .expect("due")
            .iter()
            .all(|due| due.id != ids[2])
    );
}

#[test]
fn a_title_or_comment_no_longer_edited_comes_back_out_of_the_sidecar() {
    let (mut store, ids) = titled_photos(1);
    store.create_tag(&untagged("Trip"), &ids).expect("tag");
    let due = store.sidecars_due().expect("due");
    store
        .record_sidecars(&[(ids[0], due[0].wanted.clone())])
        .expect("recorded");

    // As a Shotwell import that cleared the title leaves it, and one that
    // brought the file's comment back.
    store
        .connection
        .execute(
            "UPDATE media_items SET title = NULL, edited = edited & ~?2 WHERE id = ?1",
            params![ids[0].get(), EditedFacts::COMMENT.bits()],
        )
        .expect("cleared");

    assert_eq!(
        store.sidecars_due().expect("due"),
        [SidecarDue {
            id: ids[0],
            path: RelativePath::new("0.jpg").expect("path"),
            pixel_size: PixelSize::new(4000, 3000),
            wanted: SidecarValues::default(),
            written: SidecarValues {
                captured: None,
                title: Some("Harbour 0".to_owned()),
                comment: Some("Boats at dusk".to_owned()),
                orientation: None,
                transformations: None,
            },
        }]
    );
    store
        .record_sidecars(&[(ids[0], SidecarValues::default())])
        .expect("recorded");
    assert_eq!(store.sidecars_due(), Ok(Vec::new()));
}

#[test]
fn a_title_and_comment_from_the_sidecar_survive_a_lost_database() {
    // A new library: the item's file has no title, its sidecar has the
    // one the user set before the database was lost.
    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026)),
        photo("b.jpg", Some(NOV_28_2026)),
        photo("c.jpg", Some(NOV_28_2026)),
    ]);
    let title = "<b> & \"quoted\" \u{1F305}\nsecond line".to_owned();
    // The files' dates agree with the library's.
    let captured = Some(captured_at(LocalDateTime::from_seconds(NOV_28_2026), None));
    let from_sidecar = FileFacts {
        captured,
        sidecar_title: Some(title.clone()),
        sidecar_comment: Some("Boats".to_owned()),
        ..FileFacts::default()
    };
    // The file says the same: no edit.
    let same_as_file = FileFacts {
        captured,
        title: Some("Harbour".to_owned()),
        sidecar_title: Some(" Harbour".to_owned()),
        ..FileFacts::default()
    };
    store
        .record_file_facts(
            &[(ids[0], from_sidecar.clone()), (ids[1], same_as_file)],
            &TimeZone::UTC,
        )
        .expect("read");

    let item = item_of(&store, ids[0]);
    assert_eq!(
        (item.title.as_deref(), item.comment.as_deref()),
        (Some(title.as_str()), Some("Boats"))
    );
    assert!(
        store
            .edited_facts(ids[0])
            .expect("edited")
            .contains(EditedFacts::TITLE.union(EditedFacts::COMMENT))
    );
    assert_eq!(item_of(&store, ids[1]).title.as_deref(), Some("Harbour"));
    assert!(
        !store
            .edited_facts(ids[1])
            .expect("edited")
            .contains(EditedFacts::TITLE)
    );
    // Read, it writes nothing until the user changes the item.
    assert_eq!(store.sidecars_due(), Ok(Vec::new()));

    // An edit the library holds stays.
    store
        .connection
        .execute(
            "UPDATE media_items SET title = 'Kept', edited = edited | ?2 WHERE id = ?1",
            params![ids[2].get(), EditedFacts::TITLE.bits()],
        )
        .expect("edited");
    store
        .record_file_facts(&[(ids[2], from_sidecar)], &TimeZone::UTC)
        .expect("read");
    assert_eq!(item_of(&store, ids[2]).title.as_deref(), Some("Kept"));

    // Changed, the item's sidecar is to hold what it already does.
    store.create_tag(&untagged("Trip"), &ids[..1]).expect("tag");
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].wanted.title, Some(title));
    assert_eq!(due[0].wanted.comment.as_deref(), Some("Boats"));
}

#[test]
fn a_title_glister_wrote_is_no_newer_value_when_read_back() {
    let (mut store, ids) = titled_photos(1);
    store.create_tag(&untagged("Trip"), &ids).expect("tag");
    let written = store.sidecars_due().expect("due")[0].wanted.clone();
    store
        .record_sidecars(&[(ids[0], written.clone())])
        .expect("recorded");
    // The title is no longer an edit: the file now says another one.
    store
        .connection
        .execute(
            "UPDATE media_items SET title = 'Quay', edited = edited & ~?2 WHERE id = ?1",
            params![ids[0].get(), EditedFacts::TITLE.bits()],
        )
        .expect("not edited");

    let stale = FileFacts {
        title: Some("Quay".to_owned()),
        sidecar_title: written.title,
        ..FileFacts::default()
    };
    store
        .record_file_facts(&[(ids[0], stale)], &TimeZone::UTC)
        .expect("read again");

    assert_eq!(item_of(&store, ids[0]).title.as_deref(), Some("Quay"));
    let due = store.sidecars_due().expect("due");
    assert_eq!(due[0].wanted.title, None, "Glister's title comes out");
}

#[test]
fn tagging_thousands_of_items_marks_them_in_one_quick_change() {
    let (mut store, ids) = titled_photos(5000);

    let started = std::time::Instant::now();
    store.create_tag(&untagged("Trip"), &ids).expect("tag");
    let elapsed = started.elapsed();

    assert_eq!(store.sidecars_due().map(|due| due.len()), Ok(5000));
    assert_eq!(store.keywords_due().map(|due| due.len()), Ok(5000));
    // Generous for a debug build on a loaded machine.
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn a_rotation_turns_photos_only_and_is_put_back_exactly() {
    use crate::OrientationState;
    use glister_domain::QuarterTurn;

    let (mut store, ids) = store_with(&[
        photo("a.jpg", Some(NOV_28_2026)),
        video("b.mp4", NOV_28_2026),
    ]);
    let (photo, video) = (ids[0], ids[1]);
    let orientation =
        |store: &LibraryStore, id| store.item(id).expect("read").expect("item").orientation;
    let (photo_before, video_before) = (orientation(&store, photo), orientation(&store, video));
    let missing = MediaItemId::new(9_999).expect("id");
    assert!(store.edited_photos().expect("edited").is_empty());

    let changed = store
        .rotate(&[photo, video, missing], QuarterTurn::Clockwise, &[])
        .expect("rotate");
    assert_eq!(changed.len(), 1, "the photo alone");
    let change = changed[0];
    assert_eq!(change.before.id, photo);
    assert_eq!(change.before.orientation, photo_before);
    assert_eq!(change.before.edited, EditedFacts::empty());
    assert_eq!(
        change.after.orientation,
        photo_before.turned(QuarterTurn::Clockwise)
    );
    assert_eq!(change.after.edited, EditedFacts::ORIENTATION);
    assert_eq!(orientation(&store, photo), change.after.orientation);
    assert_eq!(orientation(&store, video), video_before);
    // Shown as the library says from now on, without any Shotwell edit.
    let edited = store.edited_photos().expect("edited");
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0].item, photo);
    assert_eq!(edited[0].transformations, "");
    assert_eq!(edited[0].orientation, change.after.orientation);

    // Left again: where it was, still the user's.
    let back = store
        .rotate(&[photo], QuarterTurn::CounterClockwise, &[])
        .expect("rotate back");
    assert_eq!(back[0].before, change.after);
    assert_eq!(back[0].after.orientation, photo_before);
    assert_eq!(back[0].after.edited, EditedFacts::ORIENTATION);

    // Undone: as before the first rotation, the mark gone.
    let gone = OrientationState {
        id: missing,
        ..change.before
    };
    let restored = store
        .restore_orientations(&[change.before, gone])
        .expect("restore");
    assert_eq!(
        restored,
        vec![OrientationChanged {
            before: back[0].after,
            after: change.before
        }]
    );
    assert_eq!(orientation(&store, photo), photo_before);
    assert!(store.edited_photos().expect("edited").is_empty());

    // Redone.
    let restored = store
        .restore_orientations(&[change.after])
        .expect("restore");
    assert_eq!(
        restored,
        vec![OrientationChanged {
            before: change.before,
            after: change.after
        }]
    );
    assert_eq!(orientation(&store, photo), change.after.orientation);
}

#[test]
fn a_shotwell_orientation_that_is_not_the_files_is_a_rotation() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut batch = shotwell_batch();
    // Shotwell shows a.jpg upside down and b.jpg, which has edits, on its
    // side; both files state a quarter turn.
    batch.items[0].item.orientation = Orientation::Rotate180;
    batch.items[1].item.orientation = Orientation::Rotate90;
    let root = Path::new("/shotwell");
    store.merge_shotwell(&batch, root).expect("merge");
    let (a, b) = (path_id(&store, "a.jpg"), path_id(&store, "b.jpg"));
    let rotated = |store: &LibraryStore, id| {
        store
            .edited_facts(id)
            .expect("edited")
            .contains(EditedFacts::ORIENTATION)
    };
    let shown = |store: &LibraryStore, id| store.item(id).expect("read").expect("item").orientation;

    let file = FileFacts {
        orientation: Some(Orientation::Rotate90),
        ..read_facts()
    };
    store
        .record_file_facts(&[(a, file.clone()), (b, file)], &TimeZone::UTC)
        .expect("record");

    // Rotated in Shotwell: marked, and shown as Shotwell showed it.
    assert!(rotated(&store, a));
    assert_eq!(shown(&store, a), Orientation::Rotate180);
    let edited = store.edited_photos().expect("edited photos");
    let of_a = edited.iter().find(|photo| photo.item == a).expect("a.jpg");
    assert!(of_a.turned);
    assert_eq!(of_a.orientation, Orientation::Rotate180);
    // Shown as its file says: nothing to mark.
    assert!(!rotated(&store, b));
    assert_eq!(shown(&store, b), Orientation::Rotate90);
}

#[test]
fn only_a_first_read_tells_a_rotation_made_in_shotwell() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut batch = shotwell_batch();
    batch.items[0].item.orientation = Orientation::Rotate90;
    let root = Path::new("/shotwell");
    store.merge_shotwell(&batch, root).expect("merge");
    let a = path_id(&store, "a.jpg");
    let file = FileFacts {
        orientation: Some(Orientation::Rotate90),
        ..read_facts()
    };
    store
        .record_file_facts(&[(a, file.clone())], &TimeZone::UTC)
        .expect("record");

    // Shotwell's orientation changed since.
    batch.items[0].item.orientation = Orientation::Rotate180;
    store.merge_shotwell(&batch, root).expect("merge again");
    store
        .record_file_facts(&[(a, file)], &TimeZone::UTC)
        .expect("record again");

    assert!(
        !store
            .edited_facts(a)
            .expect("edited")
            .contains(EditedFacts::ORIENTATION)
    );
}

#[test]
fn a_rotation_survives_reading_the_file_and_a_shotwell_import() {
    use glister_domain::QuarterTurn;

    let mut store = LibraryStore::open_in_memory().expect("store");
    let batch = shotwell_batch();
    let root = Path::new("/shotwell");
    store.merge_shotwell(&batch, root).expect("merge");
    let id = path_id(&store, "a.jpg");
    let rotated = store
        .rotate(&[id], QuarterTurn::Clockwise, &[])
        .expect("rotate")[0]
        .after
        .orientation;
    let shown = |store: &LibraryStore| store.item(id).expect("read").expect("item").orientation;

    // Shotwell still holds the orientation it had.
    store.merge_shotwell(&batch, root).expect("merge again");
    assert_eq!(shown(&store), rotated);
    // The file says another one.
    let facts = FileFacts {
        orientation: Some(Orientation::Rotate180),
        ..read_facts()
    };
    store
        .record_file_facts(&[(id, facts)], &TimeZone::UTC)
        .expect("record");
    assert_eq!(shown(&store), rotated);
}

#[test]
fn a_sidecar_orientation_that_differs_from_the_files_is_the_users() {
    let (mut store, ids) = store_with(&[photo("a.jpg", Some(NOV_28_2026)), photo("b.jpg", None)]);
    let facts = |sidecar| FileFacts {
        orientation: Some(Orientation::Rotate90),
        sidecar_orientation: sidecar,
        ..read_facts()
    };
    store
        .record_file_facts(
            &[
                (ids[0], facts(Some(Orientation::Rotate180))),
                (ids[1], facts(Some(Orientation::Rotate90))),
            ],
            &TimeZone::UTC,
        )
        .expect("record");
    let shown = |store: &LibraryStore, id| store.item(id).expect("read").expect("item").orientation;
    assert_eq!(shown(&store, ids[0]), Orientation::Rotate180);
    assert_eq!(shown(&store, ids[1]), Orientation::Rotate90);
    // The first alone is shown as the library says, and its sidecar holds
    // that already: none is due.
    let edited = store.edited_photos().expect("edited");
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0].item, ids[0]);
    assert!(store.sidecars_due().expect("due").is_empty());
    // Read again, it stays.
    store
        .record_file_facts(
            &[(ids[0], facts(Some(Orientation::Rotate180)))],
            &TimeZone::UTC,
        )
        .expect("record");
    assert_eq!(shown(&store, ids[0]), Orientation::Rotate180);
}

#[test]
fn a_rotation_is_due_in_the_sidecar_until_written_and_leaves_it_once_undone() {
    use glister_domain::QuarterTurn;

    let (mut store, ids) = store_with(&[photo("a.jpg", Some(NOV_28_2026))]);
    // Read: an unread item's sidecar waits for its file.
    store
        .record_file_facts(&[(ids[0], read_facts())], &TimeZone::UTC)
        .expect("record");
    assert!(store.sidecars_due().expect("due").is_empty());
    let change = store
        .rotate(&ids, QuarterTurn::Clockwise, &[])
        .expect("rotate")[0];
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].wanted.orientation, Some(change.after.orientation));
    assert_eq!(due[0].written.orientation, None);
    store
        .record_sidecars(&[(ids[0], due[0].wanted.clone())])
        .expect("record");
    assert!(store.sidecars_due().expect("due").is_empty());

    store
        .restore_orientations(&[change.before])
        .expect("restore");
    let due = store.sidecars_due().expect("due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].wanted.orientation, None);
    assert_eq!(due[0].written.orientation, Some(change.after.orientation));
}

#[test]
fn the_first_rotation_of_a_shotwell_photo_starts_from_what_is_shown() {
    use glister_domain::QuarterTurn;

    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .merge_shotwell(&shotwell_batch(), Path::new("/shotwell"))
        .expect("merge");
    let id = path_id(&store, "a.jpg");
    // Shotwell holds a rotation the file does not: the photo is shown
    // as its file says, upright.
    store
        .connection
        .execute(
            "UPDATE media_items SET orientation = 6 WHERE id = ?1",
            [id.get()],
        )
        .expect("shotwell's orientation");
    // Shotwell stores no edits as NULL, or as an empty text.
    let shown = store.shown_as_their_files(&[id]).expect("shown");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, id);
    store
        .connection
        .execute(
            "UPDATE shotwell_items SET transformations = '' WHERE item_id = ?1",
            [id.get()],
        )
        .expect("no edits");
    let shown = store.shown_as_their_files(&[id]).expect("shown");
    assert_eq!(shown.len(), 1);

    let change = store
        .rotate(&[id], QuarterTurn::Clockwise, &[(id, Orientation::Normal)])
        .expect("rotate")[0];

    // A quarter turn from upright, not from Shotwell's orientation.
    assert_eq!(change.after.orientation, Orientation::Rotate90);
    // Undoing puts back what the library held, shown as the file says.
    assert_eq!(change.before.orientation, Orientation::Rotate90);
    assert_eq!(change.before.edited, EditedFacts::empty());
    // From now on the library's orientation is the one shown.
    assert!(store.shown_as_their_files(&[id]).expect("shown").is_empty());
    let again = store
        .rotate(&[id], QuarterTurn::Clockwise, &[(id, Orientation::Normal)])
        .expect("rotate")[0];
    assert_eq!(again.after.orientation, Orientation::Rotate180);
}

#[test]
fn a_device_folder_mark_only_moves_forward() {
    let (mut store, _) = store_with(&[]);
    let (phone, card) = (
        "mtp://phone/DCIM/Camera".to_owned(),
        "uuid:1234:DCIM".to_owned(),
    );
    let keys = [phone.clone(), card.clone()];
    assert!(store.device_marks(&keys).expect("marks").is_empty());

    store
        .advance_device_marks(&[(phone.clone(), 2_000), (card.clone(), 500)])
        .expect("advance");
    store
        .advance_device_marks(&[(phone.clone(), 1_000)])
        .expect("advance");

    let marks = store.device_marks(&keys).expect("marks");
    assert_eq!(marks.get(&phone), Some(&2_000));
    assert_eq!(marks.get(&card), Some(&500));
}
