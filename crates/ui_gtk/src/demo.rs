// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A synthetic library for `glister --demo`: 50,000 items dated 2002 to
//! 2026, in bursts like real outings, with varied aspect ratios and about
//! 4 % videos, plus sets of undated scans; every item has an import. Thumbnails are painted from scratch, a gradient with the
//! item's number, so no real photo is ever involved.
//!
//! Everything runs off the GTK thread: one thread generates the items, a
//! few others paint thumbnails. The painters take the newest request
//! first and skip any whose future was dropped, so after a fast scroll
//! they paint what is on screen now, not what was on it a second ago.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    f32::consts::TAU,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Condvar, Mutex, OnceLock, atomic::AtomicBool},
    thread,
    time::Duration,
};

use gtk::{gdk, glib, prelude::*};

use crate::source::{
    Album, AlbumId, Atlas, BadgeKind, CaptureBadge, CivilDateTime, Colours, Crop, DateChange,
    DatesChanged, DeletedTag, DuplicateGroup, DuplicateRemoval, EditsChanged, EmbeddedVideo, Event,
    EventId, EventsChanged, ExportProgress, ExportReport, ExportSettings, ExportSize,
    FolderProgress, FolderReport, FolderScan, FolderScanStep, FoundFiles, GridLabels, HeavyItem,
    ImportBatch, ImportFrom, ImportReport, ImportStep, ItemDetails, ItemId, ItemLabels,
    LibraryChange, LibrarySource, LocalDateTime, LocalFuture, Located, MediaKind, NearbyItems,
    OrganiseProgress, OrganiseReport, PhotoEditor, PhotoRescaling, PlaceChoice, PlaceMap,
    PlacesChanged, Position, RemovedDuplicates, Rotated, SelectionPlaces, ShotwellSearch,
    ShrinkProgress, ShrinkReport, StoredDate, StoredEdits, StoredEye, StoredOrientation,
    StoredPlace, Tag, TagId, TagsMoved, TimelineItem, Turn, VideoEdit, VideoRescaling,
};

mod memory_events;
mod memory_search;
mod memory_tags;

pub(crate) use memory_events::MemoryEvents;
pub(crate) use memory_search::{located, nearby, on_this_day, search};
pub(crate) use memory_tags::MemoryTags;

/// How many items the demo library holds.
pub const DEMO_ITEMS: usize = 50_000;

const PAINTER_THREADS: usize = 4;

/// The longer edge of a demo item's full picture.
const DEMO_PICTURE_EDGE: u32 = 2048;

/// Above this many queued requests, the queue drops the abandoned ones.
const QUEUE_PRUNE_LENGTH: usize = 512;

/// A small, fast, deterministic random number generator (SplitMix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// A number in `0.0..1.0`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn pick<'a, T>(&mut self, values: &'a [T]) -> &'a T {
        &values[self.below(values.len() as u64) as usize]
    }
}

const ASPECT_RATIOS: [f32; 12] = [
    4.0 / 3.0,
    4.0 / 3.0,
    4.0 / 3.0,
    3.0 / 4.0,
    3.0 / 4.0,
    3.0 / 4.0,
    16.0 / 9.0,
    9.0 / 16.0,
    1.0,
    3.0 / 2.0,
    2.0 / 3.0,
    3.2,
];

fn civil(year: i32, month: u32, day: u32) -> LocalDateTime {
    LocalDateTime::from_civil(CivilDateTime {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
    })
}

/// One synthetic item in the making: its time on the timeline, whether it
/// has a capture time, and its import.
struct Shot {
    time: i64,
    dated: bool,
    import: i64,
}

/// `count` synthetic items, newest first, numbered from the oldest. About
/// 2 % are prints scanned without a date, imported in sets of 40 to 140;
/// the others were imported in the month after they were taken. None is
/// located: the demo locates those `demo_place` places.
pub fn generate_items(count: usize, seed: u64) -> Vec<TimelineItem> {
    let mut random = Random(seed);
    let first_day = civil(2002, 1, 1).day_number();
    let last_day = civil(2026, 12, 2).day_number();
    let scans_from = civil(2012, 1, 1).day_number();
    let mut shots = Vec::with_capacity(count);
    while shots.len() < count / 50 {
        // A scanned set: placed at its import time, as it has no date.
        let day = scans_from + random.below((last_day - scans_from + 1) as u64) as i64;
        let import = day * 86_400 + 21 * 3600;
        let set = 40 + random.below(101) as usize;
        for index in 0..set.min(count / 50 - shots.len()) {
            shots.push(Shot {
                time: import + 20 * index as i64,
                dated: false,
                import,
            });
        }
    }
    while shots.len() < count {
        // Outings: more of them in recent years, each a burst of shots
        // over a few hours.
        let day = loop {
            let day = first_day + random.below((last_day - first_day + 1) as u64) as i64;
            let progress = (day - first_day) as f64 / (last_day - first_day) as f64;
            if random.unit() < 0.25 + 0.75 * progress {
                break day;
            }
        };
        let burst = 1 + (-random.unit().max(1e-9).ln() * 9.0) as usize;
        let mut time = day * 86_400 + 8 * 3600 + random.below(12 * 3600) as i64;
        // Imported at the end of its 30-day period, in the evening.
        let import = ((day / 30 + 1) * 30).min(last_day) * 86_400 + 20 * 3600;
        for _ in 0..burst.min(count - shots.len()) {
            shots.push(Shot {
                time,
                dated: true,
                import,
            });
            time += 5 + random.below(1200) as i64;
        }
    }
    shots.sort_unstable_by_key(|shot| std::cmp::Reverse(shot.time));
    shots
        .into_iter()
        .enumerate()
        .map(|(index, shot)| {
            let video = shot.dated && random.below(100) < 4;
            let aspect_ratio = if video {
                *random.pick(&[16.0 / 9.0, 16.0 / 9.0, 9.0 / 16.0])
            } else {
                *random.pick(&ASPECT_RATIOS)
            };
            TimelineItem {
                id: ItemId((count - index) as u64),
                captured_at: LocalDateTime(shot.time),
                aspect_ratio,
                kind: if video {
                    MediaKind::Video {
                        duration: Duration::from_secs(3 + random.below(300)),
                    }
                } else {
                    MediaKind::Photo
                },
                favourite: random.below(100) < 3,
                hidden: false,
                dated: shot.dated,
                located: false,
                import: ImportBatch(shot.import),
                replaced: false,
            }
        })
        .collect()
}

