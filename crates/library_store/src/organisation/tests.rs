// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{
    CaptureFacts, CaptureTime, MediaItem, MediaKind, Orientation, PixelSize, RelativePath,
};

use super::*;

/// 2026-11-28 00:00:00 on the wall clock.
const NOV_28_2026: i64 = 1_795_824_000;
const HOUR: i64 = 3600;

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
        imported_at_unix: NOV_28_2026 + 1000 * HOUR,
        import_batch: 1,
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

/// A photo taken `hours` after the reference time.
fn at(path: &str, hours: i64) -> MediaItem {
    photo(path, Some(NOV_28_2026 + hours * HOUR))
}

fn store_with(items: &[MediaItem]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let ids = store.insert_items(items).expect("insert");
    (store, ids)
}

/// A new event named `name` with key item `key`, holding `items`.
fn event(
    store: &mut LibraryStore,
    name: Option<&str>,
    key: Option<MediaItemId>,
    items: &[MediaItemId],
) -> EventId {
    let event = store
        .insert_event(&Event {
            name: name.map(str::to_owned),
            key_item: key,
        })
        .expect("event");
    store.set_items_event(Some(event), items).expect("fill");
    event
}

/// The event of each of `items`.
fn events_of(store: &LibraryStore, items: &[MediaItemId]) -> Vec<Option<EventId>> {
    items
        .iter()
        .map(|item| store.item(*item).expect("read").expect("an item").event)
        .collect()
}

#[test]
fn merged_events_become_the_earliest_with_the_first_name_and_come_back_undone() {
    let items = [
        at("early-a.jpg", 0),
        at("early-b.jpg", 1),
        at("beach-a.jpg", 30),
        MediaItem {
            hidden: true,
            ..at("beach-hidden.jpg", 31)
        },
        MediaItem {
            trashed_at_unix: Some(NOV_28_2026),
            ..at("beach-trashed.jpg", 32)
        },
        at("hike.jpg", 60),
        at("other.jpg", 90),
    ];
    let (mut store, ids) = store_with(&items);
    let early = event(&mut store, None, Some(ids[1]), &ids[0..2]);
    let beach = event(&mut store, Some("Beach"), None, &ids[2..5]);
    let hike = event(&mut store, Some("Hike"), None, &ids[5..6]);
    let other = event(&mut store, Some("Other"), None, &ids[6..7]);
    let listed = store.events().expect("events");

    // The order asked does not matter: the earliest takes the others.
    let merged = store
        .merge_events(&[hike, early, beach])
        .expect("merge")
        .expect("a merge");

    assert_eq!(merged.event, early);
    let events = store.events().expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].id, other);
    let summary = &events[1];
    assert_eq!(summary.id, early);
    // The earliest name, and the earliest event's key photo as its cover.
    assert_eq!(summary.name.as_deref(), Some("Beach"));
    assert_eq!(summary.cover, ids[1]);
    assert_eq!(summary.item_count, 4);
    // Every item of theirs, the hidden and the trashed too.
    assert_eq!(events_of(&store, &ids[0..6]), vec![Some(early); 6]);
    assert_eq!(merged.before.names, [(early, None)]);
    assert_eq!(merged.after.names, [(early, Some("Beach".to_owned()))]);
    assert_eq!(merged.before.items.len(), 4);

    // Undone: each item back in its event, the names as they were.
    store.place_in_events(&merged.before).expect("undo");
    assert_eq!(store.events().expect("events"), listed);
    assert_eq!(
        events_of(&store, &ids),
        [
            Some(early),
            Some(early),
            Some(beach),
            Some(beach),
            Some(beach),
            Some(hike),
            Some(other)
        ]
    );

    // Redone.
    store.place_in_events(&merged.after).expect("redo");
    assert_eq!(store.events().expect("events"), events);
}

#[test]
fn a_named_earliest_event_keeps_its_name() {
    let items = [at("a.jpg", 0), at("b.jpg", 30)];
    let (mut store, ids) = store_with(&items);
    let first = event(&mut store, Some("First"), None, &ids[0..1]);
    let second = event(&mut store, Some("Second"), None, &ids[1..2]);

    let merged = store
        .merge_events(&[second, first])
        .expect("merge")
        .expect("a merge");

    assert_eq!(merged.event, first);
    assert!(merged.before.names.is_empty() && merged.after.names.is_empty());
    let events = store.events().expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name.as_deref(), Some("First"));
    assert_eq!(store.merge_events(&[]), Ok(None));
}

#[test]
fn merging_an_event_that_is_gone_changes_nothing() {
    let items = [at("a.jpg", 0), at("b.jpg", 30)];
    let (mut store, ids) = store_with(&items);
    let first = event(&mut store, None, None, &ids[0..1]);
    let second = event(&mut store, None, None, &ids[1..2]);
    let gone = EventId::new(second.get() + 1).expect("an id");

    assert_eq!(
        store.merge_events(&[first, second, gone]),
        Err(StoreError::UnknownEvent(gone))
    );
    assert_eq!(events_of(&store, &ids), [Some(first), Some(second)]);
}

