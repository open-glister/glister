// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{
    CaptureFacts, CaptureTime, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize,
    RelativePath,
};
use jiff::civil::date;

use super::*;

/// The wall-clock seconds of `year`-`month`-`day` at `hour`:`minute`:`second`.
fn at(year: i16, month: i8, day: i8, (hour, minute, second): (i8, i8, i8)) -> i64 {
    Offset::UTC
        .to_timestamp(date(year, month, day).at(hour, minute, second, 0))
        .expect("a date jiff knows")
        .as_second()
}

const NOON: (i8, i8, i8) = (12, 0, 0);

fn photo(path: &str, captured: Option<i64>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 100,
        mime_type: "image/jpeg".to_owned(),
        captured: captured.map(|seconds| CaptureTime {
            local: LocalDateTime::from_seconds(seconds),
            utc_offset: None,
        }),
        imported_at_unix: 0,
        import_batch: 0,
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

/// A library of a photo per capture time.
fn library(times: &[i64]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = times
        .iter()
        .enumerate()
        .map(|(index, time)| photo(&format!("{index}.jpg"), Some(*time)))
        .collect();
    let ids = store.insert_items(&items).expect("insert");
    (store, ids)
}

/// What `store` finds on the day of `today`, sorted.
fn found(store: &LibraryStore, today: i64) -> Vec<MediaItemId> {
    let mut found = store
        .on_this_day(LocalDateTime::from_seconds(today))
        .expect("on this day");
    found.sort();
    found
}

#[test]
fn the_day_comes_back_from_earlier_years_only() {
    let (mut store, ids) = library(&[
        at(2025, 12, 4, (0, 0, 0)),
        at(2019, 12, 4, (23, 59, 59)),
        // Before 1970, wall-clock seconds are negative.
        at(1965, 12, 4, NOON),
        // Today, this year, and a clock set years ahead.
        at(2026, 12, 4, (8, 0, 0)),
        at(2027, 12, 4, NOON),
        // The days around it.
        at(2025, 12, 3, (23, 59, 59)),
        at(2025, 12, 5, (0, 0, 0)),
        at(2024, 11, 4, NOON),
    ]);
    let mut trashed = photo("trashed.jpg", Some(at(2024, 12, 4, NOON)));
    trashed.trashed_at_unix = Some(0);
    store
        .insert_items(&[trashed, photo("undated.jpg", None)])
        .expect("insert");

    assert_eq!(found(&store, at(2026, 12, 4, (10, 0, 0))), ids[..3]);
    // Any time of the day finds the same.
    assert_eq!(found(&store, at(2026, 12, 4, (0, 0, 0))), ids[..3]);
    assert_eq!(found(&store, at(2026, 12, 4, (23, 59, 59))), ids[..3]);
}

#[test]
fn the_new_year_and_its_eve_keep_to_their_own_day() {
    let (store, ids) = library(&[
        at(2025, 12, 31, (23, 59, 59)),
        at(2026, 1, 1, (0, 0, 0)),
        at(2025, 1, 1, NOON),
    ]);

    assert_eq!(found(&store, at(2026, 12, 31, NOON)), [ids[0]]);
    assert_eq!(found(&store, at(2027, 1, 1, (0, 30, 0))), [ids[1], ids[2]]);
    // On 1 January 2026 itself, only last year's.
    assert_eq!(found(&store, at(2026, 1, 1, NOON)), [ids[2]]);
}

#[test]
fn the_29th_of_february_comes_back_on_the_28th_without_a_leap_day() {
    let (store, ids) = library(&[
        at(2024, 2, 29, NOON),
        at(2024, 2, 28, NOON),
        at(2023, 2, 28, NOON),
        at(2023, 3, 1, NOON),
    ]);

    // 2025 has no 29 February.
    assert_eq!(found(&store, at(2025, 2, 28, NOON)), ids[..3]);
    assert_eq!(found(&store, at(2025, 3, 1, NOON)), [ids[3]]);
    // 2028 has its own: the 29th waits for it.
    assert_eq!(found(&store, at(2028, 2, 28, NOON)), ids[1..3]);
    assert_eq!(found(&store, at(2028, 2, 29, NOON)), [ids[0]]);
    // 2100 is no leap year either.
    assert_eq!(found(&store, at(2100, 2, 28, NOON)), ids[..3]);
}

#[test]
fn items_out_of_the_trash_come_back() {
    let (mut store, ids) = library(&[at(2020, 6, 1, NOON)]);
    let today = at(2026, 6, 1, NOON);
    store.move_to_trash(&ids, 0).expect("trash");
    assert_eq!(found(&store, today), []);

    store.restore_from_trash(&ids).expect("restore");

    assert_eq!(found(&store, today), ids);
}

#[test]
fn the_day_is_searched_in_its_index_without_reading_the_table() {
    let store = LibraryStore::open_in_memory().expect("store");
    let sql = format!("EXPLAIN QUERY PLAN {ON_THIS_DAY_SQL}");
    let mut statement = store.connection.prepare(&sql).expect("prepare");
    let plan: Vec<String> = statement
        .query_map(params!["02-28", "02-29", 0], |row| row.get(3))
        .expect("plan")
        .collect::<rusqlite::Result<_>>()
        .expect("plan rows");

    assert_eq!(
        plan,
        ["SEARCH media_items USING INDEX media_items_month_day (<expr>>? AND <expr><?)"]
    );
}
