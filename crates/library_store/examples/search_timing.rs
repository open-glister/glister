// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Times searches, and the list of events, over a synthetic library of the
//! reference size: 50,000 photos and 2,000 videos, with titles, comments,
//! cameras, a tag tree, albums and named events, in a database file.
//!
//! `cargo run --release -p glister-library-store --example search_timing`.
//! A search is the store's whole call, names included; the budget it
//! fits in is the view switch's 50 ms.

use std::{
    hint::black_box,
    time::{Duration, Instant},
};

use glister_domain::{
    Album, CaptureFacts, CaptureModes, CaptureTime, Event, LocalDateTime, MediaItem, MediaKind,
    Orientation, PixelSize, RelativePath, Tag,
};
use glister_library_store::LibraryStore;

const PHOTOS: usize = 50_000;
const VIDEOS: usize = 2_000;
const RUNS: usize = 15;

const QUERIES: [&str; 12] = [
    "paris",
    "france",
    "été",
    "pixel",
    "canon 2008",
    "2019",
    "2019-07",
    "2019-07-14",
    "video",
    "img_12",
    "e",
    "nothing-matches-this",
];

/// A small deterministic generator (xorshift64*).
struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % bound
    }
}

fn camera(year: i64) -> (&'static str, &'static str) {
    match year {
        ..2009 => ("Canon", "Canon PowerShot A620"),
        2009..2014 => ("Canon", "Canon EOS 450D"),
        2014..2019 => ("SONY", "DSC-RX100M3"),
        2019..2023 => ("Google", "Pixel 4a"),
        _ => ("Google", "Pixel 9 Pro"),
    }
}

const TITLES: [&str; 6] = [
    "Été au bord du lac",
    "Birthday",
    "Noël en famille",
    "Hike to the pass",
    "Market day",
    "Première neige",
];

fn library() -> Vec<MediaItem> {
    let mut random = Random(0x5EED);
    let first = 1_009_843_200; // 2002-01-01
    let last = 1_796_169_600; // 2026-12-02
    (0..PHOTOS + VIDEOS)
        .map(|index| {
            let local = first + random.below((last - first) as u64) as i64;
            let year = 1970 + local / 31_556_952;
            let video = index >= PHOTOS;
            let (make, model) = camera(year);
            let name = if year >= 2019 {
                format!(
                    "PXL_{year}0714_{index:09}.{}",
                    if video { "mp4" } else { "jpg" }
                )
            } else {
                format!(
                    "IMG_{:04}.{}",
                    index % 10_000,
                    if video { "MOV" } else { "JPG" }
                )
            };
            MediaItem {
                kind: if video {
                    MediaKind::Video
                } else {
                    MediaKind::Photo
                },
                path: RelativePath::new(format!("{year}/{index:05}/{name}")).expect("path"),
                file_size: 3_000_000,
                mime_type: if video { "video/mp4" } else { "image/jpeg" }.to_owned(),
                captured: (random.below(50) != 0).then_some(CaptureTime {
                    local: LocalDateTime::from_seconds(local),
                    utc_offset: None,
                }),
                imported_at_unix: last,
                import_batch: last,
                pixel_size: PixelSize::new(4000, 3000),
                orientation: Orientation::Normal,
                video_duration: video.then_some(Duration::from_secs(12)),
                favourite: false,
                hidden: false,
                trashed_at_unix: (random.below(100) == 0).then_some(last),
                title: (random.below(10) == 0)
                    .then(|| TITLES[random.below(TITLES.len() as u64) as usize].to_owned()),
                comment: (random.below(20) == 0)
                    .then(|| "Avec les cousins, après la randonnée".to_owned()),
                event: None,
                facts: CaptureFacts {
                    camera_make: Some(make.to_owned()),
                    camera_model: Some(model.to_owned()),
                    modes: if random.below(30) == 0 {
                        CaptureModes::PANORAMA
                    } else {
                        CaptureModes::empty()
                    },
                    ..CaptureFacts::default()
                },
            }
        })
        .collect()
}

fn main() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let mut store = LibraryStore::open(folder.path().join("library.db")).expect("the store");
    let ids = store.insert_items(&library()).expect("the items");
    let mut random = Random(7);
    let mut pick = |share: u64| -> Vec<_> {
        ids.iter()
            .copied()
            .filter(|_| random.below(share) == 0)
            .collect()
    };
    // 34 tags, as the reference library: countries over cities, and others.
    for country in ["France", "Italia", "España", "Deutschland"] {
        let country = store
            .create_tag(
                &Tag {
                    name: country.to_owned(),
                    parent: None,
                },
                &pick(200),
            )
            .expect("a tag");
        for city in 0..5 {
            store
                .create_tag(
                    &Tag {
                        name: format!("City {city}"),
                        parent: Some(country),
                    },
                    &pick(100),
                )
                .expect("a tag");
        }
    }
    store
        .create_tag(
            &Tag {
                name: "Paris".to_owned(),
                parent: None,
            },
            &pick(50),
        )
        .expect("a tag");
    for tag in 0..9 {
        store
            .create_tag(
                &Tag {
                    name: format!("Tag {tag}"),
                    parent: None,
                },
                &pick(40),
            )
            .expect("a tag");
    }
    for album in 0..20 {
        store
            .create_album(
                &Album {
                    name: format!("Album {album}"),
                    query: None,
                },
                &pick(300),
            )
            .expect("an album");
    }
    // 5,266 events, as the reference library, a third of them named.
    for event in 0..5_266 {
        let name = (event % 3 == 0).then(|| format!("Sortie {event}"));
        let id = store
            .insert_event(&Event {
                name,
                key_item: None,
            })
            .expect("an event");
        let start = event * 9;
        store
            .set_items_event(Some(id), &ids[start..start + 9])
            .expect("its items");
    }

    println!(
        "{} items, {RUNS} runs each, median (min-max):",
        PHOTOS + VIDEOS
    );
    for query in QUERIES {
        let mut times = Vec::with_capacity(RUNS);
        let mut found = 0;
        for _ in 0..RUNS {
            let start = Instant::now();
            found = black_box(store.search(query).expect("a search")).len();
            times.push(start.elapsed());
        }
        times.sort();
        let ms = |time: Duration| time.as_secs_f64() * 1000.0;
        println!(
            "  {query:>22}: {:6.2} ms ({:.2}-{:.2}), {found} found",
            ms(times[RUNS / 2]),
            ms(times[0]),
            ms(times[RUNS - 1])
        );
    }

    // The Events page's one query: every event, its count and its cover.
    let mut times = Vec::with_capacity(RUNS);
    let mut listed = 0;
    for _ in 0..RUNS {
        let start = Instant::now();
        listed = black_box(store.events().expect("the events")).len();
        times.push(start.elapsed());
    }
    times.sort();
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    println!(
        "  {:>22}: {:6.2} ms ({:.2}-{:.2}), {listed} listed",
        "events",
        ms(times[RUNS / 2]),
        ms(times[0]),
        ms(times[RUNS - 1])
    );
}
