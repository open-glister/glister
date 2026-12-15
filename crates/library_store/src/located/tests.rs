// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath};

use super::*;

/// A photo taken at `position`, if it has one.
fn photo(index: usize, position: Option<(f64, f64)>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{index}.jpg")).expect("relative path"),
        file_size: 100,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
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
        facts: CaptureFacts {
            location: position.and_then(|(latitude, longitude)| GeoPoint::new(latitude, longitude)),
            ..CaptureFacts::default()
        },
    }
}

#[test]
fn every_located_item_out_of_the_trash_hidden_ones_included() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items = [
        Some((45.76, 4.84)),
        None,
        Some((48.86, 2.35)),
        Some((-16.8, 179.99)),
        Some((51.5, -0.12)),
    ];
    let items: Vec<MediaItem> = items
        .iter()
        .enumerate()
        .map(|(index, position)| photo(index, *position))
        .collect();
    let ids = store.insert_items(&items).expect("insert");
    store.set_hidden(&ids[2..3], true).expect("hidden");
    store.move_to_trash(&ids[4..5], 1).expect("trashed");

    let mut located = store.located_items().expect("located");
    located.sort_by_key(|(id, _)| *id);
    let point = |latitude, longitude| GeoPoint::new(latitude, longitude).expect("a point");
    assert_eq!(
        located,
        [
            (ids[0], point(45.76, 4.84)),
            (ids[2], point(48.86, 2.35)),
            (ids[3], point(-16.8, 179.99)),
        ]
    );
}

/// Reads the located items of 50,000, 46,000 of them located, as the map
/// of photos does each time it shows: the time it takes, three times.
/// `cargo test --release -p glister-library-store -- --ignored --nocapture
/// reading_the_located_items`.
#[test]
#[ignore = "a measurement"]
fn reading_the_located_items_time() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = (0..50_000)
        .map(|index| {
            let position = (index % 12 != 0).then(|| {
                let step = f64::from(index as u32 % 3_600);
                (-60.0 + step / 30.0, -180.0 + step / 10.0)
            });
            photo(index, position)
        })
        .collect();
    store.insert_items(&items).expect("insert");
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let located = store.located_items().expect("located");
        eprintln!(
            "{} located items read in {:.2}ms",
            located.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}
