// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::path::PathBuf;

use glister_domain::{
    Album, CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath,
};

use super::*;

/// 2026-11-28 00:00:00 UTC.
const NOW: i64 = 1_795_824_000;

/// Photo `index`, at `index/index.jpg`, imported at second `index`: the
/// timeline lists them newest, so highest index, first.
fn photo(index: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{index}/{index}.jpg")).expect("relative path"),
        file_size: 1,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: index as i64,
        import_batch: index as i64,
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

/// A library of `count` photos, ids 1 to `count`.
fn library(count: u64) -> LibraryStore {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = (1..=count).map(photo).collect();
    store.insert_items(&items).expect("insert");
    store
}

fn id(index: i64) -> MediaItemId {
    MediaItemId::new(index).expect("positive")
}

fn ids(entries: StoreResult<Vec<TimelineEntry>>) -> Vec<i64> {
    entries
        .expect("entries")
        .iter()
        .map(|entry| entry.id.get())
        .collect()
}

fn sorted(mut items: Vec<MediaItemId>) -> Vec<i64> {
    items.sort_unstable();
    items.into_iter().map(MediaItemId::get).collect()
}

fn count(store: &LibraryStore, sql: &str) -> i64 {
    store
        .connection
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

fn trashed_at(store: &LibraryStore, item: i64) -> Option<i64> {
    store
        .connection
        .query_row(
            "SELECT trashed_at_unix FROM media_items WHERE id = ?1",
            [item],
            |row| row.get(0),
        )
        .expect("the item")
}

#[test]
fn moving_to_the_trash_and_restoring_report_what_changed() {
    let mut store = library(4);

    let moved = store
        .move_to_trash(&[id(1), id(3), id(9)], NOW)
        .expect("moved");
    assert_eq!(sorted(moved), [1, 3]);
    assert_eq!(trashed_at(&store, 1), Some(NOW));
    // Already in the Trash: its date stays.
    let again = store
        .move_to_trash(&[id(3), id(4)], NOW + 5)
        .expect("moved");
    assert_eq!(sorted(again), [4]);
    assert_eq!(trashed_at(&store, 3), Some(NOW));

    assert_eq!(ids(store.timeline()), [2]);
    assert_eq!(ids(store.trash()), [4, 3, 1]);

    let restored = store
        .restore_from_trash(&[id(2), id(3), id(4)])
        .expect("restored");
    assert_eq!(sorted(restored), [3, 4]);
    assert_eq!(trashed_at(&store, 3), None);
    assert_eq!(ids(store.timeline()), [4, 3, 2]);
    assert_eq!(ids(store.trash()), [1]);
}

#[test]
fn trashed_items_leave_albums_and_months_until_restored() {
    let mut store = library(3);
    let album = store
        .create_album(
            &Album {
                name: "Trip".to_owned(),
                query: None,
            },
            &[id(1), id(2)],
        )
        .expect("album");

    store.move_to_trash(&[id(1)], NOW).expect("moved");

    assert_eq!(store.album_items(album), Ok(vec![id(2)]));
    assert_eq!(store.albums().expect("albums")[0].item_count, 1);
    let photos: u32 = store
        .month_counts()
        .expect("months")
        .iter()
        .map(|month| month.photos)
        .sum();
    assert_eq!(photos, 2);

    store.restore_from_trash(&[id(1)]).expect("restored");
    assert_eq!(store.album_items(album), Ok(vec![id(2), id(1)]));
}

#[test]
fn deleting_from_the_trash_deletes_only_trashed_items_whose_file_is_gone() {
    let mut store = library(4);
    store
        .move_to_trash(&[id(1), id(2), id(3)], NOW)
        .expect("moved");
    let mut asked = Vec::new();

    // Item 2's file could not be deleted; item 4 is not in the Trash.
    let deleted = store
        .delete_from_trash(&[id(1), id(2), id(4)], |item, path| {
            asked.push((item.get(), path.to_path_buf()));
            item != id(2)
        })
        .expect("deleted");

    asked.sort();
    assert_eq!(
        asked,
        [(1, PathBuf::from("1/1.jpg")), (2, PathBuf::from("2/2.jpg"))]
    );
    assert_eq!(sorted(deleted), [1]);
    assert_eq!(store.item(id(1)), Ok(None));
    assert_eq!(ids(store.trash()), [3, 2]);
    assert_eq!(ids(store.timeline()), [4]);
}

#[test]
fn a_deleted_item_takes_its_faces_and_memberships_along() {
    let mut store = library(2);
    store
        .create_album(
            &Album {
                name: "Trip".to_owned(),
                query: None,
            },
            &[id(1), id(2)],
        )
        .expect("album");
    store
        .connection
        .execute_batch(
            "INSERT INTO tags (name) VALUES ('tag');
             INSERT INTO item_tags (tag_id, item_id) VALUES (1, 1), (1, 2);
             INSERT INTO events (name, key_item_id) VALUES ('event', 1);
             UPDATE media_items SET event_id = 1;
             INSERT INTO faces (id, item_id, x, y, width, height, origin, status)
                 VALUES (1, 1, 0.1, 0.1, 0.2, 0.2, 0, 0), (2, 2, 0.1, 0.1, 0.2, 0.2, 0, 0);
             INSERT INTO face_scans (item_id, embedder) VALUES (1, 'model'), (2, 'model');
             INSERT INTO shotwell_items (shotwell_kind, shotwell_id, item_id, shotwell_path,
                                         flags, rating)
                 VALUES (0, 7, 1, X'2F612E6A7067', 0, 0);",
        )
        .expect("organise");
    store.move_to_trash(&[id(1)], NOW).expect("moved");

    let deleted = store
        .delete_from_trash(&[id(1)], |_, _| true)
        .expect("deleted");

    assert_eq!(sorted(deleted), [1]);
    for (table, left) in [
        ("album_items", 1),
        ("item_tags", 1),
        ("faces", 1),
        ("face_scans", 1),
        ("events", 1),
        ("media_items", 1),
    ] {
        assert_eq!(
            count(&store, &format!("SELECT COUNT(*) FROM {table}")),
            left,
            "{table}"
        );
    }
    assert_eq!(
        count(&store, "SELECT COUNT(*) FROM faces WHERE item_id = 2"),
        1
    );
    // A later Shotwell import leaves it deleted.
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM shotwell_items WHERE item_id IS NULL"
        ),
        1
    );
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM events WHERE key_item_id IS NULL"
        ),
        1
    );
    assert_eq!(
        count(&store, "SELECT COUNT(*) FROM pragma_foreign_key_check"),
        0
    );
}