/// The camera a synthetic item was taken with, by year: (name, long edge
/// in pixels, a phone).
fn camera_for(year: i32) -> (&'static str, u32, bool) {
    match year {
        ..2009 => ("Canon PowerShot A620", 3072, false),
        2009..2014 => ("Canon EOS 450D", 4272, false),
        2014..2019 => ("Sony DSC-RX100M3", 5472, false),
        2019..2023 => ("Google Pixel 4a", 4032, true),
        _ => ("Google Pixel 9 Pro", 4080, true),
    }
}

/// Made-up places, with where each is, as the hover card shows them.
const PLACES: [(&str, (f64, f64)); 8] = [
    ("Riverside, Lowmark, Demoland", (45.7640, 4.8357)),
    ("Old Harbour, Westmark, Demoland", (47.2184, -1.5536)),
    ("Highpass, Upland, Demoland", (45.9237, 6.8694)),
    ("Townsend, Lowmark, Demoland", (48.8566, 2.3522)),
    ("Pinewood, Upland, Demoland", (44.6333, -1.0833)),
    ("Lakeshore, Eastmark, Demoland", (46.2044, 6.1432)),
    ("Greenvale, Eastmark, Demoland", (43.2965, 5.3698)),
    ("Cliffside, Westmark, Demoland", (48.6493, -2.0257)),
];

/// Where the demo's item `id` was taken, seven in ten of them: one of the
/// made-up places, scattered over about 20 km around it.
pub(crate) fn demo_place(id: ItemId) -> Option<(&'static str, Position)> {
    let mut random = Random(id.0.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    if random.below(10) >= 7 {
        return None;
    }
    let (name, (latitude, longitude)) = *random.pick(&PLACES);
    Some((
        name,
        Position {
            latitude: latitude + (random.unit() - 0.5) * 0.2,
            longitude: longitude + (random.unit() - 0.5) * 0.2,
        },
    ))
}

/// The hover card's facts about a synthetic item, derived from its id.
pub fn details_for(item: &TimelineItem) -> ItemDetails {
    let mut random = Random(item.id.0.wrapping_mul(0x2545_F491_4F6C_DD1D));
    let date = item.captured_at.civil();
    let (camera, long_edge, phone) = camera_for(date.year);
    let video_duration = match item.kind {
        MediaKind::Video { duration } => Some(duration),
        MediaKind::Photo => None,
    };
    let mut badges = Vec::new();
    if phone {
        let lens = *random.pick(&[
            "Main camera",
            "Main camera",
            "Main camera",
            "Ultra-wide",
            "Telephoto 5×",
            "Front camera",
        ]);
        badges.push(CaptureBadge {
            label: lens.to_owned(),
            kind: BadgeKind::Camera,
        });
        let night = date.hour >= 20 || date.hour < 6;
        let mode = if item.aspect_ratio > 2.5 {
            Some("Panorama")
        } else if night && random.below(2) == 0 {
            Some("Night Sight")
        } else if video_duration.is_none() && random.below(8) == 0 {
            Some(*random.pick(&["Portrait", "Motion"]))
        } else {
            None
        };
        if let Some(mode) = mode {
            badges.push(CaptureBadge {
                label: mode.to_owned(),
                kind: BadgeKind::Mode,
            });
        }
        if video_duration.is_none() && date.year >= 2023 && random.below(10) < 6 {
            badges.push(CaptureBadge {
                label: "Ultra HDR".to_owned(),
                kind: BadgeKind::Feature,
            });
        }
    }
    let (width, height) = if item.aspect_ratio >= 1.0 {
        (
            long_edge,
            (long_edge as f32 / item.aspect_ratio).round() as u32,
        )
    } else {
        (
            (long_edge as f32 * item.aspect_ratio).round() as u32,
            long_edge,
        )
    };
    let png = video_duration.is_none() && random.below(100) == 0;
    let (format, file_size) = match video_duration {
        Some(duration) => ("MP4", duration.as_secs() * 2_000_000),
        None if png => ("PNG", u64::from(width) * u64::from(height) * 2),
        None => (
            "JPEG",
            (f64::from(width) * f64::from(height) * (0.2 + random.unit() * 0.15)) as u64,
        ),
    };
    let f_number = *random.pick(&[1.68, 1.7, 2.2, 2.8, 4.0, 5.6, 8.0]);
    let exposure_time = 1.0 / *random.pick(&[15.0, 60.0, 125.0, 250.0, 640.0, 2000.0]);
    let iso = *random.pick(&[50, 100, 200, 400, 800, 1600]);
    let focal_length_35mm = *random.pick(&[13, 24, 24, 24, 35, 50, 113]);
    let place = demo_place(item.id);
    ItemDetails {
        captured_at: item.captured_at,
        badges,
        camera: Some(camera.to_owned()),
        f_number: Some(f_number),
        exposure_time: Some(exposure_time),
        iso: Some(iso),
        focal_length_35mm: Some(focal_length_35mm),
        position: place.map(|(_, position)| position),
        place_name: place.map(|(name, _)| name.to_owned()),
        tags: Vec::new(),
        pixel_size: Some((width, height)),
        file_size,
        format: format.to_owned(),
    }
}

/// 5×7 bitmaps of the digits 0 to 9, one row per byte, high bit first.
const DIGITS: [[u8; 7]; 10] = [
    [0x70, 0x88, 0x98, 0xA8, 0xC8, 0x88, 0x70],
    [0x20, 0x60, 0x20, 0x20, 0x20, 0x20, 0x70],
    [0x70, 0x88, 0x08, 0x10, 0x20, 0x40, 0xF8],
    [0xF8, 0x10, 0x20, 0x10, 0x08, 0x88, 0x70],
    [0x10, 0x30, 0x50, 0x90, 0xF8, 0x10, 0x10],
    [0xF8, 0x80, 0xF0, 0x08, 0x08, 0x88, 0x70],
    [0x30, 0x40, 0x80, 0xF0, 0x88, 0x88, 0x70],
    [0xF8, 0x08, 0x10, 0x20, 0x40, 0x40, 0x40],
    [0x70, 0x88, 0x88, 0x70, 0x88, 0x88, 0x70],
    [0x70, 0x88, 0x88, 0x78, 0x08, 0x10, 0x60],
];

/// An HSL colour as RGB, each from 0 to 1.
fn hsl(hue: f32, saturation: f32, lightness: f32) -> [f32; 3] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let channel = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        lightness - chroma / 2.0 * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}

