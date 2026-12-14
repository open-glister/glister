// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Times searches, the list of events and the pictures taken near one, over
//! a synthetic library of the reference size: 50,000 photos and 2,000
//! videos, with titles, comments, cameras, a tag tree, albums and named
//! events, in a database file. Nine items in ten have a location, spread
//! over Europe.
//!
//! `cargo run --release -p glister-library-store --example search_timing
//! [-- INDEX]`. With a place index (default `places/places.bin`, from
//! `cargo xtask fetch-places`), the items' places are named first, and
//! the naming timed. A search is the store's whole call, names included;
//! the budget it fits in is the view switch's 50 ms.

use std::{
    collections::HashSet,
    hint::black_box,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use glister_domain::{
    Album, CaptureFacts, CaptureModes, CaptureTime, Event, GeoPoint, LocalDateTime, MediaItem,
    MediaKind, Orientation, PixelSize, RelativePath, Tag,
};
use glister_library_store::LibraryStore;
use glister_places::Places;

const PHOTOS: usize = 50_000;
const VIDEOS: usize = 2_000;
const RUNS: usize = 15;
/// Items named per transaction, as the application does.
const NAMING_BATCH: usize = 500;

const QUERIES: [&str; 15] = [
    "paris",
    "france",
    "brittany",
    "italy",
    "lyon 2019",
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
                    // Europe, 36–60° N, 10° W–30° E, in thousandths.
                    location: (random.below(10) != 0)
                        .then(|| {
                            GeoPoint::new(
                                36.0 + random.below(24_000) as f64 / 1000.0,
                                -10.0 + random.below(40_000) as f64 / 1000.0,
                            )
                        })
                        .flatten(),
                    ..CaptureFacts::default()
                },
            }
        })
        .collect()
}

fn main() {
    let index = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../places/places.bin"),
        PathBuf::from,
    );
    let places = match Places::load(&index) {
        Ok(places) => Some(Arc::new(places)),
        Err(error) => {
            println!(
                "{}: {error}: no place names (`cargo xtask fetch-places`)",
                index.display()
            );
            None
        }
    };
    let folder = tempfile::tempdir().expect("a temporary folder");
    let mut store = LibraryStore::open(folder.path().join("library.db")).expect("the store");
    let library = library();
    let ids = store.insert_items(&library).expect("the items");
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

    if let Some(places) = places {
        // Spread at random, the items name thousands of places: the
        // search's worst case, as it matches every place's names. A real
        // library's cluster around far fewer.
        let distinct: HashSet<_> = library
            .iter()
            .filter_map(|item| item.facts.location)
            .filter_map(|at| places.nearest(at.latitude, at.longitude))
            .map(|place| (place.name, place.region, place.country))
            .collect();
        println!("{} distinct places", distinct.len());
        store
            .set_places(places.clone(), "timing")
            .expect("the places");
        let start = Instant::now();
        let mut batches = 0;
        let mut slowest = Duration::ZERO;
        loop {
            let batch = Instant::now();
            let named = store.name_places(NAMING_BATCH).expect("named");
            slowest = slowest.max(batch.elapsed());
            batches += 1;
            if named < NAMING_BATCH {
                break;
            }
        }
        println!(
            "Places named in {:.0} ms, {batches} batches of {NAMING_BATCH}, the slowest {:.1} ms",
            start.elapsed().as_secs_f64() * 1000.0,
            slowest.as_secs_f64() * 1000.0
        );
    }
    println!(
        "{} items, {RUNS} runs each, median (min-max):",
        PHOTOS + VIDEOS
    );
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    for query in QUERIES {
        let mut times = Vec::with_capacity(RUNS);
        let mut found = 0;
        for _ in 0..RUNS {
            let start = Instant::now();
            found = black_box(store.search(query).expect("a search")).len();
            times.push(start.elapsed());
        }
        times.sort();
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
    println!(
        "  {:>22}: {:6.2} ms ({:.2}-{:.2}), {listed} listed",
        "events",
        ms(times[RUNS / 2]),
        ms(times[0]),
        ms(times[RUNS - 1])
    );

    // "Show pictures nearby", around the first located item: the slider's
    // shortest, middle and longest distances, then one that takes in every
    // located item, the worst case of a library taken in one region.
    let centre = ids
        .iter()
        .zip(&library)
        .find(|(_, item)| item.facts.location.is_some() && item.trashed_at_unix.is_none())
        .map(|(id, _)| *id)
        .expect("a located item");
    for km in [0.1, 1.0, 10.0, 100.0, 3_000.0] {
        let mut times = Vec::with_capacity(RUNS);
        let mut found = 0;
        for _ in 0..RUNS {
            let start = Instant::now();
            found = black_box(store.items_near(centre, km).expect("nearby")).len();
            times.push(start.elapsed());
        }
        times.sort();
        println!(
            "  {:>22}: {:6.2} ms ({:.2}-{:.2}), {found} found",
            format!("nearby {km} km"),
            ms(times[RUNS / 2]),
            ms(times[0]),
            ms(times[RUNS - 1])
        );
    }
}