#[test]
fn selected_items_move_to_a_new_event_and_back_undone() {
    let items = [
        at("a.jpg", 0),
        at("b.jpg", 1),
        at("c.jpg", 2),
        at("d.jpg", 3),
        at("loose.jpg", 4),
    ];
    let (mut store, ids) = store_with(&items);
    let trip = event(&mut store, Some("Trip"), Some(ids[1]), &ids[0..4]);
    let listed = store.events().expect("events");

    let moved = store
        .move_to_new_event(&[ids[1], ids[2], ids[4]])
        .expect("move");

    let new = moved.event;
    assert_ne!(new, trip);
    assert_eq!(
        events_of(&store, &ids),
        [Some(trip), Some(new), Some(new), Some(trip), Some(new)]
    );
    let events = store.events().expect("events");
    let find = |id| {
        events
            .iter()
            .find(|summary| summary.id == id)
            .expect("listed")
    };
    // The rest stays, its key gone with the items: its first stands for it.
    assert_eq!(find(trip).name.as_deref(), Some("Trip"));
    assert_eq!(find(trip).item_count, 2);
    assert_eq!(find(trip).cover, ids[0]);
    assert_eq!(find(new).name, None);
    assert_eq!(find(new).key_item, None);
    assert_eq!(find(new).item_count, 3);
    assert_eq!(
        moved.before.items,
        [(ids[1], Some(trip)), (ids[2], Some(trip)), (ids[4], None)]
    );

    // Undone: the items go back, the loose one to no event, and the key
    // stands for the event again; the new event, empty, is not listed.
    store.place_in_events(&moved.before).expect("undo");
    assert_eq!(store.events().expect("events"), listed);
    assert_eq!(events_of(&store, &ids[4..5]), [None]);

    // Redone, into the same event.
    store.place_in_events(&moved.after).expect("redo");
    assert_eq!(store.events().expect("events"), events);

    let gone = MediaItemId::new(ids[4].get() + 1).expect("an id");
    assert_eq!(
        store.move_to_new_event(&[ids[0], gone]),
        Err(StoreError::UnknownItem(gone.get()))
    );
    assert_eq!(events_of(&store, &ids[0..1]), [Some(trip)]);
}

#[test]
fn placing_into_an_event_that_is_gone_stores_nothing() {
    let items = [at("a.jpg", 0)];
    let (mut store, ids) = store_with(&items);
    let kept = event(&mut store, None, None, &ids);
    let gone = EventId::new(kept.get() + 1).expect("an id");

    let placement = EventPlacement {
        items: vec![(ids[0], Some(gone))],
        names: Vec::new(),
    };
    assert_eq!(
        store.place_in_events(&placement),
        Err(StoreError::UnknownEvent(gone))
    );
    assert_eq!(events_of(&store, &ids), [Some(kept)]);
}

#[test]
fn an_import_is_grouped_into_events_at_gaps_in_capture_time() {
    let gap = EVENT_GAP_SECONDS / HOUR;
    let items = [
        // Already in the library, in its own event, between the new ones.
        at("old.jpg", 2),
        // The import.
        at("a.jpg", 0),
        at("b.jpg", 1),
        // Exactly the gap after the one before: the same event.
        at("c.jpg", 1 + gap),
        // More than the gap: a new event.
        photo("d.jpg", Some(NOV_28_2026 + (1 + 2 * gap) * HOUR + 1)),
        // Without a date: no event.
        photo("undated.jpg", None),
        // Given an event already: it keeps it.
        at("placed.jpg", 1),
    ];
    let (mut store, ids) = store_with(&items);
    let old = event(&mut store, Some("Old"), Some(ids[0]), &ids[0..1]);
    let placed = event(&mut store, None, None, &ids[6..7]);

    let made = store.group_into_events(&ids[1..]).expect("group");

    assert_eq!(made.len(), 2);
    assert_eq!(
        events_of(&store, &ids),
        [
            Some(old),
            Some(made[0]),
            Some(made[0]),
            Some(made[0]),
            Some(made[1]),
            None,
            Some(placed)
        ]
    );
    let events = store.events().expect("events");
    assert_eq!(events.len(), 4);
    let old_summary = events
        .iter()
        .find(|summary| summary.id == old)
        .expect("listed");
    assert_eq!(old_summary.name.as_deref(), Some("Old"));
    assert_eq!(old_summary.item_count, 1);
    assert!(
        events
            .iter()
            .filter(|summary| made.contains(&summary.id))
            .all(|summary| summary.name.is_none() && summary.key_item.is_none())
    );

    // Nothing left to group: nothing made.
    assert_eq!(store.group_into_events(&ids), Ok(Vec::new()));
}