#[test]
fn a_stored_path_is_handed_over_as_stored_for_the_caller_to_refuse() {
    let mut store = library(1);
    // Written by hand: the store itself never stores such a path.
    store
        .connection
        .execute(
            "UPDATE media_items SET relative_path = CAST('../outside.jpg' AS BLOB), \
             trashed_at_unix = ?1",
            [NOW],
        )
        .expect("damage");
    let mut asked = Vec::new();

    let deleted = store
        .delete_from_trash(&[id(1)], |_, path| {
            asked.push(path.to_path_buf());
            false
        })
        .expect("nothing deleted");

    assert_eq!(asked, [PathBuf::from("../outside.jpg")]);
    assert!(deleted.is_empty());
    assert_eq!(count(&store, "SELECT COUNT(*) FROM media_items"), 1);
}

#[test]
fn the_trash_empties_itself_after_thirty_days_by_the_stored_date() {
    let mut store = library(4);
    let thirty_days_ago = NOW - TRASH_RETENTION_SECONDS;
    store
        .move_to_trash(&[id(1)], thirty_days_ago)
        .expect("moved");
    store
        .move_to_trash(&[id(2)], thirty_days_ago + 1)
        .expect("moved");
    store.move_to_trash(&[id(3)], NOW + 3600).expect("moved");
    let mut asked = Vec::new();

    let deleted = store
        .empty_expired_trash(NOW, |item, _| {
            asked.push(item.get());
            true
        })
        .expect("emptied");

    // Exactly 30 days goes; a second less stays, and so does the item
    // trashed in the future, which counts as just trashed.
    assert_eq!(asked, [1]);
    assert_eq!(sorted(deleted), [1]);
    assert_eq!(trashed_at(&store, 2), Some(thirty_days_ago + 1));
    assert_eq!(trashed_at(&store, 3), Some(NOW + 3600));
    assert_eq!(trashed_at(&store, 4), None);

    // A clock that went back deletes nothing more, and changes no date.
    let deleted = store
        .empty_expired_trash(NOW - 365 * 24 * 3600, |_, _| true)
        .expect("emptied");
    assert!(deleted.is_empty());
    assert_eq!(trashed_at(&store, 2), Some(thirty_days_ago + 1));

    // 30 days later, item 2 is due; item 3 an hour after.
    let deleted = store
        .empty_expired_trash(NOW + TRASH_RETENTION_SECONDS, |_, _| true)
        .expect("emptied");
    assert_eq!(sorted(deleted), [2]);
    let deleted = store
        .empty_expired_trash(NOW + 3600 + TRASH_RETENTION_SECONDS, |_, _| true)
        .expect("emptied");
    assert_eq!(sorted(deleted), [3]);
    assert_eq!(ids(store.timeline()), [4]);
}

#[test]
fn an_item_whose_file_stays_stays_in_the_trash_with_its_date() {
    let mut store = library(2);
    store
        .move_to_trash(&[id(1), id(2)], NOW - TRASH_RETENTION_SECONDS)
        .expect("moved");

    let deleted = store
        .empty_expired_trash(NOW, |item, _| item == id(2))
        .expect("emptied");

    assert_eq!(sorted(deleted), [2]);
    assert_eq!(trashed_at(&store, 1), Some(NOW - TRASH_RETENTION_SECONDS));
}

#[test]
fn a_large_trash_is_deleted_chunk_by_chunk_and_keeps_what_fails_in_any() {
    let total = DELETE_CHUNK as u64 * 2 + 88;
    let mut store = library(total);
    let all: Vec<MediaItemId> = (1..=total as i64).map(id).collect();
    store.move_to_trash(&all, NOW).expect("moved");
    // One failure in the second chunk, one in the third.
    let failing = [id(DELETE_CHUNK as i64 + 7), id(total as i64)];
    let mut asked = 0;

    let deleted = store
        .delete_from_trash(&all, |item, _| {
            asked += 1;
            !failing.contains(&item)
        })
        .expect("deleted");

    assert_eq!(asked, total);
    assert_eq!(deleted.len() as u64, total - 2);
    assert_eq!(ids(store.trash()), [total as i64, DELETE_CHUNK as i64 + 7]);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM media_items"), 2);

    // The Trash emptying itself goes through the same chunks.
    let mut store = library(total);
    store
        .move_to_trash(&all, NOW - TRASH_RETENTION_SECONDS)
        .expect("moved");
    let deleted = store
        .empty_expired_trash(NOW, |item, _| item != failing[1])
        .expect("emptied");
    assert_eq!(deleted.len() as u64, total - 1);
    assert_eq!(ids(store.trash()), [total as i64]);
}