/// A synthetic picture of item `number`, `aspect_ratio` wide, whose longer
/// edge is `edge` pixels: (width, height, opaque RGBA rows).
pub fn paint_thumbnail(number: u64, aspect_ratio: f32, edge: u32) -> (u32, u32, Vec<u8>) {
    let edge = edge.max(8);
    let (width, height) = if aspect_ratio >= 1.0 {
        (edge, ((edge as f32 / aspect_ratio).round() as u32).max(1))
    } else {
        (((edge as f32 * aspect_ratio).round() as u32).max(1), edge)
    };
    let mut random = Random(number.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let hue = random.unit() as f32 * 360.0;
    let start = hsl(hue, 0.42, 0.62);
    let end = hsl(
        (hue + 30.0 + random.unit() as f32 * 60.0) % 360.0,
        0.5,
        0.36,
    );
    let angle = random.unit() as f32 * TAU;
    let (dx, dy) = (angle.cos(), angle.sin());
    // Project each pixel on the gradient's direction, scaled to 0..1.
    let span = (width as f32 * dx.abs() + height as f32 * dy.abs()).max(1.0);
    let origin = (width as f32 * dx.min(0.0)) + (height as f32 * dy.min(0.0));

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let t = ((x as f32 * dx + y as f32 * dy - origin) / span).clamp(0.0, 1.0);
            let offset = ((y * width + x) * 4) as usize;
            for channel in 0..3 {
                let value = start[channel] + (end[channel] - start[channel]) * t;
                pixels[offset + channel] = (value * 255.0) as u8;
            }
            pixels[offset + 3] = 255;
        }
    }

    // The number, centred, about a quarter of the picture high, white
    // over a soft dark offset copy.
    let text = number.to_string();
    let scale = ((height as f32 * 0.24 / 7.0) as u32)
        .min(width * 9 / 10 / (6 * text.len() as u32).max(1))
        .max(1);
    let text_width = (6 * text.len() as u32 - 1) * scale;
    let left = width.saturating_sub(text_width) / 2;
    let top = height.saturating_sub(7 * scale) / 2;
    let shadow = scale.div_ceil(3);
    for (pass, color, shift) in [(0, [0u8, 0, 0], shadow), (1, [255u8, 255, 255], 0)] {
        for (position, digit) in text.bytes().enumerate() {
            let bitmap = DIGITS[usize::from(digit - b'0')];
            let digit_left = left + position as u32 * 6 * scale + shift;
            for (row, bits) in bitmap.iter().enumerate() {
                for column in 0..5 {
                    if bits & (0x80 >> column) == 0 {
                        continue;
                    }
                    let x0 = digit_left + column * scale;
                    let y0 = top + row as u32 * scale + shift;
                    for y in y0..(y0 + scale).min(height) {
                        for x in x0..(x0 + scale).min(width) {
                            let offset = ((y * width + x) * 4) as usize;
                            for channel in 0..3 {
                                pixels[offset + channel] = if pass == 0 {
                                    // Darken rather than paint black.
                                    pixels[offset + channel] / 2
                                } else {
                                    color[channel]
                                };
                            }
                        }
                    }
                }
            }
        }
    }
    (width, height, pixels)
}

/// A thumbnail to paint, and where to send it.
struct Job {
    number: u64,
    aspect_ratio: f32,
    edge: u32,
    reply: async_channel::Sender<gdk::Texture>,
}

#[derive(Default)]
struct QueueState {
    jobs: Vec<Job>,
    closed: bool,
}

/// The painters' shared queue, newest request last.
#[derive(Default)]
struct PaintQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl PaintQueue {
    fn push(&self, job: Job) {
        let mut state = self.state.lock().expect("paint queue lock");
        if state.jobs.len() >= QUEUE_PRUNE_LENGTH {
            state.jobs.retain(|job| !job.reply.is_closed());
        }
        state.jobs.push(job);
        drop(state);
        self.ready.notify_one();
    }

    /// The newest job still waited on, or `None` once the queue closes.
    fn pop(&self) -> Option<Job> {
        let mut state = self.state.lock().expect("paint queue lock");
        loop {
            if state.closed {
                return None;
            }
            while let Some(job) = state.jobs.pop() {
                if !job.reply.is_closed() {
                    return Some(job);
                }
            }
            state = self.ready.wait(state).expect("paint queue lock");
        }
    }

    fn close(&self) {
        self.state.lock().expect("paint queue lock").closed = true;
        self.ready.notify_all();
    }
}

fn paint(job: &Job) -> gdk::Texture {
    let (width, height, pixels) = paint_thumbnail(job.number, job.aspect_ratio, job.edge);
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8a8Premultiplied,
        &glib::Bytes::from_owned(pixels),
        width as usize * 4,
    )
    .upcast()
}

/// The synthetic library behind `glister --demo`.
pub struct DemoSource {
    items: Arc<OnceLock<Vec<TimelineItem>>>,
    /// Whether the timeline was handed out: it never changes after.
    delivered: Cell<bool>,
    /// Closes once `items` is set.
    generated: async_channel::Receiver<()>,
    queue: Arc<PaintQueue>,
    /// The viewer's blurred fill, for this run only.
    blurred_fill: Cell<bool>,
    /// Whether exported copies list tags, for this run only.
    export_tags: Cell<bool>,
    /// Whether shared copies leave without location, for this run only.
    remove_location: Cell<bool>,
    /// Whether exported copies carry no metadata, for this run only.
    remove_all_metadata: Cell<bool>,
    tag_suggestions: Cell<bool>,
    /// Whether videos play on hover, for this run only.
    play_videos_on_hover: Cell<bool>,
    background_usage: Cell<crate::source::BackgroundUsage>,
    /// Made from the items' gaps once they are generated.
    events: std::cell::OnceCell<MemoryEvents>,
    /// Whether a person's page opens on their faces, for this run only.
    person_page_faces: Cell<bool>,
    grid_labels: Cell<GridLabels>,
    place_map: Cell<PlaceMap>,
    /// How photos are shrunk, for this run only.
    photo_rescaling: Cell<PhotoRescaling>,
    /// How videos are re-encoded, for this run only.
    video_rescaling: Cell<VideoRescaling>,
    albums: MemoryAlbums,
    tags: MemoryTags,
    trash: MemoryTrash,
}

/// Albums kept in memory, for one run: the demo's, and the tests'.
#[derive(Default)]
pub(crate) struct MemoryAlbums {
    albums: RefCell<Vec<(Album, Vec<ItemId>)>>,
    last_id: Cell<u64>,
}

impl MemoryAlbums {
    /// Every album, as the sidebar lists them: the folders and the albums
    /// at the top by name, each folder's albums together, by name.
    pub fn albums(&self) -> Vec<Album> {
        let mut albums: Vec<Album> = self
            .albums
            .borrow()
            .iter()
            .map(|(album, _)| album.clone())
            .collect();
        albums.sort_by_key(|album| {
            let name = album.name.to_lowercase();
            match &album.folder {
                Some(folder) => (folder.to_lowercase(), false, folder.clone(), name),
                None => (name.clone(), true, String::new(), name),
            }
        });
        albums
    }

