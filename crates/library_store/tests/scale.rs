// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The queries at the reference scale: 48,000 photos and 2,000 videos.
//!
//! Prints its timings. Run it in release to read meaningful numbers:
//! `cargo test --release -p glister-library-store --test scale -- --nocapture`.
//! Only a release build checks the timeline budget.

use std::time::{Duration, Instant};

use glister_domain::{
    CaptureFacts, CaptureTime, Event, LocalDateTime, MediaItem, MediaKind, Orientation, PixelSize,
    RelativePath, Tag,
};
use glister_library_store::LibraryStore;

const PHOTOS: usize = 48_000;
const VIDEOS: usize = 2_000;
const TIMELINE_BUDGET: Duration = Duration::from_millis(100);

fn synthetic_item(index: usize) -> MediaItem {
    let kind = if index.is_multiple_of(25) {
        MediaKind::Video
    } else {
        MediaKind::Photo
    };
    // Twenty years of pictures, one every ~3.5 hours, a few without date.
    let local = 1_170_000_000 + index as i64 * 12_600;
    let captured = (!index.is_multiple_of(20)).then_some(CaptureTime {
        local: LocalDateTime::from_seconds(local),
        utc_offset: None,
    });
    MediaItem {
        kind,
        path: RelativePath::new(format!("{}/IMG_{index:06}", index / 1000)).expect("path"),
        file_size: 3_000_000,
        mime_type: if kind == MediaKind::Video {
            "video/mp4"
        } else {
            "image/jpeg"
        }
        .to_owned(),
        captured,
        imported_at_unix: local + 86_400,
        import_batch: local + 86_400,
        pixel_size: PixelSize::new(4000, 3000),
        orientation: if index.is_multiple_of(7) {
            Orientation::Rotate90
        } else {
            Orientation::Normal
        },
        video_duration: (kind == MediaKind::Video).then_some(Duration::from_secs(30)),
        favourite: index.is_multiple_of(100),
        hidden: false,
        trashed_at_unix: index.is_multiple_of(1000).then_some(local),
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

fn best_of<T>(runs: usize, mut query: impl FnMut() -> T) -> (Duration, T) {
    let mut best = Duration::MAX;
    let mut result = None;
    for _ in 0..runs {
        let started = Instant::now();
        let value = query();
        best = best.min(started.elapsed());
        result = Some(value);
    }
    (best, result.expect("at least one run"))
}

#[test]
fn the_queries_hold_at_fifty_thousand_items() {
    let folder = std::env::temp_dir().join(format!("glister-scale-{}", std::process::id()));
    let mut store = LibraryStore::open(folder.join("library.sqlite")).expect("store");
    let items: Vec<_> = (0..PHOTOS + VIDEOS).map(synthetic_item).collect();

    let started = Instant::now();
    let ids = store.insert_items(&items).expect("insert");
    let insert = started.elapsed();

    for chunk in ids.chunks(40) {
        let event = store
            .insert_event(&Event {
                name: None,
                key_item: Some(chunk[0]),
            })
            .expect("event");
        store
            .set_items_event(Some(event), chunk)
            .expect("fill event");
    }
    for (index, tag_ids) in ids.chunks(ids.len().div_ceil(30)).enumerate() {
        store
            .create_tag(
                &Tag {
                    name: format!("tag {index}"),
                    parent: None,
                },
                tag_ids,
            )
            .expect("tag");
    }

    let (timeline, entries) = best_of(5, || store.timeline().expect("timeline"));
    let (months, month_counts) = best_of(5, || store.month_counts().expect("months"));
    let (events, event_summaries) = best_of(5, || store.events().expect("events"));
    let (tags, tag_summaries) = best_of(5, || store.tags().expect("tags"));
    let (detail, item) = best_of(5, || store.item(ids[12_345]).expect("item"));
    let (trash, trash_entries) = best_of(5, || store.trash().expect("trash"));
    // A screenful of the grid at its smallest thumbnails.
    let screenful = &ids[20_000..20_600];
    let (labels, labelled) = best_of(5, || store.item_labels(screenful).expect("labels"));
    // 2026-12-04 12:00 on the wall clock.
    let today = LocalDateTime::from_seconds(1_796_385_600);
    let (on_this_day, found) = best_of(5, || store.on_this_day(today).expect("on this day"));
    // Every trashed item is due, but no file goes: nothing changes.
    let (expiry, kept) = best_of(5, || {
        store
            .empty_expired_trash(i64::MAX, |_, _| false)
            .expect("expiry")
    });

    println!(
        "{} items: insert {insert:?}, timeline {timeline:?}, months {months:?} \
         ({} months), events {events:?} ({} events), tags {tags:?}, item {detail:?}, \
         trash {trash:?}, expiry {expiry:?}, on this day {on_this_day:?} ({} items), \
         labels of {} items {labels:?}",
        items.len(),
        month_counts.len(),
        event_summaries.len(),
        found.len(),
        screenful.len(),
    );
    // Every item carries one tag.
    assert_eq!(labelled.len(), screenful.len());
    let trashed = items
        .iter()
        .filter(|item| item.trashed_at_unix.is_some())
        .count();
    assert_eq!(entries.len(), items.len() - trashed);
    assert_eq!(trash_entries.len(), trashed);
    assert!(kept.is_empty());
    assert!(entries.windows(2).all(|pair| pair[0].time >= pair[1].time));
    assert_eq!(
        month_counts
            .iter()
            .map(|month| (month.photos + month.videos) as usize)
            .sum::<usize>(),
        entries.len()
    );
    assert_eq!(event_summaries.len(), 1250);
    assert_eq!(tag_summaries.len(), 30);
    let earlier_on_4_december = items
        .iter()
        .filter(|item| item.trashed_at_unix.is_none())
        .filter_map(|item| item.captured)
        .filter(|captured| {
            let time = jiff::Timestamp::from_second(captured.local.seconds()).expect("a time");
            let date = jiff::tz::Offset::UTC.to_datetime(time).date();
            (date.month(), date.day()) == (12, 4) && date.year() < 2026
        })
        .count();
    assert_eq!(found.len(), earlier_on_4_december);
    assert_eq!(item.map(|item| item.path), Some(items[12_345].path.clone()));
    if !cfg!(debug_assertions) {
        assert!(
            timeline < TIMELINE_BUDGET,
            "the timeline took {timeline:?}, over {TIMELINE_BUDGET:?}"
        );
    }
    drop(store);
    std::fs::remove_dir_all(folder).expect("clean up");
}

/// One batch of the face scanner near the end of a full scan: 10,000
/// faces stored, 64 more photos recorded (load, rescan, recompute, write
/// back, in one transaction). Release only:
/// `cargo test --release -p glister-library-store --test scale -- --ignored --nocapture`.
#[test]
#[ignore = "slow in debug builds; run in release"]
fn a_face_scan_batch_at_ten_thousand_faces() {
    use glister_faces::Face;
    use glister_faces::embed::Embedding;
    use glister_faces::people::Thresholds;
    use glister_faces::synthetic::{Random, detection, rect};

    const FACES: usize = 10_000;
    const IDENTITIES: usize = 300;
    const BATCH: usize = 64;
    let folder = tempfile::tempdir().expect("temporary folder");
    let mut store = LibraryStore::open(folder.path().join("library.sqlite")).expect("store");
    let items: Vec<_> = (0..PHOTOS + VIDEOS).map(synthetic_item).collect();
    let ids = store.insert_items(&items).expect("insert");
    store.set_people_enabled(true).expect("enable");

    // SFace's 128 dimensions; a face is its identity plus noise.
    let mut random = Random(7);
    let vector = |random: &mut Random| -> Vec<f32> { (0..128).map(|_| random.signed()).collect() };
    let centres: Vec<Vec<f32>> = (0..IDENTITIES).map(|_| vector(&mut random)).collect();
    let face = |slot: u64, random: &mut Random| -> Face {
        let centre = &centres[random.below(IDENTITIES as u64) as usize];
        let noise = vector(random);
        let sample = centre.iter().zip(noise).map(|(c, n)| c + 0.5 * n).collect();
        detection(rect(slot), Embedding::normalized(sample).expect("non-zero"))
    };
    // One photo in five shows two faces: 10,000 faces over 25,000 photos.
    let scans: Vec<_> = ids
        .iter()
        .take(FACES / 2 + BATCH)
        .map(|&id| (id, vec![face(0, &mut random), face(1, &mut random)]))
        .collect();
    let (stored, batch) = scans.split_at(FACES / 2);
    for chunk in stored.chunks(2_500) {
        store
            .record_face_scans("sface", &Thresholds::SFACE, chunk)
            .expect("record");
    }

    let (load, set) = best_of(3, || store.face_set().expect("load"));
    let started = Instant::now();
    store
        .record_face_scans("sface", &Thresholds::SFACE, batch)
        .expect("record");
    let record = started.elapsed();
    let (recompute, ()) = best_of(3, || {
        store
            .recompute_faces("sface", &Thresholds::SFACE)
            .expect("recompute");
    });
    println!(
        "{} faces: load {load:?}, a {BATCH}-photo batch {record:?}, recompute alone {recompute:?}",
        set.faces().count()
    );
    assert_eq!(set.faces().count(), FACES);
}