    pub fn items(&self, album: AlbumId) -> Vec<ItemId> {
        self.albums
            .borrow()
            .iter()
            .find(|(known, _)| known.id == album)
            .map(|(_, items)| items.clone())
            .unwrap_or_default()
    }

    pub fn create(&self, name: String, items: Vec<ItemId>) -> AlbumId {
        self.push(name, None, items)
    }

    /// A new smart album named `name`, saving the search `query`.
    pub fn create_smart(&self, name: String, query: String) -> AlbumId {
        self.push(name, Some(query), Vec::new())
    }

    fn push(&self, name: String, query: Option<String>, items: Vec<ItemId>) -> AlbumId {
        let id = AlbumId(self.last_id.get() + 1);
        self.last_id.set(id.0);
        let album = Album {
            id,
            name,
            query,
            folder: None,
        };
        self.albums.borrow_mut().push((album, items));
        id
    }

    /// The search `album` saves, if it is a smart album.
    pub fn query(&self, album: AlbumId) -> Option<String> {
        self.albums
            .borrow()
            .iter()
            .find(|(known, _)| known.id == album)
            .and_then(|(known, _)| known.query.clone())
    }

    /// Applies `change`; returns the items it changed. Favourites and
    /// hidden items need nothing, as the timeline is never read again: all
    /// of them count as changed. The Trash's changes are [`MemoryTrash`]'s: none here.
    pub fn change(&self, change: LibraryChange) -> Result<Vec<ItemId>, String> {
        let id = match &change {
            LibraryChange::Favourite { items, .. } | LibraryChange::Hidden { items, .. } => {
                return Ok(items.clone());
            }
            LibraryChange::MoveToTrash(_)
            | LibraryChange::Restore(_)
            | LibraryChange::Relink(_)
            | LibraryChange::PutBack(_)
            | LibraryChange::RenameEvent { .. }
            | LibraryChange::SetEventKey { .. }
            | LibraryChange::PlaceInEvents(_)
            | LibraryChange::AddTag { .. }
            | LibraryChange::RemoveTag { .. }
            | LibraryChange::RenameTag { .. }
            | LibraryChange::DeleteTag(_)
            | LibraryChange::RestoreTags(_)
            | LibraryChange::PlaceTags(_) => return Ok(Vec::new()),
            LibraryChange::PlaceAlbums(places) => {
                let mut albums = self.albums.borrow_mut();
                if let Some((gone, _)) = places
                    .iter()
                    .find(|(album, _)| !albums.iter().any(|(known, _)| known.id == *album))
                {
                    return Err(format!("The album {} no longer exists.", gone.0));
                }
                for (album, _) in albums.iter_mut() {
                    if let Some((_, folder)) = places.iter().find(|(placed, _)| *placed == album.id)
                    {
                        album.folder.clone_from(folder);
                    }
                }
                return Ok(Vec::new());
            }
            LibraryChange::RestoreAlbum {
                album,
                name,
                query,
                folder,
                items,
            } => {
                let mut albums = self.albums.borrow_mut();
                if albums.iter().any(|(known, _)| known.id == *album) {
                    return Err("The album exists already.".to_owned());
                }
                let restored = Album {
                    id: *album,
                    name: name.clone(),
                    query: query.clone(),
                    folder: folder.clone(),
                };
                // A smart album holds no item by hand.
                let items = if query.is_some() {
                    Vec::new()
                } else {
                    items.clone()
                };
                albums.push((restored, items.clone()));
                return Ok(items);
            }
            LibraryChange::AddToAlbum { album, .. }
            | LibraryChange::RemoveFromAlbum { album, .. }
            | LibraryChange::RenameAlbum { album, .. }
            | LibraryChange::DeleteAlbum(album) => *album,
        };
        let mut albums = self.albums.borrow_mut();
        let index = albums
            .iter()
            .position(|(album, _)| album.id == id)
            .ok_or_else(|| "The album no longer exists.".to_owned())?;
        let (album, held) = &mut albums[index];
        let mut changed = Vec::new();
        match change {
            LibraryChange::Favourite { .. }
            | LibraryChange::Hidden { .. }
            | LibraryChange::MoveToTrash(_)
            | LibraryChange::Restore(_)
            | LibraryChange::Relink(_)
            | LibraryChange::PutBack(_)
            | LibraryChange::RenameEvent { .. }
            | LibraryChange::SetEventKey { .. }
            | LibraryChange::PlaceInEvents(_)
            | LibraryChange::RestoreAlbum { .. }
            | LibraryChange::PlaceAlbums(_)
            | LibraryChange::AddTag { .. }
            | LibraryChange::RemoveTag { .. }
            | LibraryChange::RenameTag { .. }
            | LibraryChange::DeleteTag(_)
            | LibraryChange::RestoreTags(_)
            | LibraryChange::PlaceTags(_) => {}
            LibraryChange::AddToAlbum { items, .. } if album.query.is_none() => {
                for item in items {
                    if !held.contains(&item) {
                        held.push(item);
                        changed.push(item);
                    }
                }
            }
            // A smart album takes none.
            LibraryChange::AddToAlbum { .. } => {}
            LibraryChange::RemoveFromAlbum { items, .. } => {
                changed = items
                    .into_iter()
                    .filter(|item| held.contains(item))
                    .collect();
                held.retain(|item| !changed.contains(item));
            }
            LibraryChange::RenameAlbum { name, .. } => album.name = name,
            LibraryChange::DeleteAlbum(_) => {
                changed = albums.remove(index).1;
            }
        }
        Ok(changed)
    }
}

/// The Trash kept in memory, for one run: the demo's, and the tests'.
/// Deleting an item for good only forgets it: there is no file.
#[derive(Default)]
pub(crate) struct MemoryTrash {
    trashed: RefCell<HashSet<ItemId>>,
}

impl MemoryTrash {
    /// The items of `library` in the Trash, in its order.
    pub fn items(&self, library: &[TimelineItem]) -> Vec<TimelineItem> {
        let trashed = self.trashed.borrow();
        library
            .iter()
            .filter(|item| trashed.contains(&item.id))
            .cloned()
            .collect()
    }

    /// Applies `change`, if it moves items to the Trash or out of it;
    /// returns the items it changed.
    pub fn change(&self, change: &LibraryChange) -> Vec<ItemId> {
        let mut trashed = self.trashed.borrow_mut();
        match change {
            LibraryChange::MoveToTrash(items) => items
                .iter()
                .copied()
                .filter(|item| trashed.insert(*item))
                .collect(),
            LibraryChange::Restore(items) => items
                .iter()
                .copied()
                .filter(|item| trashed.remove(item))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether nothing is in the Trash.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.trashed.borrow().is_empty()
    }

    /// Deletes for good those of `items` in the Trash; returns them.
    pub fn delete(&self, items: Vec<ItemId>) -> Vec<ItemId> {
        let mut trashed = self.trashed.borrow_mut();
        items
            .into_iter()
            .filter(|item| trashed.remove(item))
            .collect()
    }
}

impl DemoSource {
    /// Start generating the library and the thumbnail painters.
    pub fn new() -> Self {
        let items = Arc::new(OnceLock::new());
        let (done, generated) = async_channel::bounded::<()>(1);
        let target = items.clone();
        thread::Builder::new()
            .name("glister-demo-items".to_owned())
            .spawn(move || {
                let mut items = generate_items(DEMO_ITEMS, 0x5EED);
                for item in &mut items {
                    item.located = demo_place(item.id).is_some();
                }
                let _ = target.set(items);
                drop(done);
            })
            .expect("spawn the demo item generator");
        let queue = Arc::new(PaintQueue::default());
        for index in 0..PAINTER_THREADS {
            let queue = queue.clone();
            thread::Builder::new()
                .name(format!("glister-demo-paint-{index}"))
                .spawn(move || {
                    while let Some(job) = queue.pop() {
                        let _ = job.reply.try_send(paint(&job));
                    }
                })
                .expect("spawn a demo thumbnail painter");
        }
        Self {
            items,
            delivered: Cell::new(false),
            generated,
            queue,
            blurred_fill: Cell::new(true),
            export_tags: Cell::new(false),
            remove_location: Cell::new(true),
            remove_all_metadata: Cell::new(false),
            tag_suggestions: Cell::new(true),
            play_videos_on_hover: Cell::new(true),
            background_usage: Cell::default(),
            events: std::cell::OnceCell::new(),
            person_page_faces: Cell::new(false),
            grid_labels: Cell::default(),
            place_map: Cell::default(),
            photo_rescaling: Cell::default(),
            video_rescaling: Cell::default(),
            albums: MemoryAlbums::default(),
            tags: demo_tags(),
            trash: MemoryTrash::default(),
        }
    }

    /// The library and its events, once generated.
    fn library(&self) -> (&[TimelineItem], Option<&MemoryEvents>) {
        match self.items.get() {
            Some(items) => (
                items,
                Some(self.events.get_or_init(|| MemoryEvents::by_gaps(items))),
            ),
            None => (&[], None),
        }
    }

    fn item(&self, id: ItemId) -> Option<&TimelineItem> {
        let items = self.items.get()?;
        // Items are numbered from the oldest, which is last.
        let index = items.len().checked_sub(usize::try_from(id.0).ok()?)?;
        items.get(index).filter(|item| item.id == id)
    }
}

/// A few tags on the demo's items, one under another.
fn demo_tags() -> MemoryTags {
    let tags = MemoryTags::default();
    let ids = |range: std::ops::Range<u64>, step: usize| -> Vec<ItemId> {
        range.step_by(step).map(ItemId).collect()
    };
    let made = tags
        .create("Places", None, &[])
        .and_then(|places| {
            tags.create("Paris", Some(places), &ids(49_900..50_000, 1))?;
            tags.create("Lakeshore", Some(places), &ids(49_500..49_700, 3))
        })
        .and_then(|_| tags.create("Family", None, &ids(48_000..50_001, 9)));
    debug_assert!(made.is_ok(), "{made:?}");
    tags
}

/// What the grid shows over `item`'s thumbnail: the place its details
/// name, by its own name alone, and its `tags`. `None` with neither.
pub(crate) fn labels_for(item: &TimelineItem, tags: &MemoryTags) -> Option<ItemLabels> {
    let place = details_for(item)
        .place_name
        .and_then(|name| name.split(',').next().map(str::to_owned));
    let tags = tags.names(item.id);
    (place.is_some() || !tags.is_empty()).then_some(ItemLabels {
        id: item.id,
        place,
        tags,
    })
}

impl Default for DemoSource {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DemoSource {
    fn drop(&mut self) {
        self.queue.close();
    }
}

impl LibrarySource for DemoSource {
    fn timeline(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        if self.delivered.replace(true) {
            return Box::pin(std::future::pending());
        }
        let items = self.items.clone();
        let generated = self.generated.clone();
        Box::pin(async move {
            // The generator drops its end of the channel once done.
            let _ = generated.recv().await;
            Ok(items.get().cloned().unwrap_or_default())
        })
    }

    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>> {
        let details = self.item(id).map(|item| ItemDetails {
            tags: self.tags.names(id),
            ..details_for(item)
        });
        Box::pin(std::future::ready(details))
    }

    fn labels(&self, ids: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemLabels>, String>> {
        let labels = ids
            .iter()
            .filter_map(|id| labels_for(self.item(*id)?, &self.tags))
            .collect();
        Box::pin(std::future::ready(Ok(labels)))
    }

    /// A painting: the demo's items have no file, so none is missing.
    fn thumbnail(
        &self,
        id: ItemId,
        edge: u32,
    ) -> LocalFuture<Result<gdk::Texture, crate::source::NoThumbnail>> {
        let unavailable = crate::source::NoThumbnail::Unavailable;
        let Some(item) = self.item(id) else {
            return Box::pin(std::future::ready(Err(unavailable)));
        };
        let (reply, texture) = async_channel::bounded(1);
        self.queue.push(Job {
            number: id.0,
            aspect_ratio: item.aspect_ratio,
            edge,
            reply,
        });
        Box::pin(async move { texture.recv().await.map_err(|_| unavailable) })
    }

    /// A larger painting, as a photo would be.
    fn picture(&self, id: ItemId) -> LocalFuture<Option<gdk::Texture>> {
        match self.item(id) {
            Some(_) => {
                let painting = self.thumbnail(id, DEMO_PICTURE_EDGE);
                Box::pin(async move { painting.await.ok() })
            }
            None => Box::pin(std::future::ready(None)),
        }
    }

    /// The demo's videos have no file: they show their poster.
    fn video(&self, _id: ItemId) -> LocalFuture<Option<PathBuf>> {
        Box::pin(std::future::ready(None))
    }

    /// The demo's photos have no file, so no Motion Photo clip.
    /// The demo's videos have no file, so no frame either.
    fn video_strip(
        &self,
        _id: ItemId,
        _count: u32,
        _frame: Box<dyn Fn(u32, gdk::Texture)>,
    ) -> LocalFuture<()> {
        Box::pin(std::future::ready(()))
    }

    fn motion_video(&self, _id: ItemId) -> LocalFuture<Option<EmbeddedVideo>> {
        Box::pin(std::future::ready(None))
    }

    /// The demo's items have no file: there is nothing to share.
    fn originals(&self, _ids: &[ItemId]) -> Vec<PathBuf> {
        Vec::new()
    }

    fn edited(&self, _ids: &[ItemId]) -> std::collections::HashSet<ItemId> {
        std::collections::HashSet::new()
    }

    fn is_empty(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(false)))
    }

    fn viewer_blurred_fill(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.blurred_fill.get())))
    }

    fn set_viewer_blurred_fill(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.blurred_fill.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn export_tags(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.export_tags.get())))
    }

    fn set_export_tags(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.export_tags.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn remove_location(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.remove_location.get())))
    }

    fn set_remove_location(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.remove_location.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn tag_suggestions_enabled(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.tag_suggestions.get())))
    }

    fn set_tag_suggestions_enabled(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.tag_suggestions.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn remove_all_metadata(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.remove_all_metadata.get())))
    }

    fn set_remove_all_metadata(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.remove_all_metadata.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn play_videos_on_hover(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.play_videos_on_hover.get())))
    }

    fn background_usage(&self) -> LocalFuture<Result<crate::source::BackgroundUsage, String>> {
        Box::pin(std::future::ready(Ok(self.background_usage.get())))
    }

    fn set_background_usage(
        &self,
        usage: crate::source::BackgroundUsage,
    ) -> LocalFuture<Result<(), String>> {
        self.background_usage.set(usage);
        Box::pin(std::future::ready(Ok(())))
    }

    /// As on a 16-thread machine.
    fn background_threads(&self, usage: crate::source::BackgroundUsage) -> (usize, usize) {
        use crate::source::BackgroundUsage::{Aggressive, Balanced, Innocuous};
        let threads = match usage {
            Innocuous => 1,
            Balanced => 6,
            Aggressive => 14,
        };
        (threads, 16)
    }

    fn set_play_videos_on_hover(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.play_videos_on_hover.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn person_page_faces(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(self.person_page_faces.get())))
    }

    fn set_person_page_faces(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.person_page_faces.set(on);
        Box::pin(std::future::ready(Ok(())))
    }

    fn grid_labels(&self) -> LocalFuture<Result<GridLabels, String>> {
        Box::pin(std::future::ready(Ok(self.grid_labels.get())))
    }

    fn set_grid_labels(&self, labels: GridLabels) -> LocalFuture<Result<(), String>> {
        self.grid_labels.set(labels);
        Box::pin(std::future::ready(Ok(())))
    }

    fn place_map(&self) -> LocalFuture<Result<PlaceMap, String>> {
        Box::pin(std::future::ready(Ok(self.place_map.get())))
    }

    fn set_place_map(&self, map: PlaceMap) -> LocalFuture<Result<(), String>> {
        self.place_map.set(map);
        Box::pin(std::future::ready(Ok(())))
    }

    fn shotwell(&self) -> LocalFuture<Result<ShotwellSearch, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn change_dates(
        &self,
        _ids: Vec<ItemId>,
        _change: DateChange,
    ) -> LocalFuture<Result<DatesChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's dates cannot change.".to_owned(),
        )))
    }

    fn restore_dates(
        &self,
        _dates: Vec<StoredDate>,
    ) -> LocalFuture<Result<Vec<(ItemId, LocalDateTime)>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's dates cannot change.".to_owned(),
        )))
    }

    fn selection_places(&self, ids: Vec<ItemId>) -> LocalFuture<Result<SelectionPlaces, String>> {
        Box::pin(std::future::ready(Ok(SelectionPlaces {
            unlocated: ids,
            ..SelectionPlaces::default()
        })))
    }

    fn atlas(&self) -> LocalFuture<Atlas> {
        Box::pin(std::future::ready(Atlas::default()))
    }

    fn find_places(&self, _text: String) -> LocalFuture<Result<Vec<PlaceChoice>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no place names.".to_owned(),
        )))
    }

    fn set_place(
        &self,
        _ids: Vec<ItemId>,
        _position: Position,
    ) -> LocalFuture<Result<PlacesChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's places cannot change.".to_owned(),
        )))
    }

    fn restore_places(
        &self,
        _places: Vec<StoredPlace>,
    ) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's places cannot change.".to_owned(),
        )))
    }

    /// The demo's videos have no files.
    fn edit_videos(
        &self,
        _ids: Vec<ItemId>,
        _edit: VideoEdit,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    /// The demo's pictures are painted, each in its one shape.
    fn rotate(&self, _ids: Vec<ItemId>, _turn: Turn) -> LocalFuture<Result<Rotated, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be rotated.".to_owned(),
        )))
    }

    fn restore_orientations(
        &self,
        _orientations: Vec<StoredOrientation>,
    ) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be rotated.".to_owned(),
        )))
    }

    fn edit(
        &self,
        _id: ItemId,
        _long_edge: u32,
    ) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn set_colours(
        &self,
        _id: ItemId,
        _colours: Colours,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn set_crop(&self, _id: ItemId, _crop: Crop) -> LocalFuture<Result<EditsChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn set_red_eyes(
        &self,
        _id: ItemId,
        _eyes: Vec<StoredEye>,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn revert_edits(&self, _id: ItemId) -> LocalFuture<Result<EditsChanged, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn restore_edits(&self, _edits: Vec<StoredEdits>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library's pictures cannot be edited.".to_owned(),
        )))
    }

    fn import_shotwell(
        &self,
        _step: Box<dyn Fn(ImportStep)>,
    ) -> LocalFuture<Result<ImportReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn library_folder(&self) -> LocalFuture<Result<Option<PathBuf>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn set_library_folder(&self, _folder: PathBuf) -> LocalFuture<Result<(), String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn add_found_files(
        &self,
        _step: Box<dyn Fn(FolderScanStep)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FoundFiles>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no folder.".to_owned()
        )))
    }

    fn keep_organised(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(false)))
    }

    fn set_keep_organised(&self, _on: bool) -> LocalFuture<Result<(), String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files to organise.".to_owned(),
        )))
    }

    fn organise(
        &self,
        _progress: Box<dyn Fn(OrganiseProgress)>,
        _pause: Arc<AtomicBool>,
        _stop: Arc<AtomicBool>,
    ) -> LocalFuture<Result<OrganiseReport, String>> {
        // Its files are left alone, and nothing is left to finish.
        Box::pin(std::future::ready(Ok(OrganiseReport::default())))
    }

    fn scan_folder(
        &self,
        _from: ImportFrom,
        _step: Box<dyn Fn(FolderScanStep)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FolderScan>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn scanned_thumbnail(
        &self,
        _index: u32,
        _edge: u32,
    ) -> LocalFuture<Result<gdk::Texture, crate::source::NoThumbnail>> {
        Box::pin(std::future::ready(Err(
            crate::source::NoThumbnail::Unavailable,
        )))
    }

    fn import_folder(
        &self,
        _chosen: Vec<u32>,
        _delete_from_device: bool,
        _progress: Box<dyn Fn(FolderProgress)>,
        _in_library: Box<dyn Fn(u32)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<FolderReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library imports nothing.".to_owned()
        )))
    }

    fn export_sizes(&self, _items: Vec<ItemId>) -> LocalFuture<Result<Vec<ExportSize>, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    fn export(
        &self,
        _items: Vec<ItemId>,
        _settings: ExportSettings,
        _progress: Box<dyn Fn(ExportProgress)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ExportReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files to export.".to_owned(),
        )))
    }

    fn events(&self) -> LocalFuture<Result<Vec<Event>, String>> {
        let (library, events) = self.library();
        let listed = events.map_or_else(Vec::new, |events| events.events(library, &self.trash));
        Box::pin(std::future::ready(Ok(listed)))
    }

    fn event_items(&self, event: EventId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let (library, events) = self.library();
        let items =
            events.map_or_else(Vec::new, |events| events.items(event, library, &self.trash));
        Box::pin(std::future::ready(Ok(items)))
    }

    fn merge_events(&self, events: Vec<EventId>) -> LocalFuture<Result<EventsChanged, String>> {
        let (library, known) = self.library();
        let merged = match known {
            Some(known) => known.merge(&events, library, &self.trash),
            None => Err("The event no longer exists.".to_owned()),
        };
        Box::pin(std::future::ready(merged))
    }

    fn move_to_new_event(&self, items: Vec<ItemId>) -> LocalFuture<Result<EventsChanged, String>> {
        let moved = match self.library().1 {
            Some(events) => events.move_to_new(&items),
            None => Err("The demo library has no events.".to_owned()),
        };
        Box::pin(std::future::ready(moved))
    }

    fn albums(&self) -> LocalFuture<Result<Vec<Album>, String>> {
        Box::pin(std::future::ready(Ok(self.albums.albums())))
    }

    fn album_items(&self, album: AlbumId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        match self.albums.query(album) {
            Some(query) => self.search(query),
            None => Box::pin(std::future::ready(Ok(self.albums.items(album)))),
        }
    }

    fn create_album(
        &self,
        name: String,
        items: Vec<ItemId>,
    ) -> LocalFuture<Result<AlbumId, String>> {
        Box::pin(std::future::ready(Ok(self.albums.create(name, items))))
    }

    fn create_smart_album(
        &self,
        name: String,
        query: String,
    ) -> LocalFuture<Result<AlbumId, String>> {
        Box::pin(std::future::ready(Ok(self
            .albums
            .create_smart(name, query))))
    }

    fn tags(&self) -> LocalFuture<Result<Vec<Tag>, String>> {
        Box::pin(std::future::ready(Ok(self.tags.tags())))
    }

    fn tag_items(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Ok(self.tags.items(tag))))
    }

    /// The photos without the tag, a few, as if alike.
    fn tag_suggestions(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let tagged = self.tags.items(tag);
        let items: Vec<ItemId> = self
            .items
            .get()
            .into_iter()
            .flatten()
            .map(|item| item.id)
            .filter(|id| !tagged.contains(id))
            .take(24)
            .collect();
        Box::pin(std::future::ready(Ok(items)))
    }

    fn tagged_count(&self, tag: TagId) -> LocalFuture<Result<u32, String>> {
        Box::pin(std::future::ready(Ok(self.tags.tagged_count(tag))))
    }

    fn create_tag(&self, name: String, items: Vec<ItemId>) -> LocalFuture<Result<TagId, String>> {
        Box::pin(std::future::ready(self.tags.create(&name, None, &items)))
    }

    fn delete_tag(&self, tag: TagId) -> LocalFuture<Result<Vec<DeletedTag>, String>> {
        Box::pin(std::future::ready(self.tags.delete(tag)))
    }

    fn move_tags(
        &self,
        tags: Vec<TagId>,
        parent: Option<TagId>,
        folder: Option<String>,
    ) -> LocalFuture<Result<TagsMoved, String>> {
        Box::pin(std::future::ready(self.tags.move_tags(
            &tags,
            parent,
            folder.as_deref(),
        )))
    }

    fn change(&self, change: LibraryChange) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let changed = match change {
            LibraryChange::MoveToTrash(_) | LibraryChange::Restore(_) => {
                Ok(self.trash.change(&change))
            }
            LibraryChange::AddTag { .. }
            | LibraryChange::RemoveTag { .. }
            | LibraryChange::RenameTag { .. }
            | LibraryChange::DeleteTag(_)
            | LibraryChange::RestoreTags(_)
            | LibraryChange::PlaceTags(_) => self.tags.change(change),
            LibraryChange::RenameEvent { .. }
            | LibraryChange::SetEventKey { .. }
            | LibraryChange::PlaceInEvents(_) => match self.library().1 {
                Some(events) => events.change(change),
                None => Err("The event no longer exists.".to_owned()),
            },
            _ => self.albums.change(change),
        };
        Box::pin(std::future::ready(changed))
    }

    fn relink(
        &self,
        _item: ItemId,
        _file: PathBuf,
    ) -> LocalFuture<Result<crate::source::Relinked, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    fn replace_file(&self, _item: ItemId, _file: PathBuf) -> LocalFuture<Result<ItemId, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    fn missing_originals(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn changed_files(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn rebuild_thumbnails(&self, _items: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn photo_rescaling(&self) -> LocalFuture<Result<PhotoRescaling, String>> {
        Box::pin(std::future::ready(Ok(self.photo_rescaling.get())))
    }

    fn set_photo_rescaling(&self, rescaling: PhotoRescaling) -> LocalFuture<Result<(), String>> {
        self.photo_rescaling.set(rescaling);
        Box::pin(std::future::ready(Ok(())))
    }

    /// The demo's items have no files: none is heavy.
    fn heavy_pictures(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn shrink(
        &self,
        _items: Vec<ItemId>,
        _progress: Box<dyn Fn(ShrinkProgress)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    fn video_rescaling(&self) -> LocalFuture<Result<VideoRescaling, String>> {
        Box::pin(std::future::ready(Ok(self.video_rescaling.get())))
    }

    fn set_video_rescaling(&self, rescaling: VideoRescaling) -> LocalFuture<Result<(), String>> {
        self.video_rescaling.set(rescaling);
        Box::pin(std::future::ready(Ok(())))
    }

    /// The demo's items have no files: none is heavy.
    fn heavy_videos(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn shrink_videos(
        &self,
        _items: Vec<ItemId>,
        _progress: Box<dyn Fn(ShrinkProgress)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        Box::pin(std::future::ready(Err(
            "The demo library has no files.".to_owned()
        )))
    }

    fn remove_from_library(&self, _items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn trash(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        // Nothing is in the Trash before the library is generated.
        let library = self.items.get().map_or(&[][..], Vec::as_slice);
        Box::pin(std::future::ready(Ok(self.trash.items(library))))
    }

    /// A camera photo's size per item.
    fn trash_size(&self) -> LocalFuture<Result<u64, String>> {
        let library = self.items.get().map_or(&[][..], Vec::as_slice);
        let count = self.trash.items(library).len() as u64;
        Box::pin(std::future::ready(Ok(count * 4_200_000)))
    }

    fn search(&self, query: String) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let (items, events) = self.library();
        let no_events = MemoryEvents::default();
        let events = events.unwrap_or(&no_events);
        let found = search(items, events, &self.albums, &self.tags, &self.trash, &query);
        Box::pin(std::future::ready(Ok(found)))
    }

    fn on_this_day(&self, today: LocalDateTime) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let items = self.items.get().map(Vec::as_slice).unwrap_or_default();
        Box::pin(std::future::ready(Ok(on_this_day(
            items,
            &self.trash,
            today,
        ))))
    }

    fn nearby(&self, item: ItemId, metres: u32) -> LocalFuture<Result<NearbyItems, String>> {
        let library = self.items.get().map(Vec::as_slice).unwrap_or_default();
        let items = nearby(library, &self.trash, item, metres, |id| {
            demo_place(id).map(|(_, position)| position)
        });
        let place = demo_place(item)
            .and_then(|(name, _)| name.split(',').next())
            .map(str::to_owned);
        Box::pin(std::future::ready(Ok(NearbyItems { place, items })))
    }

    fn located(&self) -> LocalFuture<Result<Vec<Located>, String>> {
        let library = self.items.get().map(Vec::as_slice).unwrap_or_default();
        let located = located(library, &self.trash, |id| {
            demo_place(id).map(|(_, position)| position)
        });
        Box::pin(std::future::ready(Ok(located)))
    }

    fn delete_for_good(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        Box::pin(std::future::ready(Ok(self.trash.delete(items))))
    }

    /// The demo library's pictures are all different: none is a copy.
    fn duplicates(&self) -> LocalFuture<Result<Vec<DuplicateGroup>, String>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn duplicates_changed(&self) -> LocalFuture<()> {
        Box::pin(std::future::pending())
    }

    fn keep_duplicate(
        &self,
        _group: Vec<ItemId>,
        _keep: ItemId,
    ) -> LocalFuture<Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn dismiss_duplicates(&self, _group: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn remove_duplicates(
        &self,
        _removals: Vec<DuplicateRemoval>,
    ) -> LocalFuture<Result<RemovedDuplicates, String>> {
        Box::pin(std::future::ready(Ok(RemovedDuplicates::default())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_library_spans_2002_to_2026_newest_first() {
        let items = generate_items(DEMO_ITEMS, 0x5EED);
        assert_eq!(items.len(), DEMO_ITEMS);
        assert_eq!(items.first().map(|i| i.id), Some(ItemId(DEMO_ITEMS as u64)));
        assert_eq!(items.last().map(|i| i.id), Some(ItemId(1)));
        assert!(
            items
                .windows(2)
                .all(|w| w[0].captured_at >= w[1].captured_at)
        );
        let newest = items[0].captured_at.civil().year;
        let oldest = items[items.len() - 1].captured_at.civil().year;
        assert_eq!((oldest, newest), (2002, 2026));

        let videos = items
            .iter()
            .filter(|i| matches!(i.kind, MediaKind::Video { .. }))
            .count();
        let share = videos as f64 / items.len() as f64;
        assert!((0.03..0.05).contains(&share), "video share {share}");
        let shapes: std::collections::HashSet<u32> =
            items.iter().map(|i| i.aspect_ratio.to_bits()).collect();
        assert!(shapes.len() >= 8);

        // Undated scans, placed at their import; hundreds of imports.
        let undated: Vec<_> = items.iter().filter(|i| !i.dated).collect();
        assert_eq!(undated.len(), DEMO_ITEMS / 50);
        assert!(undated.iter().all(|i| i.captured_at.0 >= i.import.0));
        let imports: HashSet<ImportBatch> = items.iter().map(|i| i.import).collect();
        assert!(imports.len() > 200, "{} imports", imports.len());
    }

    #[test]
    fn a_painted_thumbnail_has_the_item_shape_and_its_number() {
        let (width, height, pixels) = paint_thumbnail(12345, 4.0 / 3.0, 256);
        assert_eq!((width, height), (256, 192));
        assert_eq!(pixels.len(), 256 * 192 * 4);
        assert!(pixels.chunks(4).all(|p| p[3] == 255));
        // The digits are pure white somewhere in the middle row band.
        let white = pixels
            .chunks(4)
            .filter(|p| p[..3] == [255, 255, 255])
            .count();
        assert!(white > 100, "{white} white pixels");

        let (width, height, _) = paint_thumbnail(7, 9.0 / 16.0, 128);
        assert_eq!((width, height), (72, 128));
    }

    #[test]
    fn details_follow_the_item() {
        let items = generate_items(2000, 3);
        for item in &items {
            let details = details_for(item);
            assert_eq!(details.captured_at, item.captured_at);
            let (width, height) = details.pixel_size.expect("size");
            let ratio = width as f32 / height as f32;
            assert!((ratio - item.aspect_ratio).abs() < 0.01);
            if matches!(item.kind, MediaKind::Video { .. }) {
                assert_eq!(details.format, "MP4");
            }
        }
    }

    #[test]
    fn hsl_matches_known_colours() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(close(hsl(0.0, 1.0, 0.5), [1.0, 0.0, 0.0]));
        assert!(close(hsl(120.0, 1.0, 0.5), [0.0, 1.0, 0.0]));
        assert!(close(hsl(240.0, 1.0, 0.25), [0.0, 0.0, 0.5]));
        assert!(close(hsl(0.0, 0.0, 0.7), [0.7, 0.7, 0.7]));
    }
}
