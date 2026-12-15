// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window over a small library, in a real GTK main loop. Run
//! under `xvfb-run` with `GDK_BACKEND=x11` so no window reaches the
//! desktop. The GTK test harness runs these on one thread.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    demo::{MemoryAlbums, MemoryEvents, MemoryTags, MemoryTrash, details_for, generate_items},
    face_avatar::FaceAvatar,
    header_actions::HeaderActions,
    layout::TileStyle,
    people_source::{
        FaceBox, FaceId, FaceInfo, FaceRef, Group, GroupId, PeopleChange, PeopleOverview,
        PeopleSource, Person, PersonId, ScanStatus,
    },
    settings_window::Tab,
    shortcuts::{self, Scope},
    source::{
        Album, AlbumId, Atlas, Colours, Crop, CropFrame, DateChange, DatesChanged, DeletedTag,
        DuplicateGroup, DuplicateRemoval, EditsChanged, EmbeddedVideo, Event, EventId,
        EventsChanged, ExportFailure, ExportMetadata, ExportProgress, ExportReport, ExportSettings,
        ExportSize, FolderFailure, FolderProgress, FolderReport, FolderScan, FolderScanStep,
        FoundFiles, FractionRect, GridLabels, HeavyItem, ImportBatch, ImportFrom, ImportReport,
        ImportStep, ItemDetails, ItemId, ItemLabels, LibraryChange, LibrarySource, LocalDateTime,
        LocalFuture, Located, NearbyItems, NoThumbnail, OrganiseProgress, OrganiseReport,
        PhotoEditor, PhotoRescaling, PlaceChoice, PlaceMap, PlacesChanged, Position,
        RemovedDuplicates, Rotated, ScannedFile, SelectionPlaces, ShotwellLibrary, ShotwellSearch,
        ShownEye, ShrinkProgress, ShrinkReport, StoredDate, StoredEdits, StoredEye,
        StoredOrientation, StoredPlace, Tag, TagId, TagsMoved, TimelineItem, Turn, VideoEdit,
        VideoRescaling,
    },
    tile::Tile,
    timeline_view::TimelineView,
};

mod accessibility;
mod changed;
mod crop;
mod duplicates;
mod edit;
mod events;
mod folders;
mod header;
mod heavy;
mod hidden;
mod hover_preview;
mod labels;
mod missing;
mod nearby;
mod on_this_day;
mod people_changes;
mod photo_map;
mod place;
mod red_eye;
mod replace;
mod rotate;
mod share;
mod smart_albums;

/// The file in the Trash a replacement took the place of
/// ([`SmallLibrary`]'s `replace_file`).
const REPLACED_FILE: ItemId = ItemId(9_999);

/// Where the files in the Trash that shrinking took the place of are
/// numbered from ([`SmallLibrary`]'s `shrink`).
const SHRUNK_FILES: u64 = 20_000;

/// A library whose timeline arrives at once, and changes only with a
/// Shotwell import, which brings in `shotwell_items`, or a change of
/// dates, which it records.
struct SmallLibrary {
    items: Vec<TimelineItem>,
    /// The timeline as last changed.
    current: RefCell<Vec<TimelineItem>>,
    date_changes: RefCell<Vec<(Vec<ItemId>, DateChange)>>,
    /// Every set of dates put back, in order.
    restored_dates: RefCell<Vec<Vec<StoredDate>>>,
    /// Where the located items were taken.
    positions: RefCell<std::collections::HashMap<ItemId, Position>>,
    /// What the map draws: a small synthetic world unless a test gives
    /// another.
    atlas: RefCell<Atlas>,
    /// Every place set, in order.
    places_set: RefCell<Vec<(Vec<ItemId>, Position)>>,
    /// Every set of places put back, in order.
    restored_places: RefCell<Vec<Vec<StoredPlace>>>,
    /// Every rotation asked, in order.
    rotations: RefCell<Vec<(Vec<ItemId>, Turn)>>,
    /// Every set of orientations put back, in order.
    restored_orientations: RefCell<Vec<Vec<StoredOrientation>>>,
    /// The items whose original is missing, with where it was expected.
    missing: RefCell<std::collections::HashMap<ItemId, PathBuf>>,
    /// The items whose files changed outside Glister.
    changed_files: RefCell<Vec<ItemId>>,
    /// Every set of items whose thumbnails were rebuilt, in order.
    rebuilt: RefCell<Vec<Vec<ItemId>>>,
    /// How many thumbnails were asked for.
    thumbnails_asked: Cell<usize>,
    /// The thumbnails that decode; the others cannot be made.
    thumbnails: RefCell<std::collections::HashMap<ItemId, gdk::Texture>>,
    delivered: Cell<bool>,
    details_delay: Cell<Option<async_channel::Receiver<()>>>,
    blurred_fill: Cell<bool>,
    export_tags: Cell<bool>,
    remove_location: Cell<bool>,
    remove_all_metadata: Cell<bool>,
    tag_suggestions: Cell<bool>,
    play_videos_on_hover: Cell<bool>,
    background_usage: Cell<crate::source::BackgroundUsage>,
    person_page_faces: Cell<bool>,
    grid_labels: Cell<GridLabels>,
    place_map: Cell<PlaceMap>,
    /// The items each call of `labels` asked for.
    labels_asked: RefCell<Vec<Vec<ItemId>>>,
    shotwell: Option<ShotwellLibrary>,
    shotwell_items: Vec<TimelineItem>,
    /// Each timeline after the first, as it changes.
    reloads: (
        async_channel::Sender<Vec<TimelineItem>>,
        async_channel::Receiver<Vec<TimelineItem>>,
    ),
    /// The import's last step waits for a message here, when set.
    import_gate: Option<async_channel::Receiver<()>>,
    events: MemoryEvents,
    albums: MemoryAlbums,
    tags: MemoryTags,
    trash: MemoryTrash,
    /// Every change stored, in order.
    changes: RefCell<Vec<LibraryChange>>,
    /// When set, a change's result waits for a message here, as if the
    /// library thread were busy.
    change_gate: RefCell<Option<async_channel::Receiver<()>>>,
    /// Every deletion for good asked for, in order.
    deletions: RefCell<Vec<Vec<ItemId>>>,
    /// Every replacement of an item's file asked for, in order.
    replacements: RefCell<Vec<(ItemId, PathBuf)>>,
    /// Every search asked for, in order.
    searches: RefCell<Vec<String>>,
    /// Every day "On this day" was asked for, in order.
    days_asked: RefCell<Vec<LocalDateTime>>,
    /// Items whose file cannot be deleted: they stay in the Trash.
    undeletable: RefCell<Vec<ItemId>>,
    /// The folder imports are copied into, once it has one.
    library_folder: RefCell<Option<PathBuf>>,
    /// Whether the library keeps its files organised.
    keep_organised: Cell<bool>,
    /// Each run of organising asked for: whether the library was kept
    /// organised then.
    organised: RefCell<Vec<bool>>,
    /// How many times the library folder was searched for new files.
    searched: Cell<usize>,
    /// A run of a library kept organised waits for a message here, when
    /// set.
    organise_gate: RefCell<Option<async_channel::Receiver<()>>>,
    /// A folder or a device read stays listing until a message comes
    /// here, when set.
    scan_gate: RefCell<Option<async_channel::Receiver<()>>>,
    /// What every folder read holds.
    folder_scan: FolderScan,
    /// Every folder read, in order.
    scanned: RefCell<Vec<PathBuf>>,
    /// Each device read, whether with all its files.
    devices_read: RefCell<Vec<bool>>,
    /// The files chosen by each folder import, by number.
    chosen: RefCell<Vec<Vec<u32>>>,
    /// A folder import copies half its files, then waits for a message
    /// here, when set; cancelled meanwhile, it stops there.
    folder_gate: Option<async_channel::Receiver<()>>,
    /// Every export asked for, in order.
    exports: RefCell<Vec<(Vec<ItemId>, ExportSettings)>>,
    /// The test's own folder: the only place its exports write to.
    scratch: tempfile::TempDir,
    /// An export makes half its copies, then waits for a message here,
    /// when set; cancelled meanwhile, it stops there.
    export_gate: Option<async_channel::Receiver<()>>,
    /// When set, the pictures of these items decode (to nothing) only
    /// once the channel closes.
    picture_gate: RefCell<Option<(Vec<ItemId>, async_channel::Receiver<()>)>>,
    /// The files of the videos that have one.
    video_files: RefCell<std::collections::HashMap<ItemId, PathBuf>>,
    /// Where the clips of the Motion Photos are.
    motion_videos: RefCell<std::collections::HashMap<ItemId, EmbeddedVideo>>,
    /// The items shown otherwise than their file says.
    edited: RefCell<std::collections::HashSet<ItemId>>,
    /// Each photo's colour adjustments, as its edits leave them.
    colours: Rc<RefCell<std::collections::HashMap<ItemId, Colours>>>,
    /// Every edit stored, in order: its colours, `None` for a revert.
    edits_stored: RefCell<Vec<(ItemId, Option<Colours>)>>,
    /// Every set of edits put back, in order.
    restored_edits: RefCell<Vec<Vec<StoredEdits>>>,
    /// The photos opened in the Edit card or the crop mode, in order.
    editors: RefCell<Vec<ItemId>>,
    /// A photo opens in the Edit card only once a message arrives here,
    /// when set: its file takes that long to decode.
    edit_gate: RefCell<Option<async_channel::Receiver<()>>>,
    /// Each photo's crop, and every crop stored, in order.
    crops: Rc<RefCell<std::collections::HashMap<ItemId, Crop>>>,
    crops_stored: RefCell<Vec<(ItemId, Crop)>>,
    eyes: Rc<RefCell<std::collections::HashMap<ItemId, Vec<StoredEye>>>>,
    eyes_stored: RefCell<Vec<(ItemId, Vec<StoredEye>)>>,
    /// How many full-size pictures were asked for.
    picture_requests: Cell<usize>,
    /// The groups of copies, the kept photo first; those the user said
    /// are not duplicates go.
    duplicates: RefCell<Vec<DuplicateGroup>>,
    /// Every removal of copies asked for, in order.
    removals: RefCell<Vec<Vec<DuplicateRemoval>>>,
    /// How heavy pictures are shrunk.
    photo_rescaling: Cell<PhotoRescaling>,
    /// The photos worth shrinking, largest first; those shrunk go.
    heavy: Rc<RefCell<Vec<HeavyItem>>>,
    /// Every shrinking of photos asked for, in order.
    shrinks: RefCell<Vec<Vec<ItemId>>>,
    /// How heavy videos are re-encoded.
    video_rescaling: Cell<VideoRescaling>,
    /// The videos worth re-encoding, largest first; those shrunk go.
    heavy_videos: Rc<RefCell<Vec<HeavyItem>>>,
    /// Every shrinking of videos asked for, in order.
    video_shrinks: RefCell<Vec<Vec<ItemId>>>,
    /// Every turn of videos asked for, in order.
    video_edits: RefCell<Vec<(Vec<ItemId>, VideoEdit)>>,
    /// Shrinking says how far it is, then waits for a message here, when
    /// set; cancelled meanwhile, it shrinks nothing.
    shrink_gate: RefCell<Option<async_channel::Receiver<()>>>,
}

impl SmallLibrary {
    fn new(items: Vec<TimelineItem>) -> Self {
        Self {
            current: RefCell::new(items.clone()),
            date_changes: RefCell::default(),
            restored_dates: RefCell::default(),
            positions: RefCell::default(),
            atlas: RefCell::new(place::atlas()),
            places_set: RefCell::default(),
            restored_places: RefCell::default(),
            rotations: RefCell::default(),
            restored_orientations: RefCell::default(),
            missing: RefCell::default(),
            changed_files: RefCell::default(),
            rebuilt: RefCell::default(),
            thumbnails_asked: Cell::new(0),
            thumbnails: RefCell::default(),
            items,
            delivered: Cell::new(false),
            details_delay: Cell::new(None),
            blurred_fill: Cell::new(true),
            export_tags: Cell::new(false),
            remove_location: Cell::new(true),
            remove_all_metadata: Cell::new(false),
            tag_suggestions: Cell::new(true),
            play_videos_on_hover: Cell::new(true),
            background_usage: Cell::default(),
            person_page_faces: Cell::new(false),
            grid_labels: Cell::default(),
            place_map: Cell::default(),
            labels_asked: RefCell::default(),
            shotwell: None,
            shotwell_items: Vec::new(),
            reloads: async_channel::unbounded(),
            import_gate: None,
            events: MemoryEvents::default(),
            albums: MemoryAlbums::default(),
            tags: MemoryTags::default(),
            trash: MemoryTrash::default(),
            changes: RefCell::default(),
            change_gate: RefCell::default(),
            deletions: RefCell::default(),
            replacements: RefCell::default(),
            searches: RefCell::default(),
            days_asked: RefCell::default(),
            undeletable: RefCell::default(),
            library_folder: RefCell::new(Some(PathBuf::from("/home/user/Pictures"))),
            keep_organised: Cell::new(false),
            organised: RefCell::default(),
            searched: Cell::new(0),
            organise_gate: RefCell::default(),
            scan_gate: RefCell::default(),
            folder_scan: FolderScan::default(),
            scanned: RefCell::default(),
            devices_read: RefCell::default(),
            chosen: RefCell::default(),
            folder_gate: None,
            exports: RefCell::default(),
            scratch: tempfile::tempdir().expect("a temporary folder"),
            export_gate: None,
            picture_gate: RefCell::default(),
            video_files: RefCell::default(),
            edited: RefCell::default(),
            colours: Rc::default(),
            edits_stored: RefCell::default(),
            restored_edits: RefCell::default(),
            editors: RefCell::default(),
            edit_gate: RefCell::default(),
            crops: Rc::default(),
            crops_stored: RefCell::default(),
            eyes: Rc::default(),
            eyes_stored: RefCell::default(),
            motion_videos: RefCell::default(),
            picture_requests: Cell::default(),
            duplicates: RefCell::default(),
            removals: RefCell::default(),
            photo_rescaling: Cell::default(),
            heavy: Rc::default(),
            shrinks: RefCell::default(),
            video_rescaling: Cell::default(),
            heavy_videos: Rc::default(),
            video_shrinks: RefCell::default(),
            video_edits: RefCell::default(),
            shrink_gate: RefCell::default(),
        }
    }
}

impl SmallLibrary {
    /// The timeline is now `items`, in its order.
    fn reload(&self, mut items: Vec<TimelineItem>) {
        items.sort_by_key(|item| std::cmp::Reverse((item.captured_at, item.id)));
        self.current.replace(items.clone());
        let _ = self.reloads.0.try_send(items);
    }

    /// The timeline again, its items located as [`Self::positions`] says,
    /// as the library reads it again once places change.
    fn reload_located(&self) {
        let positions = self.positions.borrow();
        let mut items = self.current.borrow().clone();
        for item in &mut items {
            item.located = positions.contains_key(&item.id);
        }
        drop(positions);
        self.reload(items);
    }
}

impl SmallLibrary {
    /// Shrinks each of `items` in `heavy`: its original's file numbered
    /// [`SHRUNK_FILES`] after it, it leaves `heavy`. Says how far it is
    /// (the first item half done), then waits for [`Self::shrink_gate`]
    /// if set; cancelled meanwhile, it shrinks nothing.
    fn shrink_in(
        &self,
        heavy: &Rc<RefCell<Vec<HeavyItem>>>,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        let total = items.len() as u32;
        let gate = self.shrink_gate.borrow().clone();
        let heavy = Rc::clone(heavy);
        let shrunk = {
            let heavy = heavy.borrow();
            items
                .iter()
                .filter_map(|id| heavy.iter().find(|item| item.id == *id))
                .copied()
                .collect::<Vec<_>>()
        };
        Box::pin(async move {
            progress(ShrinkProgress {
                done: 0,
                total,
                within: 500,
            });
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(ShrinkReport {
                    cancelled: true,
                    ..ShrinkReport::default()
                });
            }
            heavy
                .borrow_mut()
                .retain(|item| !shrunk.iter().any(|done| done.id == item.id));
            progress(ShrinkProgress {
                done: total,
                total,
                within: 0,
            });
            Ok(ShrinkReport {
                replaced: shrunk
                    .iter()
                    .map(|item| (item.id, ItemId(SHRUNK_FILES + item.id.0)))
                    .collect(),
                saved: shrunk.iter().map(|item| item.saving).sum(),
                ..ShrinkReport::default()
            })
        })
    }
}

impl SmallLibrary {
    /// Gives `id` the colours `after`, `None` for none, as one edit.
    fn store_colours(&self, id: ItemId, after: Option<Colours>) -> EditsChanged {
        self.edits_stored.borrow_mut().push((id, after));
        let before = self.colours.borrow().get(&id).copied();
        let mut colours = self.colours.borrow_mut();
        match after {
            Some(after) => colours.insert(id, after),
            None => colours.remove(&id),
        };
        EditsChanged {
            before: stored_edits(id, before),
            after: stored_edits(id, after),
        }
    }
}

/// The colours the test editor's ✦ Auto sets.
const AUTO_COLOURS: Colours = Colours {
    black: 8,
    white: 230,
    exposure: 0.0,
    contrast: 0.0,
    highlights: 0.0,
    shadows: 6.0,
    temperature: 0.0,
    tint: 0.0,
    saturation: 0.0,
};

/// `colours` of `id` as the test library stores them: their debug form.
fn stored_edits(id: ItemId, colours: Option<Colours>) -> StoredEdits {
    StoredEdits {
        id,
        edits: colours.map(|colours| {
            [
                f32::from(colours.black),
                f32::from(colours.white),
                colours.exposure,
                colours.contrast,
                colours.highlights,
                colours.shadows,
                colours.temperature,
                colours.tint,
                colours.saturation,
            ]
            .map(|value| value.to_string())
            .join(" ")
        }),
        orientation: StoredOrientation {
            id,
            orientation: 1,
            marks: 0,
        },
    }
}

/// [`stored_edits`], read back.
fn stored_colours(stored: &StoredEdits) -> Option<Colours> {
    let values: Vec<f32> = stored
        .edits
        .as_deref()?
        .split(' ')
        .map(|value| value.parse().expect("a value"))
        .collect();
    Some(Colours {
        black: values[0] as u8,
        white: values[1] as u8,
        exposure: values[2],
        contrast: values[3],
        highlights: values[4],
        shadows: values[5],
        temperature: values[6],
        tint: values[7],
        saturation: values[8],
    })
}

/// A photo of the test library open in the Edit card or the crop mode:
/// plain pictures, 4 × 3, which straightening does not turn.
struct TestEditor {
    id: ItemId,
    colours: Rc<RefCell<std::collections::HashMap<ItemId, Colours>>>,
    crops: Rc<RefCell<std::collections::HashMap<ItemId, Crop>>>,
    eyes: Rc<RefCell<std::collections::HashMap<ItemId, Vec<StoredEye>>>>,
    histogram: [u64; 256],
}

/// The size of the test editor's photos' pixels.
const EDITED_SIZE: (u32, u32) = (400, 300);

/// What the test editor's Auto proposes in the crop mode: a print.
const AUTO_CROP: Crop = Crop {
    degrees: -2.5,
    rect: Some(FractionRect {
        x: 0.1,
        y: 0.2,
        width: 0.5,
        height: 0.6,
    }),
    stored: EDITED_SIZE,
};

/// A plain 4 × 3 picture.
fn plain_texture(level: u8) -> gdk::Texture {
    gdk::MemoryTexture::new(
        4,
        3,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(vec![level; 4 * 3 * 3]),
        4 * 3,
    )
    .upcast()
}

impl PhotoEditor for TestEditor {
    fn colours(&self) -> Colours {
        self.colours
            .borrow()
            .get(&self.id)
            .copied()
            .unwrap_or_default()
    }

    fn histogram(&self) -> &[u64; 256] {
        &self.histogram
    }

    fn auto(&self) -> Colours {
        AUTO_COLOURS
    }

    fn original(&self) -> gdk::Texture {
        plain_texture(0)
    }

    fn preview(&self, _colours: Colours) -> LocalFuture<Option<gdk::Texture>> {
        ready(Some(plain_texture(200)))
    }

    fn crop(&self) -> Crop {
        self.crops.borrow().get(&self.id).copied().unwrap_or(Crop {
            degrees: 0.0,
            rect: None,
            stored: EDITED_SIZE,
        })
    }

    fn crop_frame(&self, _degrees: f64) -> CropFrame {
        CropFrame {
            aspect: 4.0 / 3.0,
            corners: [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
            original_aspect: 4.0 / 3.0,
            pixel_height: 300.0,
        }
    }

    fn straightened(&self, _degrees: f64) -> LocalFuture<Option<gdk::Texture>> {
        ready(Some(plain_texture(120)))
    }

    fn auto_crop(&self) -> LocalFuture<Option<Crop>> {
        ready(Some(AUTO_CROP))
    }

    fn red_eyes(&self) -> Vec<StoredEye> {
        self.eyes
            .borrow()
            .get(&self.id)
            .cloned()
            .unwrap_or_default()
    }

    /// The photo is shown as stored, unturned and uncropped.
    fn stored_eye(&self, eye: ShownEye) -> StoredEye {
        let (width, height) = (f64::from(EDITED_SIZE.0), f64::from(EDITED_SIZE.1));
        StoredEye {
            x: (eye.x * width).round() as i32,
            y: (eye.y * height).round() as i32,
            radius: ((eye.radius * height).round() as i32).max(1),
        }
    }

    fn shown_eye(&self, eye: StoredEye) -> ShownEye {
        let (width, height) = (f64::from(EDITED_SIZE.0), f64::from(EDITED_SIZE.1));
        ShownEye {
            x: f64::from(eye.x) / width,
            y: f64::from(eye.y) / height,
            radius: f64::from(eye.radius) / height,
        }
    }

    fn with_red_eyes(&self, _eyes: Vec<StoredEye>) -> LocalFuture<Option<gdk::Texture>> {
        ready(Some(plain_texture(140)))
    }
}

impl LibrarySource for SmallLibrary {
    fn timeline(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        if self.delivered.replace(true) {
            let reloads = self.reloads.1.clone();
            Box::pin(async move {
                match reloads.recv().await {
                    Ok(items) => Ok(items),
                    Err(_) => std::future::pending().await,
                }
            })
        } else {
            Box::pin(std::future::ready(Ok(self.items.clone())))
        }
    }

    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>> {
        let details = self
            .items
            .iter()
            .find(|item| item.id == id)
            .map(|item| ItemDetails {
                tags: self.tags.names(id),
                ..details_for(item)
            });
        let delay = self.details_delay.take();
        Box::pin(async move {
            if let Some(delay) = delay {
                delay.recv().await.ok()?;
            }
            details
        })
    }

    fn labels(&self, ids: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemLabels>, String>> {
        let labels = ids
            .iter()
            .filter_map(|id| self.items.iter().find(|item| item.id == *id))
            .filter_map(|item| crate::demo::labels_for(item, &self.tags))
            .collect();
        self.labels_asked.borrow_mut().push(ids);
        ready(Ok(labels))
    }

    fn thumbnail(&self, id: ItemId, _edge: u32) -> LocalFuture<Result<gdk::Texture, NoThumbnail>> {
        self.thumbnails_asked.set(self.thumbnails_asked.get() + 1);
        if let Some(texture) = self.thumbnails.borrow().get(&id) {
            return ready(Ok(texture.clone()));
        }
        ready(Err(match self.missing.borrow().get(&id) {
            Some(path) => NoThumbnail::Missing(path.clone()),
            None => NoThumbnail::Unavailable,
        }))
    }

    fn picture(&self, id: ItemId) -> LocalFuture<Option<gdk::Texture>> {
        self.picture_requests.set(self.picture_requests.get() + 1);
        let gate = self
            .picture_gate
            .borrow()
            .as_ref()
            .filter(|(slow, _)| slow.contains(&id))
            .map(|(_, gate)| gate.clone());
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            None
        })
    }

    fn video(&self, id: ItemId) -> LocalFuture<Option<PathBuf>> {
        ready(self.video_files.borrow().get(&id).cloned())
    }

    /// A frame for every other stretch, as where keyframes are far apart.
    fn video_strip(
        &self,
        _id: ItemId,
        count: u32,
        frame: Box<dyn Fn(u32, gdk::Texture)>,
    ) -> LocalFuture<()> {
        for index in (0..count).step_by(2) {
            frame(index, plain_texture(128));
        }
        ready(())
    }

    fn motion_video(&self, id: ItemId) -> LocalFuture<Option<EmbeddedVideo>> {
        ready(self.motion_videos.borrow().get(&id).cloned())
    }

    /// Each item's file is `/home/user/Pictures/<id>.jpg`.
    fn originals(&self, ids: &[ItemId]) -> Vec<PathBuf> {
        ids.iter()
            .map(|id| PathBuf::from(format!("/home/user/Pictures/{}.jpg", id.0)))
            .collect()
    }

    fn edited(&self, ids: &[ItemId]) -> std::collections::HashSet<ItemId> {
        let edited = self.edited.borrow();
        ids.iter()
            .filter(|id| edited.contains(id))
            .copied()
            .collect()
    }

    fn is_empty(&self) -> LocalFuture<Result<bool, String>> {
        Box::pin(std::future::ready(Ok(
            self.items.is_empty() && self.trash.is_empty()
        )))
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
        Box::pin(std::future::ready(Ok(match &self.shotwell {
            Some(library) => ShotwellSearch::Found(library.clone()),
            None => ShotwellSearch::NotFound {
                looked_at: "/home/user/.local/share/shotwell/data/photo.db".to_owned(),
            },
        })))
    }

    fn change_dates(
        &self,
        ids: Vec<ItemId>,
        change: DateChange,
    ) -> LocalFuture<Result<DatesChanged, String>> {
        self.date_changes.borrow_mut().push((ids.clone(), change));
        let mut items = self.current.borrow().clone();
        let reference = match change {
            DateChange::Shift { reference, .. } => items
                .iter()
                .find(|item| item.id == reference)
                .map_or(LocalDateTime(0), |item| item.captured_at),
            _ => LocalDateTime(0),
        };
        // Marks 0 before, 1 after: a time set by hand.
        let stored = |item: &TimelineItem, marks| StoredDate {
            id: item.id,
            captured: item.dated.then_some((item.captured_at, None)),
            marks,
        };
        let (mut times, mut before, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for item in &mut items {
            let moved = crate::date_dialog::moved(change, reference, item.captured_at);
            // Like the library, those already at that date did not change.
            if ids.contains(&item.id) && !(item.dated && moved == item.captured_at) {
                before.push(stored(item, 0));
                item.captured_at = moved;
                item.dated = true;
                times.push((item.id, item.captured_at));
                after.push(stored(item, 1));
            }
        }
        self.reload(items);
        ready(Ok(DatesChanged {
            times,
            before,
            after,
        }))
    }

    fn restore_dates(
        &self,
        dates: Vec<StoredDate>,
    ) -> LocalFuture<Result<Vec<(ItemId, LocalDateTime)>, String>> {
        self.restored_dates.borrow_mut().push(dates.clone());
        let mut items = self.current.borrow().clone();
        let mut restored = Vec::new();
        for date in dates {
            let Some(item) = items.iter_mut().find(|item| item.id == date.id) else {
                continue;
            };
            match date.captured {
                Some((time, _)) => {
                    item.captured_at = time;
                    item.dated = true;
                }
                // No date: shown at its import time, as first given.
                None => {
                    item.dated = false;
                    if let Some(first) = self.items.iter().find(|first| first.id == date.id) {
                        item.captured_at = first.captured_at;
                    }
                }
            }
            restored.push((item.id, item.captured_at));
        }
        self.reload(items);
        ready(Ok(restored))
    }

    fn selection_places(&self, ids: Vec<ItemId>) -> LocalFuture<Result<SelectionPlaces, String>> {
        let positions = self.positions.borrow();
        let mut places = SelectionPlaces::default();
        for id in ids {
            let Some(position) = positions.get(&id) else {
                places.unlocated.push(id);
                continue;
            };
            places.located += 1;
            let town = place::TOWNS
                .into_iter()
                .map(place::town)
                .find(|town| town.position == *position);
            if let Some(town) = town
                && !places.places.contains(&town)
            {
                places.places.push(town);
            }
        }
        ready(Ok(places))
    }

    fn atlas(&self) -> LocalFuture<Atlas> {
        ready(self.atlas.borrow().clone())
    }

    fn find_places(&self, text: String) -> LocalFuture<Result<Vec<PlaceChoice>, String>> {
        ready(Ok(place::TOWNS
            .into_iter()
            .map(place::town)
            .filter(|town| town.label.to_lowercase().starts_with(&text.to_lowercase()))
            .collect()))
    }

    fn set_place(
        &self,
        ids: Vec<ItemId>,
        position: Position,
    ) -> LocalFuture<Result<PlacesChanged, String>> {
        self.places_set.borrow_mut().push((ids.clone(), position));
        let mut positions = self.positions.borrow_mut();
        let (mut before, mut after) = (Vec::new(), Vec::new());
        // Marks 0 before, 2 after: a place set by hand. Like the library,
        // those already there did not change.
        for id in ids {
            let previous = positions.insert(id, position);
            if previous != Some(position) {
                before.push(StoredPlace {
                    id,
                    position: previous,
                    marks: 0,
                });
                after.push(StoredPlace {
                    id,
                    position: Some(position),
                    marks: 2,
                });
            }
        }
        drop(positions);
        if !after.is_empty() {
            self.reload_located();
        }
        ready(Ok(PlacesChanged { before, after }))
    }

    fn restore_places(&self, places: Vec<StoredPlace>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.restored_places.borrow_mut().push(places.clone());
        let mut positions = self.positions.borrow_mut();
        for place in &places {
            match place.position {
                Some(position) => positions.insert(place.id, position),
                None => positions.remove(&place.id),
            };
        }
        drop(positions);
        if !places.is_empty() {
            self.reload_located();
        }
        ready(Ok(places.iter().map(|place| place.id).collect()))
    }

    /// Each video is replaced by its edited file, numbered as a shrunk
    /// one's.
    fn edit_videos(
        &self,
        ids: Vec<ItemId>,
        edit: VideoEdit,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        self.video_edits.borrow_mut().push((ids.clone(), edit));
        ready(Ok(ShrinkReport {
            replaced: ids
                .iter()
                .map(|id| (*id, ItemId(SHRUNK_FILES + id.0)))
                .collect(),
            ..ShrinkReport::default()
        }))
    }

    /// Like the library, turns the photos only. Each is upright, and not
    /// rotated by hand (marks 0), before; turned, with marks 1, after.
    fn rotate(&self, ids: Vec<ItemId>, turn: Turn) -> LocalFuture<Result<Rotated, String>> {
        self.rotations.borrow_mut().push((ids.clone(), turn));
        let mut items = self.current.borrow().clone();
        let mut rotated = Rotated::default();
        for item in &mut items {
            if ids.contains(&item.id) && item.kind == crate::source::MediaKind::Photo {
                item.aspect_ratio = 1.0 / item.aspect_ratio;
                rotated.before.push(StoredOrientation {
                    id: item.id,
                    orientation: 1,
                    marks: 0,
                });
                rotated.after.push(StoredOrientation {
                    id: item.id,
                    orientation: if turn == Turn::Right { 6 } else { 8 },
                    marks: 1,
                });
            }
        }
        self.reload(items);
        ready(Ok(rotated))
    }

    fn edit(
        &self,
        id: ItemId,
        _long_edge: u32,
    ) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>> {
        self.editors.borrow_mut().push(id);
        let editor: Rc<dyn PhotoEditor> = Rc::new(TestEditor {
            id,
            colours: Rc::clone(&self.colours),
            crops: Rc::clone(&self.crops),
            eyes: Rc::clone(&self.eyes),
            histogram: std::array::from_fn(|level| (level % 50) as u64),
        });
        let gate = self.edit_gate.borrow().clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            Ok(editor)
        })
    }

    fn set_colours(
        &self,
        id: ItemId,
        colours: Colours,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        ready(Ok(self.store_colours(id, Some(colours))))
    }

    fn revert_edits(&self, id: ItemId) -> LocalFuture<Result<EditsChanged, String>> {
        ready(Ok(self.store_colours(id, None)))
    }

    fn set_crop(&self, id: ItemId, crop: Crop) -> LocalFuture<Result<EditsChanged, String>> {
        self.crops_stored.borrow_mut().push((id, crop));
        self.crops.borrow_mut().insert(id, crop);
        let colours = self.colours.borrow().get(&id).copied();
        ready(Ok(EditsChanged {
            before: stored_edits(id, colours),
            after: stored_edits(id, colours),
        }))
    }

    fn set_red_eyes(
        &self,
        id: ItemId,
        eyes: Vec<StoredEye>,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        self.eyes_stored.borrow_mut().push((id, eyes.clone()));
        self.eyes.borrow_mut().insert(id, eyes);
        let colours = self.colours.borrow().get(&id).copied();
        ready(Ok(EditsChanged {
            before: stored_edits(id, colours),
            after: stored_edits(id, colours),
        }))
    }

    fn restore_edits(&self, edits: Vec<StoredEdits>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.restored_edits.borrow_mut().push(edits.clone());
        let mut colours = self.colours.borrow_mut();
        for stored in &edits {
            match stored_colours(stored) {
                Some(shown) => colours.insert(stored.id, shown),
                None => colours.remove(&stored.id),
            };
        }
        ready(Ok(edits.iter().map(|stored| stored.id).collect()))
    }

    fn restore_orientations(
        &self,
        orientations: Vec<StoredOrientation>,
    ) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.restored_orientations
            .borrow_mut()
            .push(orientations.clone());
        let mut items = self.current.borrow().clone();
        let mut turned = Vec::new();
        for item in &mut items {
            if orientations.iter().any(|photo| photo.id == item.id) {
                item.aspect_ratio = 1.0 / item.aspect_ratio;
                turned.push(item.id);
            }
        }
        self.reload(items);
        ready(Ok(turned))
    }

    fn import_shotwell(
        &self,
        step: Box<dyn Fn(ImportStep)>,
    ) -> LocalFuture<Result<ImportReport, String>> {
        let (reloads, gate) = (self.reloads.0.clone(), self.import_gate.clone());
        let added = self.shotwell_items.len() as u32;
        let items = self.shotwell_items.clone();
        self.current.replace(items.clone());
        Box::pin(async move {
            step(ImportStep::Checking);
            step(ImportStep::Importing);
            step(ImportStep::Verifying);
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            let _ = reloads.try_send(items);
            Ok(ImportReport {
                added,
                already_there: 0,
                outside: 0,
                missing: 0,
                events: 2,
                tags: 1,
                elapsed: Duration::from_millis(300),
                shotwell_unchanged: true,
            })
        })
    }

    fn library_folder(&self) -> LocalFuture<Result<Option<PathBuf>, String>> {
        ready(Ok(self.library_folder.borrow().clone()))
    }

    fn set_library_folder(&self, folder: PathBuf) -> LocalFuture<Result<(), String>> {
        self.library_folder.replace(Some(folder));
        ready(Ok(()))
    }

    fn add_found_files(
        &self,
        step: Box<dyn Fn(FolderScanStep)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FoundFiles>, String>> {
        self.searched.set(self.searched.get() + 1);
        step(FolderScanStep::Listing { found: 2 });
        ready(Ok(Some(FoundFiles {
            added: 2,
            in_library: 1,
            ..FoundFiles::default()
        })))
    }

    fn keep_organised(&self) -> LocalFuture<Result<bool, String>> {
        ready(Ok(self.keep_organised.get()))
    }

    fn set_keep_organised(&self, on: bool) -> LocalFuture<Result<(), String>> {
        self.keep_organised.set(on);
        ready(Ok(()))
    }

    fn organise(
        &self,
        progress: Box<dyn Fn(OrganiseProgress)>,
        _pause: Arc<AtomicBool>,
        _stop: Arc<AtomicBool>,
    ) -> LocalFuture<Result<OrganiseReport, String>> {
        let keep = self.keep_organised.get();
        self.organised.borrow_mut().push(keep);
        if !keep {
            return ready(Ok(OrganiseReport::default()));
        }
        progress(OrganiseProgress {
            done: 0,
            total: 3,
            moved: 0,
        });
        let gate = self.organise_gate.borrow().clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            Ok(OrganiseReport {
                moved: 3,
                ..OrganiseReport::default()
            })
        })
    }

    fn scan_folder(
        &self,
        from: ImportFrom,
        step: Box<dyn Fn(FolderScanStep)>,
        _cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FolderScan>, String>> {
        match from {
            ImportFrom::Folder(folder) => self.scanned.borrow_mut().push(folder),
            ImportFrom::Files(files) => self.scanned.borrow_mut().extend(files),
            ImportFrom::Device { all, .. } => self.devices_read.borrow_mut().push(all),
        }
        step(FolderScanStep::Listing { found: 3 });
        let gate = self.scan_gate.borrow().clone();
        let scan = self.folder_scan.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            step(FolderScanStep::Comparing { done: 1, total: 2 });
            Ok(Some(scan))
        })
    }

    fn scanned_thumbnail(
        &self,
        _index: u32,
        _edge: u32,
    ) -> LocalFuture<Result<gdk::Texture, NoThumbnail>> {
        ready(Err(NoThumbnail::Unavailable))
    }

    fn import_folder(
        &self,
        chosen: Vec<u32>,
        _delete_from_device: bool,
        progress: Box<dyn Fn(FolderProgress)>,
        in_library: Box<dyn Fn(u32)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<FolderReport, String>> {
        let total = chosen.len() as u32;
        // The first half is copied before the gate.
        let first_half: Vec<u32> = chosen[..chosen.len() / 2].to_vec();
        let bytes = chosen
            .iter()
            .map(|index| self.folder_scan.files[*index as usize].bytes)
            .sum();
        let imported = chosen.clone();
        self.chosen.borrow_mut().push(chosen);
        let gate = self.folder_gate.clone();
        Box::pin(async move {
            progress(FolderProgress {
                files_done: total / 2,
                files_total: total,
                bytes_done: bytes / 2,
                bytes_total: bytes,
            });
            for index in first_half {
                in_library(index);
            }
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            let cancelled = cancel.load(Ordering::Relaxed);
            Ok(FolderReport {
                imported: if cancelled { total / 2 } else { total },
                in_library: 2,
                failed: vec![FolderFailure {
                    count: 1,
                    reason: "could not be read".to_owned(),
                    error: Some("Input/output error (os error 5)".to_owned()),
                }],
                // One item for each file it was asked to import.
                items: imported.into_iter().map(imported_item).collect(),
                unsupported: 1,
                cancelled,
                stopped: None,
                elapsed: Duration::from_millis(1_500),
                ..FolderReport::default()
            })
        })
    }

    fn export_sizes(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ExportSize>, String>> {
        // Each photo 12 megapixels in 6 MB, each video 1080p in 100 MB.
        ready(Ok(self
            .items
            .iter()
            .filter(|item| items.contains(&item.id))
            .map(|item| {
                if item.kind == crate::source::MediaKind::Photo {
                    ExportSize {
                        video: false,
                        bytes: 6_000_000,
                        width: 4000,
                        height: 3000,
                    }
                } else {
                    ExportSize {
                        video: true,
                        bytes: 100_000_000,
                        width: 1920,
                        height: 1080,
                    }
                }
            })
            .collect()))
    }

    fn export(
        &self,
        items: Vec<ItemId>,
        settings: ExportSettings,
        progress: Box<dyn Fn(ExportProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ExportReport, String>> {
        let total = items.len() as u32;
        let videos = self
            .items
            .iter()
            .filter(|item| items.contains(&item.id) && item.kind != crate::source::MediaKind::Photo)
            .count() as u32;
        // A small new file for each item, only into a folder of the
        // test's own: never over a file, never in the user's.
        let copies: Vec<PathBuf> = items
            .iter()
            .filter(|_| settings.folder.starts_with(self.scratch.path()))
            .map(|id| settings.folder.join(format!("{}.jpg", id.0)))
            .filter(|copy| {
                std::fs::File::create_new(copy)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, b"copy"))
                    .is_ok()
            })
            .collect();
        self.exports.borrow_mut().push((items, settings));
        let gate = self.export_gate.clone();
        Box::pin(async move {
            progress(ExportProgress {
                done: total / 2,
                total,
                part: 0.0,
            });
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            let cancelled = cancel.load(Ordering::Relaxed);
            Ok(ExportReport {
                photos: if cancelled { total / 2 } else { total } - videos,
                videos,
                copies,
                not_reduced: 0,
                failed: vec![ExportFailure {
                    count: 1,
                    reason: "could not be read".to_owned(),
                    error: "Input/output error (os error 5)".to_owned(),
                }],
                cancelled,
                stopped: None,
                elapsed: Duration::from_millis(800),
            })
        })
    }

    fn events(&self) -> LocalFuture<Result<Vec<Event>, String>> {
        ready(Ok(self.events.events(&self.current.borrow(), &self.trash)))
    }

    fn event_items(&self, event: EventId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        ready(Ok(self.events.items(
            event,
            &self.current.borrow(),
            &self.trash,
        )))
    }

    fn merge_events(&self, events: Vec<EventId>) -> LocalFuture<Result<EventsChanged, String>> {
        ready(
            self.events
                .merge(&events, &self.current.borrow(), &self.trash),
        )
    }

    fn move_to_new_event(&self, items: Vec<ItemId>) -> LocalFuture<Result<EventsChanged, String>> {
        ready(self.events.move_to_new(&items))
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
        ready(Ok(self.tags.tags()))
    }

    fn tag_items(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        ready(Ok(self.tags.items(tag)))
    }

    /// The items without the tag, the timeline's last as the most alike,
    /// so that a page in the timeline's order shows.
    fn tag_suggestions(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let tagged = self.tags.items(tag);
        ready(Ok(self
            .items
            .iter()
            .rev()
            .map(|item| item.id)
            .filter(|id| !tagged.contains(id))
            .collect()))
    }

    fn tagged_count(&self, tag: TagId) -> LocalFuture<Result<u32, String>> {
        ready(Ok(self.tags.tagged_count(tag)))
    }

    fn create_tag(&self, name: String, items: Vec<ItemId>) -> LocalFuture<Result<TagId, String>> {
        ready(self.tags.create(&name, None, &items))
    }

    fn delete_tag(&self, tag: TagId) -> LocalFuture<Result<Vec<DeletedTag>, String>> {
        self.changes
            .borrow_mut()
            .push(LibraryChange::DeleteTag(tag));
        ready(self.tags.delete(tag))
    }

    fn move_tags(
        &self,
        tags: Vec<TagId>,
        parent: Option<TagId>,
        folder: Option<String>,
    ) -> LocalFuture<Result<TagsMoved, String>> {
        let moved = self.tags.move_tags(&tags, parent, folder.as_deref());
        if let Ok(moved) = &moved {
            self.changes
                .borrow_mut()
                .push(LibraryChange::PlaceTags(moved.after.clone()));
        }
        ready(moved)
    }

    fn change(&self, change: LibraryChange) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.changes.borrow_mut().push(change.clone());
        let changed = match change {
            LibraryChange::MoveToTrash(_) | LibraryChange::Restore(_) => {
                Ok(self.trash.change(&change))
            }
            LibraryChange::PutBack(files) => Ok(files),
            LibraryChange::AddTag { .. }
            | LibraryChange::RemoveTag { .. }
            | LibraryChange::RenameTag { .. }
            | LibraryChange::DeleteTag(_)
            | LibraryChange::RestoreTags(_)
            | LibraryChange::PlaceTags(_) => self.tags.change(change),
            LibraryChange::RenameEvent { .. }
            | LibraryChange::SetEventKey { .. }
            | LibraryChange::PlaceInEvents(_) => self.events.change(change),
            _ => self.albums.change(change),
        };
        let gate = self.change_gate.borrow().clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            changed
        })
    }

    fn relink(
        &self,
        _item: ItemId,
        _file: PathBuf,
    ) -> LocalFuture<Result<crate::source::Relinked, String>> {
        ready(Err("The test library has no files.".to_owned()))
    }

    /// The replaced file is the Trash's [`REPLACED_FILE`], held in it as a
    /// copy of the item; the file asked for is recorded.
    fn replace_file(&self, item: ItemId, file: PathBuf) -> LocalFuture<Result<ItemId, String>> {
        self.replacements.borrow_mut().push((item, file));
        ready(Ok(REPLACED_FILE))
    }

    fn missing_originals(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        ready(Ok(self.missing.borrow().keys().copied().collect()))
    }

    fn photo_rescaling(&self) -> LocalFuture<Result<PhotoRescaling, String>> {
        ready(Ok(self.photo_rescaling.get()))
    }

    fn set_photo_rescaling(&self, rescaling: PhotoRescaling) -> LocalFuture<Result<(), String>> {
        self.photo_rescaling.set(rescaling);
        ready(Ok(()))
    }

    fn heavy_pictures(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        ready(Ok(self.heavy.borrow().clone()))
    }

    /// Each item asked for is shrunk, as [`SmallLibrary::shrink_in`] says.
    fn shrink(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        self.shrinks.borrow_mut().push(items.clone());
        self.shrink_in(&self.heavy, items, progress, cancel)
    }

    fn video_rescaling(&self) -> LocalFuture<Result<VideoRescaling, String>> {
        ready(Ok(self.video_rescaling.get()))
    }

    fn set_video_rescaling(&self, rescaling: VideoRescaling) -> LocalFuture<Result<(), String>> {
        self.video_rescaling.set(rescaling);
        ready(Ok(()))
    }

    fn heavy_videos(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        ready(Ok(self.heavy_videos.borrow().clone()))
    }

    /// Each video asked for is shrunk, as [`SmallLibrary::shrink_in`]
    /// says.
    fn shrink_videos(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        self.video_shrinks.borrow_mut().push(items.clone());
        self.shrink_in(&self.heavy_videos, items, progress, cancel)
    }

    /// Those whose original is missing go; nothing reads the timeline
    /// again for it.
    fn remove_from_library(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let mut missing = self.missing.borrow_mut();
        let removed = items
            .into_iter()
            .filter(|item| missing.remove(item).is_some())
            .collect();
        ready(Ok(removed))
    }

    fn changed_files(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        ready(Ok(self.changed_files.borrow().clone()))
    }

    fn rebuild_thumbnails(&self, items: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        self.rebuilt.borrow_mut().push(items);
        ready(Ok(()))
    }

    /// 1.5 MB per item.
    fn trash_size(&self) -> LocalFuture<Result<u64, String>> {
        ready(Ok(self.trash.items(&self.items).len() as u64 * 1_500_000))
    }

    fn trash(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        let mut trash = self.trash.items(&self.items);
        // The file last replaced, as a copy of its item.
        if let Some((item, _)) = self.replacements.borrow().last()
            && let Some(item) = self.items.iter().find(|known| known.id == *item)
        {
            trash.push(TimelineItem {
                id: REPLACED_FILE,
                replaced: true,
                ..item.clone()
            });
        }
        Box::pin(std::future::ready(Ok(trash)))
    }

    fn search(&self, query: String) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.searches.borrow_mut().push(query.clone());
        let found = crate::demo::search(
            &self.current.borrow(),
            &self.events,
            &self.albums,
            &self.tags,
            &self.trash,
            &query,
        );
        ready(Ok(found))
    }

    fn on_this_day(&self, today: LocalDateTime) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.days_asked.borrow_mut().push(today);
        ready(Ok(crate::demo::on_this_day(
            &self.current.borrow(),
            &self.trash,
            today,
        )))
    }

    /// Where items were taken is [`Self::positions`]; a town of the place
    /// index names it.
    fn nearby(&self, item: ItemId, metres: u32) -> LocalFuture<Result<NearbyItems, String>> {
        let positions = self.positions.borrow();
        let items = crate::demo::nearby(&self.current.borrow(), &self.trash, item, metres, |id| {
            positions.get(&id).copied()
        });
        let place = positions.get(&item).and_then(|position| {
            place::TOWNS
                .into_iter()
                .map(place::town)
                .find(|town| town.position == *position)
                .and_then(|town| town.label.split(',').next().map(str::to_owned))
        });
        ready(Ok(NearbyItems { place, items }))
    }

    /// Where items were taken is [`Self::positions`].
    fn located(&self) -> LocalFuture<Result<Vec<Located>, String>> {
        let positions = self.positions.borrow();
        let located = crate::demo::located(&self.current.borrow(), &self.trash, |id| {
            positions.get(&id).copied()
        });
        ready(Ok(located))
    }

    fn delete_for_good(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.deletions.borrow_mut().push(items.clone());
        let undeletable = self.undeletable.borrow();
        let deletable = items
            .into_iter()
            .filter(|item| !undeletable.contains(item))
            .collect();
        Box::pin(std::future::ready(Ok(self.trash.delete(deletable))))
    }

    /// The groups given, without the photos in the Trash.
    fn duplicates(&self) -> LocalFuture<Result<Vec<DuplicateGroup>, String>> {
        let trashed: std::collections::HashSet<ItemId> = self
            .trash
            .items(&self.items)
            .into_iter()
            .map(|item| item.id)
            .collect();
        let groups = self
            .duplicates
            .borrow()
            .iter()
            .map(|group| DuplicateGroup {
                items: group
                    .items
                    .iter()
                    .filter(|item| !trashed.contains(&item.id))
                    .cloned()
                    .collect(),
            })
            .filter(|group| group.items.len() > 1)
            .collect();
        ready(Ok(groups))
    }

    fn duplicates_changed(&self) -> LocalFuture<()> {
        Box::pin(std::future::pending())
    }

    fn keep_duplicate(&self, group: Vec<ItemId>, keep: ItemId) -> LocalFuture<Result<(), String>> {
        for shown in self.duplicates.borrow_mut().iter_mut() {
            if shown.items.iter().any(|item| group.contains(&item.id))
                && let Some(index) = shown.items.iter().position(|item| item.id == keep)
            {
                let kept = shown.items.remove(index);
                shown.items.insert(0, kept);
            }
        }
        ready(Ok(()))
    }

    fn dismiss_duplicates(&self, group: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        self.duplicates
            .borrow_mut()
            .retain(|shown| !shown.items.iter().any(|item| group.contains(&item.id)));
        ready(Ok(()))
    }

    /// Moves the copies named to the Trash, as the library does: none if
    /// one is also kept.
    fn remove_duplicates(
        &self,
        removals: Vec<DuplicateRemoval>,
    ) -> LocalFuture<Result<RemovedDuplicates, String>> {
        self.removals.borrow_mut().push(removals.clone());
        let kept: Vec<ItemId> = removals.iter().map(|removal| removal.keep).collect();
        let remove: Vec<ItemId> = removals
            .iter()
            .flat_map(|removal| removal.remove.iter().copied())
            .collect();
        if remove.iter().any(|item| kept.contains(item)) {
            return ready(Err("A kept photo was marked for removal.".to_owned()));
        }
        let moved = self.trash.change(&LibraryChange::MoveToTrash(remove));
        ready(Ok(RemovedDuplicates {
            moved,
            ..RemovedDuplicates::default()
        }))
    }
}

/// How long [`run_for`] waits for frames that do not come.
const FRAMES_DEADLINE: Duration = Duration::from_secs(5);

/// Runs the main loop for `duration`, and until each window shown has
/// drawn two frames since: what the interface does at its next layout
/// (the header folding its buttons, a popover placed) is done then,
/// however late a busy machine draws (#107).
fn run_for(duration: Duration) {
    let context = glib::MainContext::default();
    let started = std::time::Instant::now();
    let windows: Vec<(gtk::Window, gdk::FrameClock, i64)> = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .filter(|window| window.is_mapped())
        .filter_map(|window| {
            let clock = window.frame_clock()?;
            let frame = clock.frame_counter();
            Some((window, clock, frame))
        })
        .collect();
    loop {
        context.iteration(false);
        let elapsed = started.elapsed();
        let mut drawn = true;
        for (window, clock, frame) in &windows {
            if window.is_mapped() && clock.frame_counter() < frame + 2 {
                drawn = false;
                clock.request_phase(gdk::FrameClockPhase::LAYOUT);
            }
        }
        if elapsed >= duration && (drawn || elapsed >= duration + FRAMES_DEADLINE) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if let Ok(widget) = widget.clone().downcast::<T>() {
            found.push(widget);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push(current);
        }
    }
    found
}

/// The application test windows belong to: one per process, as the
/// tests share the session bus.
fn test_application() -> gtk::Application {
    thread_local! {
        static APPLICATION: gtk::Application = {
            let app = gtk::Application::builder().build();
            app.register(None::<&gtk::gio::Cancellable>)
                .expect("register the test application");
            app
        };
    }
    APPLICATION.with(Clone::clone)
}

#[gtk::test]
fn the_window_shows_a_recycled_window_of_tiles_in_every_style() {
    crate::style::install();
    let app = test_application();
    let items = generate_items(5000, 7);
    let window =
        crate::main_window::build(&app, Rc::new(SmallLibrary::new(items)), None, None, None);
    window.set_default_size(1000, 700);
    window.present();
    run_for(Duration::from_millis(300));

    let root = window.clone().upcast::<gtk::Widget>();
    let view = descendants::<TimelineView>(&root)
        .pop()
        .expect("the window holds a timeline");
    for style in [TileStyle::Square, TileStyle::Whole, TileStyle::Mosaic] {
        view.set_style(style);
        run_for(Duration::from_millis(100));
        let shown = descendants::<Tile>(&root)
            .into_iter()
            .filter(|tile| tile.is_child_visible())
            .count();
        // Only the rows in view, plus a margin, have tiles: a fraction of
        // the 5,000 items.
        assert!(shown > 10 && shown < 600, "{style:?}: {shown} tiles shown");
    }

    // Scrolling far recycles the tiles rather than making more.
    let made = descendants::<Tile>(&root).len();
    let adjustment = view.vadjustment().expect("the view scrolls");
    for step in 1..=10 {
        adjustment.set_value(adjustment.upper() * f64::from(step) / 10.0);
        run_for(Duration::from_millis(30));
    }
    assert!(descendants::<Tile>(&root).len() <= made * 2);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn replacing_items_cancels_pending_details_and_dismisses_the_card() {
    let items = generate_items(1, 7);
    let source = Rc::new(SmallLibrary::new(items.clone()));
    let (release, delay) = async_channel::bounded(1);
    source.details_delay.set(Some(delay));
    let view = TimelineView::new(source.clone(), 0.0, None);
    let window = gtk::Window::builder()
        .default_width(400)
        .default_height(300)
        .child(&view)
        .build();
    view.set_items(items.clone());
    window.present();
    run_for(Duration::from_millis(100));

    let tile = descendants::<Tile>(view.upcast_ref()).pop().expect("tile");
    let bounds = tile.compute_bounds(&view).expect("tile bounds");
    let motion = view
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("motion controller");
    let hover = || {
        motion.emit_by_name::<()>(
            "motion",
            &[
                &f64::from(bounds.center().x()),
                &f64::from(bounds.center().y()),
            ],
        )
    };
    let card = descendants::<gtk::Popover>(view.upcast_ref())
        .pop()
        .expect("hover card");
    // The card shows only over a selected picture.
    view.select_all();

    hover();
    run_for(Duration::from_millis(450));
    assert!(source.details_delay.take().is_none(), "details requested");
    view.set_items(items.clone());
    run_for(Duration::from_millis(100));
    assert!(
        release.is_closed(),
        "the pending details future was dropped"
    );

    hover();
    run_for(Duration::from_millis(450));
    assert!(card.is_visible());
    view.set_items(items);
    run_for(Duration::from_millis(250));
    assert!(!card.is_visible());
    window.close();
}

/// People whose changes are recorded, and held until released when
/// `hold` is set: a scanner holding the database. A main face chosen
/// becomes the person's cover, as in the library.
struct FakePeople {
    overview: Rc<RefCell<PeopleOverview>>,
    faces: Vec<FaceInfo>,
    person_items: Vec<ItemId>,
    changes: Rc<RefCell<Vec<PeopleChange>>>,
    hold: RefCell<Option<async_channel::Receiver<()>>>,
    /// Says that People changed, after each change.
    changed: (async_channel::Sender<()>, async_channel::Receiver<()>),
    /// Every face whose crop was asked for, in order.
    crops: RefCell<Vec<FaceId>>,
}

impl FakePeople {
    fn new(items: &[TimelineItem]) -> Self {
        let face = |id: u64, item: usize, person: Option<(PersonId, bool)>| FaceInfo {
            face: FaceRef {
                id: FaceId(id),
                item: items[item].id,
                bounds: FaceBox {
                    x: 0.4,
                    y: 0.3,
                    width: 0.2,
                    height: 0.3,
                },
            },
            ignored: false,
            person,
        };
        let faces = vec![
            face(1, 0, Some((PersonId(1), true))),
            face(2, 1, Some((PersonId(1), false))),
            face(3, 2, None),
            face(4, 3, None),
        ];
        let person = |id: u64, name: &str, cover: &FaceInfo| Person {
            id: PersonId(id),
            name: name.to_owned(),
            hidden: false,
            photos: 2,
            cover: Some(cover.face),
            cover_chosen: false,
        };
        Self {
            overview: Rc::new(RefCell::new(PeopleOverview {
                people: vec![person(1, "Ada", &faces[0]), person(2, "Grace", &faces[1])],
                groups: vec![Group {
                    id: GroupId(9),
                    faces: 2,
                    cover: faces[2].face,
                    suggestion: Some(PersonId(2)),
                }],
            })),
            person_items: vec![items[0].id, items[1].id],
            faces,
            changes: Rc::default(),
            hold: RefCell::default(),
            changed: async_channel::unbounded(),
            crops: RefCell::default(),
        }
    }
}

fn ready<T: 'static>(value: T) -> LocalFuture<T> {
    Box::pin(std::future::ready(value))
}

impl PeopleSource for FakePeople {
    fn enabled(&self) -> LocalFuture<Result<bool, String>> {
        ready(Ok(true))
    }

    fn set_enabled(&self, _enabled: bool) -> LocalFuture<Result<(), String>> {
        ready(Ok(()))
    }

    fn delete_all(&self) -> LocalFuture<Result<(), String>> {
        ready(Ok(()))
    }

    fn changed(&self) -> LocalFuture<()> {
        let changed = self.changed.1.clone();
        Box::pin(async move {
            if changed.recv().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }

    fn scan_status(&self) -> ScanStatus {
        ScanStatus::Scanning {
            scanned: 3,
            total: 10,
            paused: true,
        }
    }

    fn overview(&self) -> LocalFuture<Result<PeopleOverview, String>> {
        ready(Ok(self.overview.borrow().clone()))
    }

    fn person_items(&self, _person: PersonId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        ready(Ok(self.person_items.clone()))
    }

    fn person_faces(&self, _person: PersonId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        ready(Ok(self.faces[..2].to_vec()))
    }

    fn group_faces(&self, _group: GroupId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        ready(Ok(self.faces[2..].to_vec()))
    }

    fn item_faces(&self, item: ItemId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        let faces = self
            .faces
            .iter()
            .filter(|face| face.face.item == item)
            .copied()
            .collect();
        ready(Ok(faces))
    }

    fn face_image(&self, face: FaceRef) -> LocalFuture<Option<gdk::Texture>> {
        self.crops.borrow_mut().push(face.id);
        let texture = gdk::MemoryTexture::new(
            2,
            2,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(vec![128u8; 12]),
            6,
        );
        ready(Some(texture.upcast()))
    }

    fn change(&self, change: PeopleChange) -> LocalFuture<Result<(), String>> {
        let hold = self.hold.borrow().clone();
        let changes = self.changes.clone();
        let overview = self.overview.clone();
        let faces = self.faces.clone();
        let changed = self.changed.0.clone();
        Box::pin(async move {
            if let Some(hold) = hold {
                let _ = hold.recv().await;
            }
            if let PeopleChange::MainFace { person, face } = &change
                && let Some(person) = overview
                    .borrow_mut()
                    .people
                    .iter_mut()
                    .find(|candidate| candidate.id == *person)
            {
                if let Some(face) = faces.iter().find(|info| Some(info.face.id) == *face) {
                    person.cover = Some(face.face);
                }
                person.cover_chosen = face.is_some();
            }
            changes.borrow_mut().push(change);
            let _ = changed.send_blocking(());
            Ok(())
        })
    }
}

/// The main window over a small library with People, shown at its
/// default size.
fn people_window(people: Rc<FakePeople>) -> (gtk::ApplicationWindow, gtk::Widget) {
    people_window_of(people, None)
}

/// The same, `width` wide if given.
fn people_window_of(
    people: Rc<FakePeople>,
    width: Option<i32>,
) -> (gtk::ApplicationWindow, gtk::Widget) {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    people_window_with(people, library, width)
}

/// The same over `library`.
fn people_window_with(
    people: Rc<FakePeople>,
    library: Rc<SmallLibrary>,
    width: Option<i32>,
) -> (gtk::ApplicationWindow, gtk::Widget) {
    crate::style::install();
    let app = test_application();
    let window = crate::main_window::build(&app, library, Some(people), None, None);
    if let Some(width) = width {
        window.set_default_size(width, 700);
    }
    window.present();
    run_for(Duration::from_millis(200));
    let root = window.clone().upcast::<gtk::Widget>();
    (window, root)
}

fn label_shown(root: &gtk::Widget, text: &str) -> bool {
    descendants::<gtk::Label>(root)
        .iter()
        .any(|label| label.label() == text && label.is_drawable())
}

fn button_labelled(root: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root).into_iter().find(|button| {
        button.is_drawable()
            && (button.label().as_deref() == Some(text)
                || button.tooltip_text().as_deref() == Some(text)
                || descendants::<gtk::Label>(button.upcast_ref())
                    .iter()
                    .any(|label| label.label() == text))
    })
}

/// The window's header actions.
fn header_actions(root: &gtk::Widget) -> HeaderActions {
    descendants::<HeaderActions>(root)
        .into_iter()
        .find(|actions| actions.is_drawable())
        .expect("the header's actions")
}

/// The header's action labelled `text`, shown or in the "More actions"
/// menu: either way, clicking it acts.
fn header_button(root: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(header_actions(root).upcast_ref())
        .into_iter()
        .find(|button| {
            button.is_visible()
                && (button.label().as_deref() == Some(text)
                    || descendants::<gtk::Label>(button.upcast_ref())
                        .iter()
                        .any(|label| label.label() == text))
        })
}

/// The entry labelled `text` of the open `menu`.
fn menu_entry(menu: &gtk::PopoverMenu, text: &str) -> gtk::Widget {
    descendants::<gtk::Widget>(menu.upcast_ref())
        .into_iter()
        .find(|entry| {
            entry.type_().name() == "GtkModelButton"
                && descendants::<gtk::Label>(entry)
                    .iter()
                    .any(|label| label.label() == text)
        })
        .expect(text)
}

/// The menu shown under `root`.
fn open_menu_under(root: &gtk::Widget) -> gtk::PopoverMenu {
    descendants::<gtk::PopoverMenu>(root)
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("a menu")
}

/// Chooses `entry`, "To album…" or "Tag…", in the header's Add menu.
fn add_from_header(root: &gtk::Widget, entry: &str) {
    header_button(root, "Add").expect("Add").emit_clicked();
    run_for(Duration::from_millis(50));
    menu_entry(&open_menu_under(root), entry).emit_by_name::<()>("clicked", &[]);
    run_for(Duration::from_millis(50));
}

/// Opens Ada's faces and selects the second.
fn select_adas_second_face(root: &gtk::Widget) {
    button_labelled(root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    descendants::<gtk::ToggleButton>(root)
        .into_iter()
        .find(|button| button.is_drawable() && button.label().as_deref() == Some("Faces"))
        .expect("the faces toggle")
        .set_active(true);
    run_for(Duration::from_millis(100));
    let grid = descendants::<gtk::GridView>(root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("Ada's faces");
    grid.model().expect("a selection").select_item(1, true);
    run_for(Duration::from_millis(50));
}

/// Chooses People in the sidebar.
fn open_people(root: &gtk::Widget) {
    let list = descendants::<gtk::ListBox>(root)
        .into_iter()
        .find(|list| list.has_css_class("sidebar-list"))
        .expect("the sidebar");
    let row = descendants::<gtk::ListBoxRow>(list.upcast_ref())
        .into_iter()
        .find(|row| {
            row.is_visible()
                && row.is_activatable()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == "People")
        })
        .expect("the People row");
    list.emit_by_name::<()>("row-activated", &[&row]);
    run_for(Duration::from_millis(150));
}

#[gtk::test]
fn people_shows_everyone_and_opens_a_person_and_a_group() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));

    open_people(&root);
    assert!(label_shown(&root, "Ada"));
    assert!(label_shown(&root, "Grace?"), "the group asks about Grace");
    assert!(label_shown(
        &root,
        "Paused on battery: 3 of 10 photos done locally."
    ));
    let avatars = descendants::<FaceAvatar>(&root);
    assert_eq!(avatars.iter().filter(|avatar| avatar.has_crop()).count(), 3);

    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    assert!(header_button(&root, "Rename…").is_some());
    let timelines = descendants::<TimelineView>(&root);
    let theirs = timelines
        .iter()
        .find(|view| view.is_drawable())
        .expect("the person's timeline");
    let shown = descendants::<Tile>(theirs.upcast_ref())
        .into_iter()
        .filter(|tile| tile.is_child_visible())
        .count();
    assert_eq!(shown, 2, "Ada's two photos");

    // Back to everyone, then the group.
    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert!(label_shown(&root, "Is this Grace?"));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_groups_question_is_answered_from_its_card_too() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    // A larger group, unnamed, read first.
    let cover = people.faces[2].face;
    people.overview.borrow_mut().groups.insert(
        0,
        Group {
            id: GroupId(8),
            faces: 5,
            cover,
            suggestion: None,
        },
    );
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    // Those to confirm come first.
    let groups = descendants::<gtk::FlowBox>(&root)
        .into_iter()
        .find(|flow| label_shown(flow.upcast_ref(), "Grace?"))
        .expect("Who is this?");
    let titles: Vec<String> = (0..)
        .map_while(|index| groups.child_at_index(index))
        .map(|child| {
            descendants::<gtk::Label>(child.upcast_ref())
                .into_iter()
                .find(|label| label.has_css_class("card-title"))
                .expect("a title")
                .label()
                .to_string()
        })
        .collect();
    assert_eq!(titles, ["Grace?", "Unnamed"]);
    let card = button_labelled(&root, "Grace?").expect("Grace?");
    let ask = |card: &gtk::Button| {
        card.observe_controllers()
            .iter::<glib::Object>()
            .flatten()
            .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
            .find(|gesture| gesture.button() == gdk::BUTTON_SECONDARY)
            .expect("the card's menu")
            .emit_by_name::<()>("pressed", &[&1i32, &10.0f64, &10.0f64]);
        run_for(Duration::from_millis(50));
    };

    // A secondary click: the answers, without opening the group.
    ask(&card);
    let menu = open_menu_under(&root);
    menu_entry(&menu, "Yes, it is Grace");
    menu_entry(&menu, "No, not Grace").emit_by_name::<()>("clicked", &[]);
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "Ada"), "still on everyone");
    assert_eq!(
        *people.changes.borrow(),
        [PeopleChange::Reject {
            faces: vec![FaceId(3), FaceId(4)],
            person: PersonId(2),
        }]
    );
    assert!(label_shown(&root, "Not Grace."));

    // Once answered, the card has no question: no menu.
    people.overview.borrow_mut().groups[1].suggestion = None;
    people.changed.0.send_blocking(()).expect("changed");
    // Read again once People settles, half a second later.
    run_for(Duration::from_millis(700));
    let card = button_labelled(&root, "Unnamed").expect("Unnamed");
    ask(&card);
    assert!(
        descendants::<gtk::PopoverMenu>(&root)
            .iter()
            .all(|menu| !menu.is_visible())
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_change_waiting_for_the_database_leaves_the_window_usable() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (release, hold) = async_channel::bounded(1);
    people.hold.replace(Some(hold));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));

    button_labelled(&root, "Yes").expect("Yes").emit_clicked();
    run_for(Duration::from_millis(100));
    // Stored later: the window goes on meanwhile, saying so.
    assert!(people.changes.borrow().is_empty());
    let spinner = descendants::<gtk::Spinner>(&root)
        .into_iter()
        .find(|spinner| spinner.tooltip_text().as_deref() == Some("Storing changes"))
        .expect("the header's spinner");
    assert!(spinner.is_visible() && spinner.is_spinning());
    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "Ada"));

    release.send_blocking(()).expect("release");
    run_for(Duration::from_millis(100));
    assert_eq!(
        *people.changes.borrow(),
        [PeopleChange::Assign {
            faces: vec![FaceId(3), FaceId(4)],
            person: PersonId(2),
        }]
    );
    assert!(!spinner.is_visible());
    let note = descendants::<gtk::Stack>(&root)
        .into_iter()
        .find(|widget| widget.has_css_class("notification"))
        .expect("the note");
    assert!(note.is_visible());
    assert!(label_shown(&root, "These 2 faces are Grace."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_click_on_empty_space_or_on_the_only_face_selected_deselects() {
    use crate::people_pages::{pressed_on, released_on};
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    open_people(&root);
    select_adas_second_face(&root);
    let grid = descendants::<gtk::GridView>(&root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("Ada's faces");
    let selection = grid.model().expect("a selection");
    // A plain click, as the grid's gesture sees it once GTK has had it.
    let click_at = |(x, y): (f64, f64)| {
        released_on(&grid, pressed_on(&grid, x, y));
        run_for(Duration::from_millis(50));
    };
    let mut faces = Vec::new();
    let mut child = grid.first_child();
    while let Some(face) = child {
        child = face.next_sibling();
        if face.is_drawable() {
            faces.push(face);
        }
    }
    assert!(faces.len() >= 2);
    let centre = |face: &gtk::Widget| {
        let bounds = face.compute_bounds(&grid).expect("in the grid");
        (
            f64::from(bounds.x() + bounds.width() / 2.0),
            f64::from(bounds.y() + bounds.height() / 2.0),
        )
    };

    // The only face selected, clicked again: none is.
    let selected = faces
        .iter()
        .find(|face| face.state_flags().contains(gtk::StateFlags::SELECTED))
        .expect("the selected face");
    click_at(centre(selected));
    assert_eq!(selection.selection().size(), 0);
    assert!(header_button(&root, "Confirm").is_none());

    // One of several, clicked: GTK's own click narrows to it, not this.
    selection.select_all();
    run_for(Duration::from_millis(50));
    let all = selection.selection().size();
    assert!(all >= 2);
    click_at(centre(&faces[0]));
    assert_eq!(selection.selection().size(), all);

    // Empty space, past the last face: none is selected.
    let (_, row) = centre(&faces[0]);
    click_at((f64::from(grid.width()) - 4.0, row));
    assert_eq!(selection.selection().size(), 0);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_main_face_chosen_on_a_persons_page_shows_on_their_card() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    let card_face = |root: &gtk::Widget| {
        let card = button_labelled(root, "Ada").expect("Ada's card");
        descendants::<FaceAvatar>(card.upcast_ref())
            .pop()
            .and_then(|avatar| avatar.face())
            .map(|face| face.id)
    };
    assert_eq!(card_face(&root), Some(FaceId(1)), "chosen automatically");
    select_adas_second_face(&root);
    assert!(header_button(&root, "Use automatic main face").is_none());

    header_button(&root, "Use as main face")
        .expect("the action")
        .emit_clicked();
    run_for(Duration::from_millis(150));

    assert_eq!(
        *people.changes.borrow(),
        [PeopleChange::MainFace {
            person: PersonId(1),
            face: Some(FaceId(2)),
        }]
    );
    assert!(label_shown(&root, "This face now stands for Ada."));
    assert!(
        header_button(&root, "Use automatic main face").is_some(),
        "the way back to the automatic choice"
    );
    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(150));
    assert_eq!(card_face(&root), Some(FaceId(2)));
    window.close();
    run_for(Duration::from_millis(50));
}

/// The shown grid of faces, and the window's frosted header.
fn face_grid_and_header(root: &gtk::Widget) -> (gtk::GridView, gtk::Widget) {
    let grid = descendants::<gtk::GridView>(root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("a grid of faces");
    let header = descendants::<gtk::Widget>(root)
        .into_iter()
        .find(|widget| widget.is_drawable() && widget.has_css_class("glass-header"))
        .expect("the header");
    (grid, header)
}

/// Checks that the shown grid of faces fills its page under the header,
/// as the timeline does: its scrolled window starts at the header's top,
/// so the faces scroll under the glass, and its first row starts at the
/// header's inset.
fn assert_faces_under_the_header(root: &gtk::Widget, what: &str) {
    let (grid, header) = face_grid_and_header(root);
    let header = bounds_in(&header, root);
    let scroller = grid
        .parent()
        .and_downcast::<gtk::ScrolledWindow>()
        .expect("the grid scrolls");
    assert!(
        bounds_in(&scroller, root).y() <= header.y() + 0.5,
        "{what}: the faces scroll under the header"
    );
    let first_row = descendants::<gtk::Box>(grid.upcast_ref())
        .into_iter()
        .filter(|cell| cell.is_drawable() && cell.has_css_class("face-cell"))
        .filter_map(|cell| cell.parent())
        .map(|child| bounds_in(&child, root).y())
        .reduce(f32::min)
        .expect("faces shown");
    let inset = crate::header::HEADER_HEIGHT as f32 + crate::main_window::HEADER_CLEARANCE;
    assert!(
        (first_row - (header.y() + inset)).abs() < 0.5,
        "{what}: the first row starts at the header's inset, not at {first_row}"
    );
    // Its scrollbar starts below the header, where it can be grabbed.
    assert_eq!(
        scroller.vscrollbar().margin_top() as f32,
        inset,
        "{what}: the scrollbar starts below the header"
    );
}

#[gtk::test]
fn a_grid_of_faces_fills_its_page_under_the_header() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    select_adas_second_face(&root);
    assert_faces_under_the_header(&root, "a person's faces");

    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    assert_faces_under_the_header(&root, "a group's faces");
    window.close();
    run_for(Duration::from_millis(50));
}

/// Ctrl+A selects every face of a person's Faces page, as it selects
/// every picture of a timeline, and Esc clears them (#69).
#[gtk::test]
fn ctrl_a_selects_every_face_shown() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    select_adas_second_face(&root);
    let (grid, _) = face_grid_and_header(&root);
    let selection = grid.model().expect("a selection");

    assert!(press_shortcut(&window, "<Control>a"));
    assert_eq!(selection.selection().size(), 2, "both of Ada's faces");
    let actions = header_actions(&root);
    assert!(label_shown(actions.upcast_ref(), "2 selected"));
    assert!(header_button(&root, "Confirm").is_some_and(|button| button.is_drawable()));

    press_escape(&window);
    assert!(selection.selection().is_empty());
    assert!(!label_shown(actions.upcast_ref(), "2 selected"));
    assert!(
        grid.is_drawable(),
        "Esc cleared the selection, not the page"
    );
    window.close();
    run_for(Duration::from_millis(50));
}

/// The bounds of `widget` in `root`'s coordinates.
fn bounds_in(widget: &impl IsA<gtk::Widget>, root: &gtk::Widget) -> gtk::graphene::Rect {
    widget.compute_bounds(root).expect("bounds")
}

/// The drawn heights (borders and padding included) of the toggle groups
/// and of every other button in `widget`.
fn heights(widget: &impl IsA<gtk::Widget>) -> (Vec<f32>, Vec<f32>) {
    let widget = widget.upcast_ref();
    let groups = descendants::<gtk::Box>(widget)
        .into_iter()
        .filter(|group| group.is_drawable() && group.has_css_class("style-switch"))
        .map(|group| bounds_in(&group, widget).height())
        .collect();
    let buttons = descendants::<gtk::Button>(widget)
        .into_iter()
        .filter(|button| {
            button.is_drawable()
                && !button
                    .parent()
                    .is_some_and(|parent| parent.has_css_class("style-switch"))
        })
        .map(|button| bounds_in(&button, widget).height())
        .collect();
    (groups, buttons)
}

/// The header's slot for the controls of the view shown.
fn view_controls(root: &gtk::Widget) -> gtk::Box {
    descendants::<gtk::Box>(root)
        .into_iter()
        .find(|slot| slot.is_drawable() && slot.has_css_class("view-controls"))
        .expect("the view's controls")
}

/// Checks that `control` sits in the header's controls at the right, not
/// among the centred actions.
fn assert_at_the_right(root: &gtk::Widget, control: &impl IsA<gtk::Widget>, what: &str) {
    let control = control.upcast_ref();
    assert!(control.is_drawable(), "{what} shown");
    let slot = view_controls(root);
    assert!(control.is_ancestor(&slot), "{what} in the view's controls");
    let actions = header_actions(root);
    assert!(!control.is_ancestor(&actions), "{what} not centred");
    let bar = slot
        .ancestor(gtk::CenterBox::static_type())
        .and_downcast::<gtk::CenterBox>()
        .expect("the header");
    assert!(
        slot.is_ancestor(&bar.end_widget().expect("the right side")),
        "{what} at the right"
    );
    let (shown, centre) = (bounds_in(control, root), bounds_in(&actions, root));
    assert!(
        shown.x() >= centre.x() + centre.width() - 0.5,
        "{what} right of the actions"
    );
}

#[gtk::test]
fn actions_sit_in_the_header_as_tall_as_the_toggle_groups() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    // Wide enough for a face's first actions beside the thumbnail size and
    // the search field: at the default width all but Confirm fold into
    // "More actions".
    let (window, root) = people_window_of(Rc::clone(&people), Some(1600));
    let actions = header_actions(&root);
    assert!(
        actions
            .ancestor(gtk::CenterBox::static_type())
            .is_some_and(|bar| bar.has_css_class("glass-header")),
        "centred in the header"
    );
    // The timeline's style group, its size buttons and the selection's
    // actions.
    let view = shown_timeline(&root);
    click(&view, photos(&view)[0] as usize, NONE);
    let (groups, controls) = heights(&view_controls(&root));
    assert_eq!(groups.len(), 1);
    assert!(controls.len() >= 2);
    let (none, buttons) = heights(&actions);
    assert!(none.is_empty(), "no toggle group among the actions");
    assert!(buttons.len() >= 2);
    assert!(
        controls
            .iter()
            .chain(&buttons)
            .all(|height| *height == groups[0]),
        "{controls:?} {buttons:?} {groups:?}"
    );
    view.clear_selection();
    let group = groups[0];

    // The viewer's toggles.
    open_first_photo(&root);
    let (_, toggles) = heights(&view_controls(&root));
    assert!(!toggles.is_empty());
    assert!(
        toggles.iter().all(|height| *height == group),
        "{toggles:?} {group}"
    );
    press_escape(&window);

    open_people(&root);
    select_adas_second_face(&root);
    let actions = header_actions(&root);
    for text in ["Confirm", "Not them", "Move to…"] {
        let button = header_button(&root, text).expect(text);
        assert!(button.is_drawable(), "{text} shown in the header");
    }
    assert!(label_shown(actions.upcast_ref(), "1 selected"));
    let page = descendants::<gtk::Stack>(&root)
        .into_iter()
        .find(|stack| stack.has_css_class("pages"))
        .expect("the pages");
    assert!(
        descendants::<gtk::Button>(page.upcast_ref())
            .iter()
            .all(|button| button.label().as_deref() != Some("Confirm")),
        "no actions in the page itself"
    );
    let (groups, _) = heights(&view_controls(&root));
    assert_eq!(groups, [group], "photos or faces");
    let (_, buttons) = heights(&actions);
    assert!(buttons.len() >= 5);
    assert!(
        buttons.iter().all(|height| *height == group),
        "{buttons:?} {group}"
    );

    assert!(people.changes.borrow().is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

/// The toggle labelled `text` or with the tooltip `text`, shown.
fn toggle_labelled(root: &gtk::Widget, text: &str) -> gtk::ToggleButton {
    descendants::<gtk::ToggleButton>(root)
        .into_iter()
        .find(|toggle| {
            toggle.is_drawable()
                && (toggle.label().as_deref() == Some(text)
                    || toggle.tooltip_text().as_deref() == Some(text))
        })
        .expect(text)
}

#[gtk::test]
fn view_controls_sit_at_the_right_and_only_actions_are_centred() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    let scale = |root: &gtk::Widget| {
        descendants::<gtk::Scale>(root)
            .into_iter()
            .find(|scale| scale.is_drawable())
            .expect("the thumbnail size")
    };

    // The timeline, with a picture selected.
    let view = shown_timeline(&root);
    click(&view, photos(&view)[0] as usize, NONE);
    assert_at_the_right(&root, &toggle_labelled(&root, "Mosaic"), "the style");
    assert_at_the_right(&root, &scale(&root), "the size slider");
    assert_at_the_right(
        &root,
        &button_labelled(&root, "Larger thumbnails").expect("larger"),
        "the larger button",
    );
    assert!(label_shown(
        header_actions(&root).upcast_ref(),
        "1 selected"
    ));
    view.clear_selection();

    // A person's photos, then their faces with one selected.
    open_people(&root);
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    assert_at_the_right(&root, &toggle_labelled(&root, "Photos"), "Photos");
    assert_at_the_right(&root, &toggle_labelled(&root, "Mosaic"), "the style");
    assert_at_the_right(&root, &scale(&root), "the size slider");
    let switch_at = |root: &gtk::Widget, text: &str| {
        let switch = toggle_labelled(root, text).parent().expect("the switch");
        bounds_in(&switch, root).x()
    };
    let photos_at = switch_at(&root, "Photos");
    assert!(
        photos_at < bounds_in(&toggle_labelled(&root, "Square"), &root).x(),
        "the switch sits just left of the thumbnail controls"
    );
    button_labelled(&root, "Back").expect("Back").emit_clicked();
    run_for(Duration::from_millis(100));
    select_adas_second_face(&root);
    assert_at_the_right(&root, &toggle_labelled(&root, "Faces"), "Faces");
    assert!(
        switch_at(&root, "Faces") > photos_at,
        "with the style hidden, the switch moves right"
    );
    let confirm = header_button(&root, "Confirm").expect("Confirm");
    assert!(
        confirm.is_ancestor(&header_actions(&root)),
        "Confirm centred"
    );
    assert!(
        !descendants::<gtk::ToggleButton>(view_controls(&root).upcast_ref())
            .iter()
            .any(|toggle| toggle.is_drawable() && toggle.label().as_deref() == Some("Mosaic")),
        "no thumbnail style for faces"
    );
    assert_at_the_right(&root, &scale(&root), "the size slider, for the faces");

    // The viewer.
    toggle_labelled(&root, "Photos").set_active(true);
    run_for(Duration::from_millis(100));
    open_first_photo(&root);
    assert_at_the_right(&root, &toggle_labelled(&root, "Information"), "ⓘ");
    // "Faces in this photo" acts on the picture: centred, as in the grid.
    assert!(
        toggle_labelled(&root, "Faces in this photo").is_ancestor(&header_actions(&root)),
        "the faces toggle centred"
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_narrow_window_folds_the_last_actions_into_a_menu() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    select_adas_second_face(&root);
    let actions = header_actions(&root);
    let more = actions.more();
    assert!(more.is_drawable(), "the menu");
    let hide = header_button(&root, "Hide").expect("Hide");
    assert!(!hide.is_drawable(), "folded into the menu");
    assert!(header_button(&root, "Confirm").is_some_and(|button| button.is_drawable()));

    // Nothing overlaps the title or the window's buttons.
    let bar = actions
        .ancestor(gtk::CenterBox::static_type())
        .and_downcast::<gtk::CenterBox>()
        .expect("the header");
    let (start, end) = (
        bar.start_widget().expect("start"),
        bar.end_widget().expect("end"),
    );
    let (start, center, end) = (
        bounds_in(&start, &root),
        bounds_in(&actions, &root),
        bounds_in(&end, &root),
    );
    assert!(start.x() + start.width() <= center.x() + 0.5);
    assert!(center.x() + center.width() <= end.x() + 0.5);
    for button in descendants::<gtk::Button>(actions.upcast_ref())
        .into_iter()
        .filter(|button| button.is_drawable())
    {
        let shown = bounds_in(&button, &root);
        assert!(shown.x() >= center.x() - 0.5);
        assert!(shown.x() + shown.width() <= center.x() + center.width() + 0.5);
    }
    // The view's controls stay in sight, at the right, in the window.
    assert_at_the_right(&root, &toggle_labelled(&root, "Faces"), "Faces");
    assert!(end.x() + end.width() <= root.width() as f32 + 0.5);

    // The menu's entry does what the button does.
    more.popup();
    run_for(Duration::from_millis(100));
    let popover = more.popover().expect("the menu");
    descendants::<gtk::Button>(popover.upcast_ref())
        .into_iter()
        .find(|entry| entry.label().as_deref() == Some("Hide"))
        .expect("Hide in the menu")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        *people.changes.borrow(),
        [PeopleChange::Hide {
            person: PersonId(1),
            hidden: true,
        }]
    );
    window.close();
    run_for(Duration::from_millis(50));
}

/// Presses Esc where nothing else takes it: the window's own shortcut.
/// Activates the Esc shortcut of `widget` (a window), as the key would.
fn activate_escape(widget: &gtk::Widget) {
    let controllers = widget.observe_controllers();
    let escape = (0..controllers.n_items())
        .filter_map(|position| {
            controllers
                .item(position)
                .and_downcast::<gtk::ShortcutController>()
        })
        .flat_map(|controller| {
            (0..controller.n_items())
                .filter_map(|position| controller.item(position).and_downcast::<gtk::Shortcut>())
                .collect::<Vec<_>>()
        })
        .find(|shortcut| {
            shortcut
                .trigger()
                .is_some_and(|trigger| trigger.to_str() == "Escape")
        })
        .and_then(|shortcut| shortcut.action())
        .expect("the window's Esc");
    escape.activate(gtk::ShortcutActionFlags::empty(), widget, None);
}

fn press_escape(window: &gtk::ApplicationWindow) {
    activate_escape(window.upcast_ref());
    // Past the viewer's closing transition.
    run_for(Duration::from_millis(300));
}

fn viewer_shown(root: &gtk::Widget) -> bool {
    descendants::<crate::picture_view::PictureView>(root)
        .iter()
        .any(|view| view.is_drawable())
}

const FACES_HINT: &str = "Click a face to correct it. Drag across a face Glister missed to add it.";

/// Opens the viewer on the first photo of the timeline shown.
fn open_first_photo(root: &gtk::Widget) {
    let view = descendants::<TimelineView>(root)
        .into_iter()
        .find(|view| view.is_drawable())
        .expect("a timeline");
    let index = view
        .items()
        .iter()
        .position(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo");
    view.emit_by_name::<()>("item-activated", &[&(index as u32)]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(root));
}

#[gtk::test]
fn esc_goes_back_one_level_at_a_time() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(people);

    // Faces mode, then the viewer, then the timeline it came from.
    open_first_photo(&root);
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Faces in this photo"))
        .expect("the faces toggle")
        .set_active(true);
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, FACES_HINT));
    press_escape(&window);
    assert!(!label_shown(&root, FACES_HINT));
    assert!(viewer_shown(&root), "out of faces mode, still viewing");
    press_escape(&window);
    assert!(!viewer_shown(&root));
    // Photos is a top level: Esc stays there.
    press_escape(&window);
    assert!(
        descendants::<TimelineView>(&root)
            .iter()
            .any(|view| view.is_drawable())
    );

    // A person's photo, then the person, then everyone.
    open_people(&root);
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    open_first_photo(&root);
    press_escape(&window);
    assert!(!viewer_shown(&root));
    assert_eq!(header_title(&root), "Ada", "back on Ada's page");
    press_escape(&window);
    assert_eq!(header_title(&root), "People");
    assert!(label_shown(&root, "Ada"));
    press_escape(&window);
    assert!(label_shown(&root, "Ada"), "the overview is a top level");

    // A face of a group opens its photo in faces mode; Esc returns to
    // the group, then to everyone.
    button_labelled(&root, "Grace?")
        .expect("Grace?")
        .emit_clicked();
    run_for(Duration::from_millis(150));
    let grid = descendants::<gtk::GridView>(&root)
        .into_iter()
        .find(|grid| grid.is_drawable() && grid.has_css_class("face-grid"))
        .expect("the group's faces");
    grid.emit_by_name::<()>("activate", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, FACES_HINT));
    press_escape(&window);
    assert!(!viewer_shown(&root));
    assert!(label_shown(&root, "Is this Grace?"));
    press_escape(&window);
    assert!(label_shown(&root, "Ada"));

    // Settings opens over the page, and Esc closes it.
    let settings = open_settings(&window, Tab::Library);
    assert!(label_shown(&root, "Ada"));
    press_escape_in_settings(&settings);
    assert!(settings_shown(&window).is_none());
    assert!(label_shown(&root, "Ada"));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_blurred_fill_is_a_setting_on_by_default_even_without_people() {
    crate::style::install();
    let app = test_application();
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let window = crate::main_window::build(&app, library.clone(), None, None, None);
    window.present();
    run_for(Duration::from_millis(200));
    let root = open_settings(&window, Tab::Recognition);
    assert!(!label_shown(&root, "Recognise people"), "no People here");
    let root = open_settings(&window, Tab::Browsing);
    let switch = descendants::<gtk::Switch>(&root)
        .into_iter()
        .find(|switch| {
            switch.is_drawable()
                && switch
                    .parent()
                    .is_some_and(|row| label_shown(&row, "Blurred background around pictures"))
        })
        .expect("the switch");
    assert!(switch.is_active());

    switch.set_active(false);
    run_for(Duration::from_millis(100));
    assert!(!library.blurred_fill.get(), "stored");
    assert!(!switch.state());
    window.close();
    run_for(Duration::from_millis(50));
}

/// The list of Settings → Browsing that chooses the map of a place.
fn place_map_choices(settings: &gtk::Widget) -> gtk::DropDown {
    descendants::<gtk::DropDown>(settings)
        .into_iter()
        .find(|choices| {
            choices.is_drawable()
                && choices
                    .parent()
                    .is_some_and(|row| label_shown(&row, "Map of a picture's place"))
        })
        .expect("the list")
}

#[gtk::test]
fn the_map_of_a_place_is_a_setting_the_whole_world_by_default() {
    crate::style::install();
    let app = test_application();
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let window = crate::main_window::build(&app, library.clone(), None, None, None);
    window.present();
    run_for(Duration::from_millis(200));
    let choices = place_map_choices(&open_settings(&window, Tab::Browsing));
    assert!(choices.is_sensitive());
    assert_eq!(choices.selected(), 0);
    let names: Vec<String> = (0..4)
        .filter_map(|index| {
            choices
                .model()?
                .item(index)?
                .downcast::<gtk::StringObject>()
                .ok()
        })
        .map(|name| name.string().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "The whole world",
            "3,000 km across",
            "2,000 km across",
            "1,000 km across"
        ]
    );

    choices.set_selected(3);
    run_for(Duration::from_millis(100));
    assert_eq!(library.place_map.get(), PlaceMap::Across1000, "stored");
    window.close();
    run_for(Duration::from_millis(50));

    // The next window opens on the choice.
    let window = crate::main_window::build(&app, library.clone(), None, None, None);
    window.present();
    run_for(Duration::from_millis(200));
    let choices = place_map_choices(&open_settings(&window, Tab::Browsing));
    assert_eq!(choices.selected(), 3);
    choices.set_selected(0);
    run_for(Duration::from_millis(100));
    assert_eq!(library.place_map.get(), PlaceMap::World);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn tags_in_exported_copies_are_a_setting_off_by_default() {
    crate::style::install();
    let app = test_application();
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let window = crate::main_window::build(&app, library.clone(), None, None, None);
    window.present();
    run_for(Duration::from_millis(200));
    let root = open_settings(&window, Tab::Export);
    let switch = descendants::<gtk::Switch>(&root)
        .into_iter()
        .find(|switch| {
            switch.is_drawable()
                && switch
                    .parent()
                    .is_some_and(|row| label_shown(&row, "Include tags in exported copies"))
        })
        .expect("the switch");
    assert!(!switch.is_active());

    switch.set_active(true);
    run_for(Duration::from_millis(100));
    assert!(library.export_tags.get(), "stored");
    assert!(switch.state());
    window.close();
    run_for(Duration::from_millis(50));
}

fn check_labelled(root: &gtk::Widget, text: &str) -> gtk::CheckButton {
    descendants::<gtk::CheckButton>(root)
        .into_iter()
        .find(|check| check.is_drawable() && check.label().as_deref() == Some(text))
        .expect("the check button")
}

#[gtk::test]
fn the_library_keeps_its_files_organised_only_once_confirmed() {
    crate::style::install();
    let app = test_application();
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let window = crate::main_window::build(&app, library.clone(), None, None, None);
    window.present();
    run_for(Duration::from_millis(200));
    // The moves an interrupted run left are finished at once.
    assert_eq!(*library.organised.borrow(), [false]);
    let root = open_settings(&window, Tab::Library);
    // The folder shows in a path field, read-only.
    let folder = descendants::<gtk::Entry>(&root)
        .into_iter()
        .find(|entry| entry.is_drawable() && entry.text() == "/home/user/Pictures")
        .expect("the library folder's field");
    assert!(!folder.is_editable());
    // Focused, it leaves the window's keys to the window.
    assert!(folder.grab_focus());
    assert!(
        press_shortcut(&window, "F9"),
        "not typing in a read-only field"
    );
    assert!(press_shortcut(&window, "F9"));
    let leave = check_labelled(&root, "Don\u{2019}t touch my files");
    let organise = check_labelled(&root, "Keep my library organised");
    assert!(
        leave.is_active() && !organise.is_active(),
        "left alone by default"
    );

    // Turning it on asks first, saying what moves and what Shotwell sees.
    organise.set_active(true);
    run_for(Duration::from_millis(100));
    let (dialog, cancel) = dialog_button("Keep the Library Organised?", "Cancel");
    assert!(
        descendants::<gtk::Label>(dialog.upcast_ref())
            .iter()
            .any(|label| label.label().contains("Shotwell will show them as missing"))
    );
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(!library.keep_organised.get());
    assert!(leave.is_active() && !organise.is_active());
    assert_eq!(library.organised.borrow().len(), 1, "nothing moved");

    organise.set_active(true);
    run_for(Duration::from_millis(100));
    let (_, accept) = dialog_button("Keep the Library Organised?", "Organise Files");
    accept.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.keep_organised.get(), "stored");
    assert!(organise.is_active());
    assert_eq!(*library.organised.borrow(), [false, true]);
    assert!(label_shown(&root, "3 files moved into their day folder."));

    // Files found in the library folder are added, then filed.
    button_labelled(&root, "Look for New Files")
        .expect("Look for New Files")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(library.searched.get(), 1);
    assert!(label_starting(&root, "2 photos and videos added where they are.").is_some());
    assert_eq!(*library.organised.borrow(), [false, true, true]);

    // While files move, the folder and the mode wait: Stop ends the run.
    let (open, gate) = async_channel::bounded(1);
    library.organise_gate.replace(Some(gate));
    button_labelled(&root, "Look for New Files")
        .expect("Look for New Files")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let change = button_labelled(&root, "Change Folder…").expect("Change Folder…");
    let look = button_labelled(&root, "Look for New Files").expect("Look for New Files");
    assert!(!change.is_sensitive() && !look.is_sensitive());
    assert!(!leave.is_sensitive() && !organise.is_sensitive());
    assert!(button_labelled(&root, "Stop").is_some_and(|stop| stop.is_sensitive()));
    open.send_blocking(()).expect("the run ends");
    run_for(Duration::from_millis(100));
    assert!(change.is_sensitive() && look.is_sensitive() && leave.is_sensitive());

    // Leaving the files alone asks nothing.
    leave.set_active(true);
    run_for(Duration::from_millis(100));
    assert!(!library.keep_organised.get());
    assert!(leave.is_active() && !organise.is_active());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_box_drawn_before_the_shape_is_known_stays_on_its_face() {
    use crate::picture_view::{PictureView, face_box};
    let view = PictureView::default();
    let window = gtk::Window::new();
    window.set_child(Some(&view));
    window.set_default_size(400, 400);
    window.present();
    // An item not indexed yet: its shape is unknown, so square.
    view.show(1.0, None, None);
    run_for(Duration::from_millis(100));
    let square = view.picture_rect();
    assert_eq!((square.width(), square.height()), (400.0, 400.0));
    // A face at (0.6, 0.5) of the picture, stretched there; boxed.
    let (x, y) = (square.x() + 0.6 * 400.0, square.y() + 0.5 * 400.0);
    let drawn = face_box(&square, (x - 20.0, y - 20.0, x + 20.0, y + 20.0));

    // The decoded picture is twice as wide as high.
    let texture = gdk::MemoryTexture::new(
        2,
        1,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(vec![0u8; 6]),
        6,
    );
    view.sharpen(texture.upcast(), None);
    run_for(Duration::from_millis(100));
    let picture = view.picture_rect();
    assert_eq!((picture.width(), picture.height()), (400.0, 200.0));
    let face = (picture.x() + 0.6 * 400.0, picture.y() + 0.5 * 200.0);
    let left = picture.x() + drawn.x * picture.width();
    let top = picture.y() + drawn.y * picture.height();
    assert!(left < face.0 && face.0 < left + drawn.width * picture.width());
    assert!(top < face.1 && face.1 < top + drawn.height * picture.height());
    window.close();
    run_for(Duration::from_millis(50));
}

/// The main window over a small library without People, shown.
fn small_window(library: Rc<SmallLibrary>) -> (gtk::ApplicationWindow, gtk::Widget) {
    crate::style::install();
    let window = crate::main_window::build(&test_application(), library, None, None, None);
    window.set_default_size(1000, 700);
    window.present();
    run_for(Duration::from_millis(200));
    let root = window.clone().upcast::<gtk::Widget>();
    (window, root)
}

fn shown_timeline(root: &gtk::Widget) -> TimelineView {
    descendants::<TimelineView>(root)
        .into_iter()
        .find(|view| view.is_drawable())
        .expect("a timeline")
}

/// The indices of the photos of `view`.
fn photos(view: &TimelineView) -> Vec<u32> {
    view.items()
        .iter()
        .enumerate()
        .filter(|(_, item)| item.kind == crate::source::MediaKind::Photo)
        .map(|(index, _)| index as u32)
        .collect()
}

#[gtk::test]
fn the_viewer_keeps_the_focus_and_gives_it_back() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let view = shown_timeline(&root);
    assert!(view.grab_focus());
    view.emit_by_name::<()>("item-activated", &[&photos(&view)[0]]);
    run_for(Duration::from_millis(100));
    assert!(
        GtkWindowExt::focus(&window)
            .is_some_and(|focus| focus.is::<crate::picture_view::PictureView>())
    );
    // Nothing behind the viewer takes the focus, as Shift+Tab would.
    assert!(!view.grab_focus());

    press_escape(&window);
    assert_eq!(
        GtkWindowExt::focus(&window),
        Some(view.clone().upcast::<gtk::Widget>())
    );
    window.close();
    run_for(Duration::from_millis(50));
}

/// The Settings window over `parent`, while shown.
/// `parent`'s Settings window, shown or not.
fn settings_of(parent: &gtk::ApplicationWindow) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.title().as_deref() == Some("Settings")
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        })
}

fn settings_shown(parent: &gtk::ApplicationWindow) -> Option<gtk::Window> {
    settings_of(parent).filter(|settings| settings.is_visible())
}

/// Opens Settings from `window`'s action, on `tab`: its window.
fn open_settings(window: &gtk::ApplicationWindow, tab: Tab) -> gtk::Widget {
    WidgetExt::activate_action(window, "win.settings", None).expect("settings");
    run_for(Duration::from_millis(100));
    let settings = settings_shown(window).expect("the Settings window");
    descendants::<gtk::ToggleButton>(settings.upcast_ref())
        .into_iter()
        .find(|button| {
            button.has_css_class("settings-tab") && label_shown(button.upcast_ref(), tab.label())
        })
        .expect("the tab")
        .set_active(true);
    run_for(Duration::from_millis(100));
    settings.upcast()
}

/// Presses Esc in the Settings window `settings`.
fn press_escape_in_settings(settings: &gtk::Widget) {
    activate_escape(settings);
    run_for(Duration::from_millis(100));
}

/// Turns off the Settings switch whose row is titled `title`, on `tab`,
/// then leaves Settings.
fn turn_off_in_settings(window: &gtk::ApplicationWindow, tab: Tab, title: &str) {
    let settings = open_settings(window, tab);
    descendants::<gtk::Switch>(&settings)
        .into_iter()
        .find(|switch| {
            switch.is_drawable() && switch.parent().is_some_and(|row| label_shown(&row, title))
        })
        .expect("the switch")
        .set_active(false);
    run_for(Duration::from_millis(100));
    press_escape_in_settings(&settings);
}

#[gtk::test]
fn a_tag_says_that_suggestions_are_off_instead_of_offering_them() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(8)));
    let all: Vec<ItemId> = library.items.iter().map(|item| item.id).collect();
    library.tags.create("Cars", None, &all[..3]).expect("Cars");
    let (window, root) = small_window(Rc::clone(&library));

    turn_off_in_settings(
        &window,
        Tab::Recognition,
        "Suggest photos and videos for tags",
    );
    assert!(!library.tag_suggestions.get());
    choose_in_sidebar(&root, "Cars");
    assert!(header_button(&root, "Find suggestions").is_none());
    let notice = header_button(&root, "Suggestions are off").expect("the notice");
    assert!(!label_shown(&root, crate::collection_page::SUGGESTIONS_OFF));
    notice.emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, crate::collection_page::SUGGESTIONS_OFF));
    assert!(label_shown(&root, "Cars"), "still on the tag");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn turning_suggestions_off_over_a_tag_closes_its_suggestions() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(8)));
    let all: Vec<ItemId> = library.items.iter().map(|item| item.id).collect();
    library.tags.create("Cars", None, &all[..3]).expect("Cars");
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Cars");
    header_button(&root, "Find suggestions")
        .expect("the tag's suggestions")
        .emit_clicked();
    run_for(Duration::from_millis(100));

    // Settings opens over the suggestions, which follow it.
    turn_off_in_settings(
        &window,
        Tab::Recognition,
        "Suggest photos and videos for tags",
    );
    assert!(header_button(&root, "Find suggestions").is_none());
    assert!(header_button(&root, "Suggestions are off").is_some());
    assert!(label_shown(&root, "Cars"), "back on the tag");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_says_that_people_is_off_instead_of_offering_faces() {
    const PEOPLE_OFF: &str = "People is off. Turn it on in Settings to see the faces in a photo.";
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let notice = || {
        descendants::<gtk::Button>(&root)
            .into_iter()
            .find(|button| button.tooltip_text().as_deref() == Some(PEOPLE_OFF))
            .expect("the notice")
    };
    let faces = || {
        descendants::<gtk::ToggleButton>(&root)
            .into_iter()
            .find(|button| button.tooltip_text().as_deref() == Some("Faces in this photo"))
            .expect("the faces toggle")
    };

    open_first_photo(&root);
    assert!(faces().is_visible() && !notice().is_visible());
    press_escape(&window);
    turn_off_in_settings(&window, Tab::Recognition, "Recognise people");
    open_first_photo(&root);
    assert!(!faces().is_visible() && notice().is_visible());
    notice().emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, PEOPLE_OFF));
    assert!(viewer_shown(&root));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn turning_people_off_in_settings_leaves_a_way_back() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    open_people(&root);
    let settings = open_settings(&window, Tab::Recognition);
    let switch = descendants::<gtk::Switch>(&settings)
        .into_iter()
        .find(|switch| {
            switch.is_drawable()
                && switch
                    .parent()
                    .is_some_and(|row| label_shown(&row, "Recognise people"))
        })
        .expect("People's switch");
    switch.set_active(false);
    run_for(Duration::from_millis(100));
    assert!(
        label_shown(&settings, "Recognise people"),
        "still in Settings"
    );
    // People left the window under Settings: Photos shows there.
    assert!(shown_timeline(&root).is_drawable(), "back to Photos");

    press_escape_in_settings(&settings);
    assert!(settings_shown(&window).is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn settings_keep_one_width_whichever_tab_shows() {
    let items = generate_items(20, 7);
    let (window, _) = people_window_of(Rc::new(FakePeople::new(&items)), Some(1800));
    // Its texts wrap within the window rather than widening it (#76), on
    // every tab; About tells the version and the place names' credit.
    let mut widths = Vec::new();
    for tab in [
        Tab::Library,
        Tab::Browsing,
        Tab::Export,
        Tab::HeavyFiles,
        Tab::Recognition,
        Tab::About,
    ] {
        let settings = open_settings(&window, tab);
        widths.push(settings.width());
    }
    assert!(widths.iter().all(|width| *width == widths[0]), "{widths:?}");
    assert!(widths[0] < 800, "{widths:?}");
    let settings = settings_shown(&window)
        .expect("shown")
        .upcast::<gtk::Widget>();
    assert!(label_shown(
        &settings,
        &format!("Version {}", env!("CARGO_PKG_VERSION"))
    ));
    assert!(
        descendants::<gtk::Label>(&settings)
            .iter()
            .any(|label| label.is_drawable() && label.label().contains("GeoNames"))
    );
    // The main menu's About opens the window on it.
    press_escape_in_settings(&settings);
    WidgetExt::activate_action(&window, "win.about", None).expect("about");
    run_for(Duration::from_millis(100));
    let settings = settings_shown(&window)
        .expect("shown")
        .upcast::<gtk::Widget>();
    assert!(label_shown(
        &settings,
        &format!("Version {}", env!("CARGO_PKG_VERSION"))
    ));
    press_escape_in_settings(&settings);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_inspector_never_shows_the_previous_photos_facts() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    view.emit_by_name::<()>("item-activated", &[&photos[0]]);
    run_for(Duration::from_millis(100));
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Information"))
        .expect("the info toggle")
        .set_active(true);
    run_for(Duration::from_millis(100));
    let dates = || {
        descendants::<gtk::Label>(&root)
            .into_iter()
            .filter(|label| label.has_css_class("card-date") && label.is_drawable())
            .map(|label| label.label().to_string())
            .collect::<Vec<_>>()
    };
    let first = details_for(&view.items()[photos[0] as usize]);
    assert_eq!(
        dates(),
        [crate::format::long_date(first.captured_at.civil())]
    );

    // The next photo's facts are slow to come: nothing meanwhile.
    let (release, hold) = async_channel::bounded(1);
    library.details_delay.set(Some(hold));
    view.emit_by_name::<()>("item-activated", &[&photos[1]]);
    run_for(Duration::from_millis(100));
    assert!(dates().is_empty());
    release.send_blocking(()).expect("release");
    run_for(Duration::from_millis(100));
    let second = details_for(&view.items()[photos[1] as usize]);
    assert_eq!(
        dates(),
        [crate::format::long_date(second.captured_at.civil())]
    );
    window.close();
    run_for(Duration::from_millis(50));
}

/// The centre of the tile of the item at `index`, in `view`.
fn tile_centre(view: &TimelineView, index: usize) -> (f32, f32) {
    let id = view.items()[index].id;
    let tile = descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .find(|tile| tile.is_child_visible() && tile.id() == Some(id))
        .expect("the item's tile");
    let centre = tile.compute_bounds(view).expect("tile bounds").center();
    (centre.x(), centre.y())
}

/// A press of the primary button on the item at `index`, with `modifiers`.
fn click(view: &TimelineView, index: usize, modifiers: gdk::ModifierType) {
    let (x, y) = tile_centre(view, index);
    view.select_at(x, y, modifiers);
    run_for(Duration::from_millis(20));
}

/// The indices of the selected items of `view`.
fn selected(view: &TimelineView) -> Vec<usize> {
    view.items()
        .iter()
        .enumerate()
        .filter(|(_, item)| view.is_selected(item.id))
        .map(|(index, _)| index)
        .collect()
}

/// The indices of the items whose tiles show them selected.
fn tiles_shown_selected(view: &TimelineView) -> Vec<usize> {
    let items = view.items();
    let mut shown: Vec<usize> = descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .filter(|tile| tile.is_child_visible() && tile.is_selected())
        .filter_map(|tile| items.iter().position(|item| Some(item.id) == tile.id()))
        .collect();
    shown.sort_unstable();
    shown
}

/// The controller of `view` of type `T` that `matches`.
fn controller<T: IsA<gtk::EventController> + IsA<glib::Object>>(
    view: &TimelineView,
    matches: impl Fn(&T) -> bool,
) -> T {
    view.observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<T>().ok())
        .find(matches)
        .expect("the controller")
}

/// Runs the window's shortcut for `trigger`, as the key would: whether it
/// was taken.
fn press_shortcut(window: &gtk::ApplicationWindow, trigger: &str) -> bool {
    let controllers = window.observe_controllers();
    let action = (0..controllers.n_items())
        .filter_map(|position| {
            controllers
                .item(position)
                .and_downcast::<gtk::ShortcutController>()
        })
        .flat_map(|controller| {
            (0..controller.n_items())
                .filter_map(|position| controller.item(position).and_downcast::<gtk::Shortcut>())
                .collect::<Vec<_>>()
        })
        .find(|shortcut| {
            shortcut
                .trigger()
                .is_some_and(|shortcut| shortcut.to_str() == trigger)
        })
        .and_then(|shortcut| shortcut.action())
        .expect("the window's shortcut");
    let taken = action.activate(gtk::ShortcutActionFlags::empty(), window, None);
    run_for(Duration::from_millis(50));
    taken
}

/// The shortcuts of `widget`'s own controllers, not GTK's.
fn own_shortcuts(widget: &gtk::Widget) -> Vec<gtk::Shortcut> {
    widget
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
        .filter(|controller| {
            !controller
                .name()
                .is_some_and(|name| name.starts_with("gtk-"))
        })
        .flat_map(|controller| {
            (0..controller.n_items())
                .filter_map(|position| controller.item(position).and_downcast::<gtk::Shortcut>())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Runs `widget`'s own shortcut for `trigger`: whether it was taken.
fn press_own_shortcut(widget: &gtk::Widget, trigger: &str) -> bool {
    own_shortcuts(widget)
        .into_iter()
        .find(|shortcut| {
            shortcut
                .trigger()
                .is_some_and(|shortcut| shortcut.to_str() == trigger)
        })
        .and_then(|shortcut| shortcut.action())
        .expect("the widget's shortcut")
        .activate(gtk::ShortcutActionFlags::empty(), widget, None)
}

const CTRL: gdk::ModifierType = gdk::ModifierType::CONTROL_MASK;
const SHIFT: gdk::ModifierType = gdk::ModifierType::SHIFT_MASK;
const NONE: gdk::ModifierType = gdk::ModifierType::empty();

#[gtk::test]
fn shift_with_the_keys_that_move_extends_the_selection_from_its_anchor() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(400, 7))));
    let view = shown_timeline(&root);
    let widget = view.clone().upcast::<gtk::Widget>();
    let extend = |key: &str| press_own_shortcut(&widget, key);
    let range = |range: std::ops::RangeInclusive<usize>| range.collect::<Vec<_>>();
    // No picture to step from: the key is not the view's.
    assert!(!extend("<Shift>Right"));
    assert!(selected(&view).is_empty());

    click(&view, 4, NONE);
    assert!(extend("<Shift>Right"));
    assert!(extend("<Shift>Right"));
    assert_eq!(selected(&view), range(4..=6));
    // Back towards the anchor shrinks it, and past it grows the other way.
    assert!(extend("<Shift>Left"));
    assert_eq!(selected(&view), range(4..=5));
    for _ in 0..3 {
        assert!(extend("<Shift>Left"));
    }
    assert_eq!(selected(&view), range(2..=4));
    assert_eq!(tiles_shown_selected(&view), selected(&view));
    // A row down, from where the last step landed, and up again: to the
    // nearest picture of that row, which a mosaic's uneven rows decide.
    assert!(extend("<Shift>Down"));
    let below = selected(&view);
    assert!(below.contains(&4) && !below.contains(&2));
    assert!(extend("<Shift>Up"));
    assert_ne!(selected(&view), below);
    assert!(selected(&view).contains(&4));

    // The ends, and the last picture comes into view.
    let adjustment = view.vadjustment().expect("the view scrolls");
    assert_eq!(adjustment.value(), 0.0);
    assert!(extend("<Shift>End"));
    assert_eq!(selected(&view), range(4..=399));
    run_for(Duration::from_millis(50));
    assert!(adjustment.value() > 0.0);
    assert!(tiles_shown_selected(&view).contains(&399));
    // A page up shrinks it by more than a row, and shows where it ends.
    let bottom = adjustment.value();
    assert!(extend("<Shift>Page_Up"));
    let page = selected(&view);
    assert!(page.len() < 390 && page.len() > 1);
    assert!(extend("<Shift>Up"));
    assert!(selected(&view).len() < page.len());
    run_for(Duration::from_millis(50));
    assert!(adjustment.value() < bottom);
    assert!(extend("<Shift>Page_Down"));
    assert!(selected(&view).len() > page.len());
    assert!(extend("<Shift>Home"));
    assert_eq!(selected(&view), range(0..=4));
    run_for(Duration::from_millis(50));
    assert_eq!(adjustment.value(), 0.0);
    // A click moves the anchor, and the keys go on from there.
    click(&view, 9, NONE);
    assert!(extend("<Shift>Left"));
    assert_eq!(selected(&view), range(8..=9));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn clicks_select_one_toggle_with_ctrl_and_extend_with_shift() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let view = shown_timeline(&root);
    // A real click, through the view's gesture.
    let gesture = controller::<gtk::GestureClick>(&view, |gesture| gesture.button() == 1);
    let (x, y) = tile_centre(&view, 2);
    gesture.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(20));
    assert_eq!(selected(&view), [2]);
    click(&view, 4, NONE);
    assert_eq!(selected(&view), [4]);
    // Clicking the only selected picture again deselects it.
    click(&view, 4, NONE);
    assert!(selected(&view).is_empty());
    click(&view, 4, NONE);
    assert_eq!(selected(&view), [4]);
    click(&view, 1, CTRL);
    click(&view, 6, CTRL);
    assert_eq!(selected(&view), [1, 4, 6]);
    click(&view, 4, CTRL);
    assert_eq!(selected(&view), [1, 6]);
    // Shift: from the anchor, the last item clicked with or without Ctrl,
    // which stays for the next Shift+click.
    click(&view, 7, SHIFT);
    assert_eq!(selected(&view), [4, 5, 6, 7]);
    click(&view, 2, SHIFT);
    assert_eq!(selected(&view), [2, 3, 4]);
    click(&view, 9, CTRL);
    click(&view, 11, CTRL | SHIFT);
    assert_eq!(selected(&view), [2, 3, 4, 9, 10, 11]);
    assert_eq!(tiles_shown_selected(&view), selected(&view));

    // A double click opens, without changing the selection: its first
    // press selects, the second undoes that.
    let (x, y) = tile_centre(&view, 0);
    gesture.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    assert_eq!(selected(&view), [0]);
    gesture.emit_by_name::<()>("pressed", &[&2i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    press_escape(&window);
    assert!(!viewer_shown(&root));
    assert_eq!(selected(&view), [2, 3, 4, 9, 10, 11]);

    // Double-clicking the only selected picture opens it and leaves it
    // selected: the first click deselects (on release: a press on a
    // selected picture may start a drag), the second press restores.
    click(&view, 5, NONE);
    let (x, y) = tile_centre(&view, 5);
    gesture.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    assert_eq!(selected(&view), [5]);
    gesture.emit_by_name::<()>("released", &[&1i32, &f64::from(x), &f64::from(y)]);
    assert!(selected(&view).is_empty());
    gesture.emit_by_name::<()>("pressed", &[&2i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    press_escape(&window);
    assert_eq!(selected(&view), [5]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_months_header_selects_the_month_and_ctrl_adds_it() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let view = shown_timeline(&root);
    let headers: Vec<gtk::Widget> = descendants::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .filter(|row| row.has_css_class("section-header") && row.is_child_visible())
        .map(|row| row.upcast())
        .collect();
    let month_of = |index: usize| {
        let date = view.items()[index].captured_at.civil();
        (date.year, date.month)
    };
    let press_header = |header: &gtk::Widget, modifiers| {
        let centre = header.compute_bounds(&view).expect("bounds").center();
        view.select_at(centre.x(), centre.y(), modifiers);
        run_for(Duration::from_millis(20));
    };
    assert!(headers.len() >= 2, "two months in view");
    let mut months: Vec<Vec<usize>> = Vec::new();
    for header in &headers[..2] {
        click(&view, 0, NONE);
        press_header(header, NONE);
        let month = selected(&view);
        // One whole month: every item of it and nothing else.
        let (year, number) = month_of(month[0]);
        let expected: Vec<usize> = (0..view.items().len())
            .filter(|&index| month_of(index) == (year, number))
            .collect();
        assert_eq!(month, expected);
        months.push(month);
    }
    press_header(&headers[0], CTRL);
    let mut both = [months[0].clone(), months[1].clone()].concat();
    both.sort_unstable();
    assert_eq!(selected(&view), both);
    // The keyboard goes on from the month's end, not from the picture
    // clicked before it.
    let (header, month) = headers
        .iter()
        .zip(&months)
        .find(|(_, month)| month.len() > 1)
        .expect("a month of several pictures");
    click(&view, month[0], NONE);
    press_header(header, NONE);
    assert!(press_own_shortcut(view.upcast_ref(), "<Shift>Left"));
    assert_eq!(selected(&view), month[..month.len() - 1]);
    assert!(press_own_shortcut(view.upcast_ref(), "<Shift>Right"));
    assert_eq!(selected(&view), *month);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_rubber_band_selects_what_it_covers_and_scrolls_at_the_edge() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(400, 7))));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    let (x0, y0) = tile_centre(&view, 1);
    let (x1, y1) = tile_centre(&view, 2);
    assert_eq!(y0, y1, "items 1 and 2 share a row");
    // Without Ctrl, a band replaces the selection.
    view.begin_band((x0, y0), false);
    view.drag_band((x1, y1));
    run_for(Duration::from_millis(30));
    let band = descendants::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .find(|widget| widget.has_css_class("rubberband"))
        .expect("the rubber band");
    assert!(band.is_child_visible());
    assert_eq!(selected(&view), [1, 2]);
    view.end_band();
    run_for(Duration::from_millis(30));
    assert!(!band.is_child_visible());
    assert_eq!(selected(&view), [1, 2]);

    // With Ctrl it adds; near the bottom edge it scrolls, and covers what
    // scrolls in: from the left edge across, every row.
    let adjustment = view.vadjustment().expect("the view scrolls");
    view.begin_band((5.0, y0), true);
    let right = view.width() as f32 - 10.0;
    view.drag_band((right, view.height() as f32 - 5.0));
    run_for(Duration::from_millis(400));
    assert!(
        adjustment.value() > 100.0,
        "scrolled to {}",
        adjustment.value()
    );
    let covered = selected(&view).len();
    run_for(Duration::from_millis(200));
    assert!(
        selected(&view).len() > covered,
        "more covered as it scrolls"
    );
    // Back from the edge, it stops.
    view.drag_band((right, view.height() as f32 / 2.0));
    run_for(Duration::from_millis(50));
    let stopped = adjustment.value();
    run_for(Duration::from_millis(100));
    assert_eq!(adjustment.value(), stopped);
    view.end_band();
    assert!(selected(&view).contains(&1));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_a_selects_all_and_esc_clears_the_selection_before_going_back() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let view = shown_timeline(&root);
    // Before the focused widget: the sidebar's list would take Ctrl+A.
    let controllers = window.observe_controllers();
    let select_all = (0..controllers.n_items())
        .filter_map(|position| {
            controllers
                .item(position)
                .and_downcast::<gtk::ShortcutController>()
        })
        .find(|controller| {
            (0..controller.n_items())
                .filter_map(|position| controller.item(position).and_downcast::<gtk::Shortcut>())
                .filter_map(|shortcut| shortcut.trigger())
                .any(|trigger| trigger.to_str() == "<Control>a")
        })
        .expect("the Ctrl+A shortcut");
    assert_eq!(
        select_all.propagation_phase(),
        gtk::PropagationPhase::Capture
    );
    assert!(press_shortcut(&window, "<Control>a"));
    assert_eq!(selected(&view).len(), view.items().len());
    press_escape(&window);
    assert!(selected(&view).is_empty());
    assert!(view.is_drawable(), "still on Photos");

    // A person's photos: Esc clears, then goes back to everyone.
    open_people(&root);
    assert!(!press_shortcut(&window, "<Control>a"), "nothing to select");
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    let photos = shown_timeline(&root);
    assert_ne!(photos, view);
    click(&photos, 0, NONE);
    press_escape(&window);
    assert!(selected(&photos).is_empty());
    assert_eq!(header_title(&root), "Ada", "still on Ada's page");
    press_escape(&window);
    assert_eq!(header_title(&root), "People", "back to everyone");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_card_shows_only_over_a_selected_picture() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    // Wide enough that the selection's actions do not widen the window,
    // which would move the pictures from under the pointer.
    window.set_default_size(1100, 700);
    run_for(Duration::from_millis(200));
    let view = shown_timeline(&root);
    let card = descendants::<gtk::Popover>(view.upcast_ref())
        .into_iter()
        .find(|popover| popover.has_css_class("hover-card-popover"))
        .expect("the hover card");
    let motion = controller::<gtk::EventControllerMotion>(&view, |_| true);
    let (x, y) = tile_centre(&view, 3);
    motion.emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(500));
    assert!(!card.is_visible(), "not over an unselected picture");

    // Selected under the pointer: the card comes after its delay.
    click(&view, 3, NONE);
    assert!(!card.is_visible());
    run_for(Duration::from_millis(500));
    assert!(card.is_visible());
    // Deselected: it goes.
    click(&view, 3, CTRL);
    assert!(!card.is_visible());
    window.close();
    run_for(Duration::from_millis(50));
}

/// Whether a label under `root` names a place of the demo's.
fn place_named(root: &gtk::Widget) -> bool {
    descendants::<gtk::Label>(root)
        .iter()
        .any(|label| label.is_drawable() && label.label().contains("Demoland"))
}

#[gtk::test]
fn the_card_and_the_inspector_name_the_place_when_there_is_one() {
    use crate::world_map::{ASPECT, WorldMap, map_point};

    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    // As wide as the selection's actions need: see above.
    window.set_default_size(1100, 700);
    run_for(Duration::from_millis(200));
    let view = shown_timeline(&root);
    let items = view.items();
    let with_place = |wanted: bool| {
        photos(&view)
            .into_iter()
            .find(|&index| details_for(&items[index as usize]).place_name.is_some() == wanted)
            .expect("such a photo")
    };
    let (placed, unplaced) = (with_place(true), with_place(false));
    let details = details_for(&items[placed as usize]);
    let position = details.position.expect("a position");
    // The place's name, over its coordinates.
    let expected = format!(
        "{}\n{}",
        details.place_name.expect("a name"),
        crate::format::coordinates(position)
    );
    // The map of the world under `root`, when it shows, with its dot
    // where the place is on a map of that width.
    let map_shown = |root: &gtk::Widget| {
        let map = descendants::<WorldMap>(root)
            .into_iter()
            .find(|map| map.is_drawable())?;
        let (x, y) = map_point(position.latitude, position.longitude);
        let (dot_x, dot_y) = map.dot_centre().expect("the dot");
        let width = map.width() as f32;
        assert!(width > 200.0, "the map takes the card's width: {width}");
        assert_eq!(map.height(), (f64::from(width) / ASPECT).ceil() as i32);
        assert!((dot_x - x * width).abs() < 0.01, "{dot_x} for {x}");
        assert!((dot_y - y * width).abs() < 0.01, "{dot_y} for {y}");
        Some(())
    };

    // The hover card.
    let card = descendants::<gtk::Popover>(view.upcast_ref())
        .into_iter()
        .find(|popover| popover.has_css_class("hover-card-popover"))
        .expect("the hover card");
    let motion = controller::<gtk::EventControllerMotion>(&view, |_| true);
    let hover = |index: u32| {
        let (x, y) = tile_centre(&view, index as usize);
        click(&view, index as usize, NONE);
        motion.emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
        run_for(Duration::from_millis(500));
        assert!(card.is_visible());
    };
    hover(placed);
    assert!(label_shown(card.upcast_ref(), &expected));
    assert!(map_shown(card.upcast_ref()).is_some());
    hover(unplaced);
    assert!(!place_named(card.upcast_ref()));
    assert!(map_shown(card.upcast_ref()).is_none());

    // The viewer's inspector.
    view.emit_by_name::<()>("item-activated", &[&placed]);
    run_for(Duration::from_millis(100));
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Information"))
        .expect("the info toggle")
        .set_active(true);
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, &expected));
    assert!(map_shown(&root).is_some());
    view.emit_by_name::<()>("item-activated", &[&unplaced]);
    run_for(Duration::from_millis(100));
    assert!(!place_named(&root));
    assert!(map_shown(&root).is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_closer_map_has_the_place_in_its_middle_in_the_card_and_the_inspector() {
    use crate::world_map::{WorldMap, map_point};

    // A closer view was chosen before.
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    library.place_map.set(PlaceMap::Across2000);
    let (window, root) = small_window(library.clone());
    window.set_default_size(1100, 700);
    run_for(Duration::from_millis(200));
    let view = shown_timeline(&root);
    let items = view.items();
    let (placed, position) = photos(&view)
        .into_iter()
        .find_map(|index| Some((index, details_for(&items[index as usize]).position?)))
        .expect("a photo with a position");
    // Where the map under `root` has its dot, as fractions of its width
    // and height.
    let dot = |root: &gtk::Widget| {
        let map = descendants::<WorldMap>(root)
            .into_iter()
            .find(|map| map.is_drawable())
            .expect("the map");
        let (x, y) = map.dot_centre().expect("the dot");
        (x / map.width() as f32, y / map.height() as f32)
    };
    let in_the_middle = |(x, y): (f32, f32)| (x - 0.5).abs() < 1e-4 && (y - 0.5).abs() < 1e-4;

    // The hover card.
    let card = descendants::<gtk::Popover>(view.upcast_ref())
        .into_iter()
        .find(|popover| popover.has_css_class("hover-card-popover"))
        .expect("the hover card");
    let motion = controller::<gtk::EventControllerMotion>(&view, |_| true);
    let (x, y) = tile_centre(&view, placed as usize);
    click(&view, placed as usize, NONE);
    motion.emit_by_name::<()>("motion", &[&f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(500));
    assert!(card.is_visible());
    assert!(in_the_middle(dot(card.upcast_ref())));

    // The viewer's inspector.
    view.emit_by_name::<()>("item-activated", &[&placed]);
    run_for(Duration::from_millis(100));
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Information"))
        .expect("the info toggle")
        .set_active(true);
    run_for(Duration::from_millis(100));
    assert!(in_the_middle(dot(&root)));

    // Settings says so, and the inspector follows another choice at once:
    // the world, with the dot where the place is in it.
    let choices = place_map_choices(&open_settings(&window, Tab::Browsing));
    assert_eq!(choices.selected(), 2);
    choices.set_selected(0);
    run_for(Duration::from_millis(100));
    assert_eq!(library.place_map.get(), PlaceMap::World);
    let (x, y) = dot(&root);
    let (world_x, world_y) = map_point(position.latitude, position.longitude);
    assert!(!in_the_middle((x, y)));
    assert!((x - world_x).abs() < 1e-3, "{x} for {world_x}");
    // The map is as high as the world, to a pixel.
    assert!((y - world_y * crate::world_map::ASPECT as f32).abs() < 0.01);
    choices.set_selected(1);
    run_for(Duration::from_millis(100));
    assert_eq!(library.place_map.get(), PlaceMap::Across3000);
    assert!(in_the_middle(dot(&root)));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_header_counts_the_selection_and_offers_its_actions() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let view = shown_timeline(&root);
    let actions = header_actions(&root);
    let shown = |text: &str| label_shown(actions.upcast_ref(), text);
    let faces = || {
        descendants::<gtk::Button>(actions.upcast_ref())
            .into_iter()
            .find(|button| {
                button.is_drawable()
                    && button.tooltip_text().as_deref() == Some("Faces in this photo")
            })
    };
    assert!(
        header_button(&root, "Change date…").is_none(),
        "nothing selected"
    );

    let photo = photos(&view)[0] as usize;
    click(&view, photo, NONE);
    assert!(shown("1 selected"));
    // A double click opens it: the header has no Open.
    assert!(header_button(&root, "Open").is_none());
    let icon = faces().expect("the faces icon");
    assert_eq!(icon.icon_name().as_deref(), Some("auth-face-symbolic"));
    let next = (0..20).find(|&index| index != photo).expect("another");
    click(&view, next, CTRL);
    assert!(shown("2 selected"));
    assert!(faces().is_none(), "faces are for one photo");
    assert!(header_button(&root, "Change date…").is_some());
    assert!(header_button(&root, "Change date and time…").is_none());
    assert!(header_button(&root, "Add to album…").is_none(), "under Add");
    assert!(header_button(&root, "Add tag…").is_none(), "under Add");
    assert!(header_button(&root, "Add").is_some());

    // The clear button empties it; the view's options stay at the right.
    descendants::<gtk::Button>(actions.upcast_ref())
        .into_iter()
        .find(|button| {
            button.is_drawable() && button.tooltip_text().as_deref() == Some("Select none")
        })
        .expect("the clear button")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(selected(&view).is_empty());
    assert!(!shown("2 selected") && !shown("0 selected"));
    assert!(label_shown(view_controls(&root).upcast_ref(), "Mosaic"));
    window.close();
    run_for(Duration::from_millis(50));
}

/// The labels of the context menu's entries shown.
fn menu_entries(root: &gtk::Widget) -> Vec<String> {
    let menu = descendants::<gtk::PopoverMenu>(root)
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("the context menu");
    let entries = descendants::<gtk::Label>(menu.upcast_ref())
        .into_iter()
        .filter(|label| label.is_drawable() && !label.label().is_empty())
        .map(|label| label.label().to_string())
        .collect::<Vec<_>>();
    menu.popdown();
    run_for(Duration::from_millis(50));
    let mut entries = entries;
    entries.sort();
    entries
}

#[gtk::test]
fn the_context_menu_keeps_or_replaces_the_selection_and_lists_its_actions() {
    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let view = shown_timeline(&root);
    let secondary =
        controller::<gtk::GestureClick>(&view, |gesture| gesture.button() == gdk::BUTTON_SECONDARY);
    let right_click = |index: usize| {
        let (x, y) = tile_centre(&view, index);
        secondary.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
        run_for(Duration::from_millis(100));
    };
    let photos = photos(&view);
    let (first, second, third) = (photos[0] as usize, photos[1] as usize, photos[2] as usize);
    click(&view, first, NONE);
    click(&view, second, CTRL);

    // On a selected picture, the selection stays.
    right_click(second);
    assert_eq!(selected(&view), [first, second]);
    assert_eq!(
        menu_entries(&root),
        [
            "Add tag…",
            "Add to album…",
            "Add to favourites",
            "Change date…",
            "Copy",
            "Ctrl+A",
            "Ctrl+C",
            "Ctrl+D",
            "Ctrl+P",
            "Ctrl+T",
            "Delete",
            "Export to a folder…",
            "F5",
            "Hide",
            "Move to Trash",
            "Print…",
            "Rebuild thumbnails",
            "Select all",
            "Select none",
            "Send by email…",
            "Set place…",
            "Shift+Ctrl+A",
            "Shift+Ctrl+D",
            "Shift+Ctrl+E",
            "Shift+Ctrl+P",
            "Slideshow"
        ]
    );

    // On another, only it is selected.
    right_click(third);
    assert_eq!(selected(&view), [third]);
    assert_eq!(
        menu_entries(&root),
        [
            "Add tag…",
            "Add to album…",
            "Add to favourites",
            "Change date…",
            "Copy",
            "Ctrl+A",
            "Ctrl+C",
            "Ctrl+D",
            "Ctrl+P",
            "Ctrl+T",
            "Delete",
            "Export to a folder…",
            "F5",
            "Hide",
            "Move to Trash",
            "Open",
            "Open with…",
            "Print…",
            "Rebuild thumbnails",
            "Replace with…",
            "Select all",
            "Select none",
            "Send by email…",
            "Set as wallpaper…",
            "Set place…",
            "Shift+Ctrl+A",
            "Shift+Ctrl+D",
            "Shift+Ctrl+E",
            "Shift+Ctrl+P",
            "Show in folder",
            "Slideshow"
        ]
    );

    // The menu key opens it on the picture last clicked.
    assert!(press_own_shortcut(view.upcast_ref(), "Menu|<Shift>F10"));
    run_for(Duration::from_millis(100));
    let entries = menu_entries(&root);
    assert!(entries.contains(&"Open with…".to_owned()));
    // A photo's faces are the header's.
    assert!(!entries.contains(&"Faces in this photo…".to_owned()));

    // Its entries act on the selection.
    WidgetExt::activate_action(&window, "selection.faces", None).expect("faces");
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, FACES_HINT));
    assert_eq!(selected(&view), [third], "opening keeps the selection");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_selection_survives_relayouts_and_reloads() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(library);
    let view = shown_timeline(&root);
    click(&view, 1, NONE);
    click(&view, 3, CTRL);
    click(&view, 5, CTRL);
    let ids: Vec<ItemId> = [1, 3, 5].iter().map(|&index| items[index].id).collect();
    let still_selected =
        |view: &TimelineView| ids.iter().filter(|id| view.is_selected(**id)).count();
    for style in [TileStyle::Square, TileStyle::Whole, TileStyle::Mosaic] {
        view.set_style(style);
        view.set_tile_size(220.0);
        run_for(Duration::from_millis(60));
        assert_eq!(still_selected(&view), 3, "{style:?}");
        assert_eq!(tiles_shown_selected(&view), [1, 3, 5], "{style:?}");
    }
    // Narrower, without the sidebar.
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Sidebar"))
        .expect("the sidebar toggle")
        .set_active(false);
    run_for(Duration::from_millis(100));
    assert_eq!(still_selected(&view), 3);
    assert_eq!(tiles_shown_selected(&view), [1, 3, 5]);

    // Read again: two newer items first, and item 3 is gone.
    let mut newer = generate_items(2, 8);
    for item in &mut newer {
        item.id = ItemId(item.id.0 + 1000);
    }
    let reloaded: Vec<TimelineItem> = newer
        .into_iter()
        .chain(
            items
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != 3)
                .map(|(_, item)| item.clone()),
        )
        .collect();
    view.set_items(reloaded);
    run_for(Duration::from_millis(100));
    assert_eq!(selected(&view), [3, 6]);
    assert_eq!(view.selection_count(), 2);
    assert_eq!(tiles_shown_selected(&view), [3, 6]);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The text of the shown label that starts with `start`.
fn label_starting(root: &gtk::Widget, start: &str) -> Option<String> {
    descendants::<gtk::Label>(root)
        .into_iter()
        .map(|label| (label.label().to_string(), label.is_drawable()))
        .find(|(text, drawable)| *drawable && text.starts_with(start))
        .map(|(text, _)| text)
}

fn header_title(root: &gtk::Widget) -> String {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.has_css_class("header-title"))
        .expect("the header's title")
        .label()
        .to_string()
}

#[gtk::test]
fn an_empty_library_offers_shotwells_and_imports_it_untouched() {
    let (open_gate, gate) = async_channel::bounded(1);
    let mut library = SmallLibrary::new(Vec::new());
    library.shotwell = Some(ShotwellLibrary {
        photos: 40,
        videos: 2,
        events: 3,
        tags: 5,
        folder: Some("/home/user/Pictures".to_owned()),
    });
    library.shotwell_items = generate_items(42, 3);
    library.import_gate = Some(gate);
    let (window, root) = small_window(Rc::new(library));

    // The import opens by itself, says what Shotwell holds, and that
    // neither it nor the files are touched.
    assert_eq!(header_title(&root), "Import from Shotwell");
    assert!(label_shown(
        &root,
        "40 photos and 2 videos, in 3 events, with 5 tags."
    ));
    assert!(label_shown(&root, "From /home/user/Pictures"));
    assert!(label_shown(&root, "Don't touch my files"));
    let import = header_button(&root, "Import").expect("Import, centred in the header");
    assert!(header_button(&root, "Show Photos").is_none());

    // While it runs, its progress shows and it cannot start again.
    import.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(pill_says(
        &root,
        "Checking that Shotwell's library is unchanged…"
    ));
    assert!(pill_button(&root, "Cancel").is_none());
    assert!(!import.is_sensitive());

    // Done: what it did, that Shotwell's library is unchanged, and the
    // timeline filled in.
    open_gate.send_blocking(()).expect("let the import finish");
    run_for(Duration::from_millis(200));
    let report = label_starting(&root, "Imported 42 photos and videos").expect("the report");
    assert!(
        report.contains("Shotwell's library is unchanged: same size, date and checksum"),
        "{report}"
    );
    assert!(!pill_says(
        &root,
        "Checking that Shotwell's library is unchanged…"
    ));
    assert!(header_button(&root, "Import").is_none());
    header_button(&root, "Show Photos")
        .expect("Show Photos")
        .emit_clicked();
    run_for(Duration::from_millis(200));
    assert_eq!(header_title(&root), "Photos");
    assert_eq!(shown_timeline(&root).item_count(), 42);
    window.close();
}

#[gtk::test]
fn the_menu_opens_the_import_which_esc_leaves() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(10, 1))));
    // A library with pictures stays on Photos.
    assert_eq!(header_title(&root), "Photos");

    WidgetExt::activate_action(&window, "win.import-shotwell", None)
        .expect("the menu's Import from Shotwell");
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "Import from Shotwell");
    assert!(label_shown(&root, "No Shotwell library found."));
    assert!(label_shown(
        &root,
        "Glister looks for it at /home/user/.local/share/shotwell/data/photo.db"
    ));
    assert!(header_button(&root, "Import").is_none());

    press_escape(&window);
    assert_eq!(header_title(&root), "Photos");
    window.close();
}

/// The labels of the main menu's entries, section after section.
fn main_menu(root: &gtk::Widget) -> Vec<String> {
    let menu = descendants::<gtk::MenuButton>(root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Main menu"))
        .and_then(|button| button.menu_model())
        .expect("the main menu");
    (0..menu.n_items())
        .filter_map(|section| menu.item_link(section, gtk::gio::MENU_LINK_SECTION))
        .flat_map(|section| {
            (0..section.n_items())
                .filter_map(|index| {
                    section
                        .item_attribute_value(index, "label", Some(glib::VariantTy::STRING))
                        .and_then(|label| label.get::<String>())
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The notifications' pill, while it shows.
fn pill(root: &gtk::Widget) -> Option<gtk::Widget> {
    descendants::<gtk::Stack>(root)
        .into_iter()
        .find(|pill| pill.has_css_class("notification") && pill.is_drawable())
        .and_upcast()
}

/// Whether the notifications' pill says `text`.
fn pill_says(root: &gtk::Widget, text: &str) -> bool {
    pill(root).is_some_and(|pill| label_shown(&pill, text))
}

/// The pill's button labelled `text`, while it shows.
fn pill_button(root: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    pill(root).and_then(|pill| button_labelled(&pill, text))
}

#[gtk::test]
fn a_folder_is_read_then_imported_with_its_progress_cancel_and_report() {
    let (open_gate, gate) = async_channel::bounded(1);
    let mut library = SmallLibrary::new(generate_items(10, 1));
    library.folder_scan = FolderScan {
        files: (0..4)
            .map(|day| ScannedFile {
                kind: crate::source::MediaKind::Photo,
                modified: Some(LocalDateTime(1_700_000_000 + day * 86_400)),
                bytes: 2_000_000,
            })
            .collect(),
        in_library: 2,
        held: Vec::new(),
        repeated: 0,
        unsupported: 1,
        unreadable: 0,
        imported_before: 0,
    };
    library.folder_gate = Some(gate);
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(
        main_menu(&root),
        [
            "Show Geolocation",
            "Show Tags",
            "Import from Folder…",
            "Import from Shotwell…",
            "Keyboard Shortcuts",
            "Settings",
            "About Glister"
        ]
    );

    // The folder is read, then its new photos show and nothing else: the
    // title counts those it holds, the import button those it imports.
    WidgetExt::activate_action(
        &window,
        "win.import-from",
        Some(&"/media/user/CARD/DCIM".to_variant()),
    )
    .expect("the import of a given folder");
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "DCIM (6 photos and videos)");
    assert_eq!(
        *library.scanned.borrow(),
        [PathBuf::from("/media/user/CARD/DCIM")]
    );
    assert_eq!(shown_timeline(&root).items().len(), 4);
    assert!(!label_shown(
        &root,
        "2 already in the library.\n1 file Glister does not import."
    ));
    assert!(label_starting(&root, "/media/user/CARD/DCIM").is_none());
    assert!(
        descendants::<gtk::CheckButton>(&root)
            .iter()
            .all(|check| !check.is_drawable()),
        "no deletion from a folder"
    );
    assert!(pill(&root).is_none());

    // While it copies, its progress shows in the notifications, each
    // file the library holds turns green, and Cancel stops it after the
    // current file.
    let size = |bytes| crate::format::file_size(bytes);
    let import_all = format!("Import All (4 photos, {})", size(8_000_000));
    header_button(&root, &import_all)
        .expect("Import All, centred in the header")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let copying = format!(
        "Copying 2 of 4 · {} of {}",
        size(4_000_000),
        size(8_000_000)
    );
    assert!(pill_says(&root, &copying));
    assert!(header_button(&root, &import_all).is_none());
    assert_eq!(header_title(&root), "DCIM");
    let green = || -> Vec<u32> {
        let grid = shown_timeline(&root);
        let items = grid.items();
        let mut green: Vec<u32> = descendants::<crate::tile::Tile>(grid.upcast_ref())
            .iter()
            .filter(|tile| tile.is_drawable() && tile.has_css_class("imported"))
            .filter_map(|tile| items.iter().find(|item| Some(item.id) == tile.id()))
            .map(|item| item.id.0 as u32)
            .collect();
        green.sort_unstable();
        green
    };
    assert_eq!(green(), [0, 1]);
    // Left, the import goes on: the folder's row, under Recently
    // imported, leads back to it.
    let folder_row_shown = || {
        descendants::<gtk::ListBoxRow>(&root).iter().any(|row| {
            row.has_css_class("sidebar-row")
                && row.is_visible()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == "DCIM")
        })
    };
    assert!(folder_row_shown());
    choose_in_sidebar(&root, "Photos");
    assert_eq!(header_title(&root), "Photos");
    choose_in_sidebar(&root, "DCIM");
    assert_eq!(header_title(&root), "DCIM");
    assert!(pill_says(&root, &copying), "in every view");
    let cancel = pill_button(&root, "Cancel").expect("Cancel");
    cancel.emit_clicked();
    assert!(pill_says(&root, "Stopping…"));
    assert!(!cancel.is_sensitive());

    // Done: what it did, in the notifications until closed, as it left
    // files out, and the way to what it imported.
    open_gate.send_blocking(()).expect("let the import finish");
    run_for(Duration::from_millis(400));
    assert!(pill_says(
        &root,
        "2 photos and videos imported, 2 already in the library. Copied in 1.5 s.\n\
         1 could not be read: Input/output error (os error 5).\n\
         1 file Glister does not import, left out.\n\
         Cancelled: the other files were not copied."
    ));
    assert_eq!(green(), [0, 1]);
    assert!(
        !folder_row_shown(),
        "the folder's row goes once it is imported"
    );
    assert!(pill_button(&root, "Close").is_some());
    assert!(header_button(&root, "Show Imported").is_none());
    pill_button(&root, "Show Imported")
        .expect("Show Imported")
        .emit_clicked();
    assert!(pill(&root).is_none());
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "Recently imported");
    window.close();
}

#[gtk::test]
fn the_new_files_show_and_import_all_or_only_those_selected() {
    let mut library = SmallLibrary::new(generate_items(10, 1));
    library.folder_scan = FolderScan {
        files: (0..4)
            .map(|day| ScannedFile {
                kind: if day == 3 {
                    crate::source::MediaKind::Video {
                        duration: Duration::ZERO,
                    }
                } else {
                    crate::source::MediaKind::Photo
                },
                modified: Some(LocalDateTime(1_700_000_000 + day * 86_400)),
                bytes: 2_000_000,
            })
            .collect(),
        ..FolderScan::default()
    };
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let read = || {
        WidgetExt::activate_action(
            &window,
            "win.import-from",
            Some(&"/media/user/CARD/DCIM".to_variant()),
        )
        .expect("the import of a given folder");
        run_for(Duration::from_millis(100));
    };
    read();

    // Newest first, each numbered as the scan numbers it, none selected:
    // the button imports them all.
    let grid = shown_timeline(&root);
    let numbers =
        |grid: &TimelineView| -> Vec<u64> { grid.items().iter().map(|item| item.id.0).collect() };
    let first = numbers(&grid);
    let indices: Vec<u32> = first.iter().map(|id| *id as u32).collect();
    assert_eq!(indices, [3, 2, 1, 0]);
    assert!(selected(&grid).is_empty());
    let size = |bytes| crate::format::file_size(bytes);
    let import_all = format!("Import All (3 photos and 1 video, {})", size(8_000_000));
    assert!(header_button(&root, &import_all).is_some());

    // Two selected: the button imports those, and says so.
    click(&grid, 0, NONE);
    click(&grid, 2, CTRL);
    assert!(header_button(&root, &import_all).is_none());
    header_button(
        &root,
        &format!("Import Selected (1 photo and 1 video, {})", size(4_000_000)),
    )
    .expect("Import Selected")
    .emit_clicked();
    run_for(Duration::from_millis(100));
    let mut chosen = library.chosen.borrow()[0].clone();
    chosen.sort_unstable();
    assert_eq!(chosen, [1, 3]);

    // Read again, its tiles are its own: none takes a thumbnail kept of
    // the last scan's file of the same number. Ctrl+A selects them all,
    // and the button takes every one.
    read();
    let second = numbers(&shown_timeline(&root));
    assert!(second.iter().all(|id| !first.contains(id)));
    assert!(header_button(&root, &import_all).is_some());
    assert!(press_shortcut(&window, "<Control>a"));
    assert_eq!(selected(&shown_timeline(&root)).len(), 4);
    header_button(
        &root,
        &format!(
            "Import Selected (3 photos and 1 video, {})",
            size(8_000_000)
        ),
    )
    .expect("Import Selected")
    .emit_clicked();
    run_for(Duration::from_millis(100));
    let mut chosen = library.chosen.borrow()[1].clone();
    chosen.sort_unstable();
    assert_eq!(chosen, [0, 1, 2, 3]);
    window.close();
}

#[gtk::test]
fn a_library_without_a_folder_asks_for_one_before_importing() {
    let library = SmallLibrary::new(generate_items(10, 1));
    library.library_folder.replace(None);
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));

    WidgetExt::activate_action(
        &window,
        "win.import-from",
        Some(&"/media/user/CARD".to_variant()),
    )
    .expect("the import of a given folder");
    run_for(Duration::from_millis(100));
    let (dialog, cancel) = dialog_button("Choose a Library Folder", "Cancel");
    assert!(
        label_starting(
            dialog.upcast_ref(),
            "Glister copies the photos and videos you import into one folder, in \
         Year/Month/Day folders"
        )
        .is_some()
    );
    assert!(button_labelled(dialog.upcast_ref(), "Choose Folder…").is_some());

    // Cancelled, nothing is read and the library still has no folder.
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(!dialog.is_visible());
    assert_eq!(header_title(&root), "Photos");
    assert!(library.scanned.borrow().is_empty());
    assert!(library.library_folder.borrow().is_none());
    window.close();
}

#[gtk::test]
fn a_library_with_only_trashed_items_stays_on_photos() {
    let library = SmallLibrary::new(Vec::new());
    library
        .trash
        .change(&LibraryChange::MoveToTrash(vec![ItemId(1)]));
    let (window, root) = small_window(Rc::new(library));
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "Photos");
    window.close();
}

#[gtk::test]
fn an_empty_library_without_shotwells_says_where_it_looked() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(Vec::new())));
    assert_eq!(header_title(&root), "Import from Shotwell");
    assert!(label_shown(&root, "No Shotwell library found."));
    assert!(header_button(&root, "Import").is_none());
    press_escape(&window);
    assert_eq!(header_title(&root), "Photos");
    window.close();
}

/// The "Change date…" dialog shown over `parent`.
fn date_dialog(parent: &gtk::ApplicationWindow) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.is_visible()
                && window.title().as_deref() == Some("Change Date and Time")
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        })
}

/// The dialog's field with tooltip `name`.
fn date_field(dialog: &gtk::Widget, name: &str) -> gtk::SpinButton {
    descendants::<gtk::SpinButton>(dialog)
        .into_iter()
        .find(|spin| spin.tooltip_text().as_deref() == Some(name))
        .expect("the field")
}

/// Types `text` into `field`, as the keyboard would, without confirming.
fn type_into(field: &gtk::SpinButton, text: &str) {
    field.grab_focus();
    field.set_text(text);
    run_for(Duration::from_millis(20));
}

/// Enter in `field`, as its own shortcut takes it before the spin button.
fn press_enter_in(field: &gtk::SpinButton) {
    let enter = field
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
        .and_then(|controller| controller.item(0).and_downcast::<gtk::Shortcut>())
        .and_then(|shortcut| shortcut.action())
        .expect("the field's Enter");
    enter.activate(gtk::ShortcutActionFlags::empty(), field, None);
    run_for(Duration::from_millis(100));
}

fn click_button(root: &gtk::Widget, text: &str) {
    button_labelled(root, text)
        .expect("the button")
        .emit_clicked();
    run_for(Duration::from_millis(100));
}

#[gtk::test]
fn ctrl_shift_d_sets_the_year_of_a_selection_which_moves_and_stays_selected() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    // Nothing selected: nothing to change.
    assert!(!press_shortcut(&window, "<Shift><Control>d"));
    assert!(date_dialog(&window).is_none());
    // The three newest, at the top of the view.
    click(&view, 0, NONE);
    click(&view, 2, SHIFT);
    let ids: Vec<ItemId> = items[..3].iter().map(|item| item.id).collect();

    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    // It opens on the year, focused, showing the first item's date.
    let year = date_field(&dialog, "Year");
    let focus = dialog
        .downcast_ref::<gtk::Window>()
        .and_then(GtkWindowExt::focus)
        .expect("a focus");
    assert!(focus.is_ancestor(&year), "{focus:?}");
    let reference = items[0].captured_at.civil();
    assert_eq!(year.value() as i32, reference.year);
    assert!(!date_field(&dialog, "Day").is_sensitive());
    type_into(&year, "1990");
    let preview = label_starting(&dialog, "3 photos: ").expect("the preview");
    assert!(preview.ends_with(" 1990"), "{preview}");
    assert_eq!(date_field(&dialog, "Day").value() as u32, reference.day);
    // Enter confirms.
    press_enter_in(&year);

    assert!(date_dialog(&window).is_none());
    assert_eq!(
        *library.date_changes.borrow(),
        [(ids.clone(), DateChange::Year(1990))]
    );
    // They moved to 1990, at the end; the view stayed at the top, and they
    // are still selected for a follow-up.
    let shown = view.items();
    assert_eq!(shown[0].id, items[3].id);
    for id in &ids {
        let item = shown
            .iter()
            .find(|item| item.id == *id)
            .expect("still shown");
        assert_eq!(item.captured_at.civil().year, 1990);
        assert!(view.is_selected(*id));
    }
    assert_eq!(view.selection_count(), 3);
    assert!(view.vadjustment().expect("scrolls").value() < 1.0);
    assert!(label_shown(&root, "Changed the date of 3 photos."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn an_empty_or_invalid_field_changes_nothing() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    let change = button_labelled(&dialog, "Change").expect("Change");
    let year = date_field(&dialog, "Year");

    // An empty year: Change is off, and neither it nor Enter does anything.
    for text in ["", "0", "10000", "19x"] {
        type_into(&year, text);
        assert!(!change.is_sensitive(), "{text:?}");
        assert!(label_starting(&dialog, "1 photo: ").is_none(), "{text:?}");
        press_enter_in(&year);
        click_button(&dialog, "Change");
        assert!(date_dialog(&window).is_some(), "{text:?}");
    }
    assert!(library.date_changes.borrow().is_empty());

    // So too for an empty hour, setting the date and time.
    type_into(&year, "1990");
    assert!(change.is_sensitive());
    descendants::<gtk::ToggleButton>(&dialog)
        .into_iter()
        .find(|toggle| toggle.label().as_deref() == Some("Set"))
        .expect("the Set mode")
        .set_active(true);
    let hours = date_field(&dialog, "Hours");
    type_into(&hours, "");
    assert!(!change.is_sensitive());
    press_enter_in(&hours);
    assert!(library.date_changes.borrow().is_empty());
    type_into(&hours, "7");
    press_enter_in(&hours);
    assert!(date_dialog(&window).is_none());
    let set = match library.date_changes.borrow().as_slice() {
        [(_, DateChange::Set(set))] => Some(set.civil()),
        _ => None,
    }
    .expect("one date set");
    assert_eq!((set.year, set.hour), (1990, 7));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn typing_a_year_keeps_a_leap_day() {
    use crate::source::CivilDateTime;
    let leap_day = |year| {
        LocalDateTime::from_civil(CivilDateTime {
            year,
            month: 2,
            day: 29,
            hour: 10,
            minute: 0,
            second: 0,
        })
    };
    let mut items = generate_items(20, 7);
    // The newest, on 29 February 2028.
    items[0].captured_at = leap_day(2028);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    descendants::<gtk::ToggleButton>(&dialog)
        .into_iter()
        .find(|toggle| toggle.label().as_deref() == Some("Set"))
        .expect("the Set mode")
        .set_active(true);

    // Years 2, 20 and 202 have no 29 February; 2024 has.
    let year = date_field(&dialog, "Year");
    for typed in ["2", "20", "202", "2024"] {
        type_into(&year, typed);
    }
    assert_eq!(date_field(&dialog, "Day").value() as u32, 29);
    press_enter_in(&year);

    assert_eq!(
        *library.date_changes.borrow(),
        [(vec![items[0].id], DateChange::Set(leap_day(2024)))]
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_closed_date_dialog_is_freed() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    // Closed by Cancel, then by Enter changing the date.
    for confirm in [false, true] {
        assert!(press_shortcut(&window, "<Shift><Control>d"));
        let dialog = date_dialog(&window).expect("the dialog");
        let year = date_field(dialog.upcast_ref(), "Year");
        let (dialog_ref, year_ref) = (dialog.downgrade(), year.downgrade());
        if confirm {
            press_enter_in(&year);
        } else {
            click_button(dialog.upcast_ref(), "Cancel");
        }
        drop((dialog, year));
        run_for(Duration::from_millis(100));
        assert!(dialog_ref.upgrade().is_none(), "confirm: {confirm}");
        assert!(year_ref.upgrade().is_none(), "confirm: {confirm}");
    }
    assert_eq!(library.date_changes.borrow().len(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewers_add_menu_adds_its_picture_to_an_album_or_a_tag() {
    let items = items_without_favourites(20);
    let photo = items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);

    // Linked as the selection's, Edit first; the slideshow on its own.
    let add = header_button(&root, "Add").expect("Add");
    let group = add
        .parent()
        .and_downcast::<crate::header_actions::LinkedGroup>()
        .expect("linked");
    let texts: Vec<Vec<String>> = group
        .buttons()
        .iter()
        .map(|button| {
            descendants::<gtk::Label>(button.upcast_ref())
                .iter()
                .map(|label| label.label().to_string())
                .collect()
        })
        .collect();
    assert_eq!(texts, [["Edit"], ["Change date…"], ["Share"], ["Add"]]);
    let slideshow = header_button(&root, "Slideshow").expect("Slideshow");
    assert!(slideshow.parent().and_downcast::<HeaderActions>().is_some());

    add_from_header(&root, "To album…");
    answer_popover(&root, "Trip");
    assert_eq!(library.albums.items(AlbumId(1)), [photo]);
    add_from_header(&root, "Tag…");
    answer_popover(&root, "Sky");
    assert_eq!(library.tags.items(TagId(1)), [photo]);
    assert!(viewer_shown(&root));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_sets_the_date_and_time_of_its_picture() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    let photo = items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;

    // Ctrl+Shift+D opens the dialog there too; Cancel changes nothing.
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    click_button(
        date_dialog(&window).expect("the dialog").upcast_ref(),
        "Cancel",
    );
    assert!(date_dialog(&window).is_none());
    assert!(library.date_changes.borrow().is_empty());

    click_button(&root, "Change date…");
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    descendants::<gtk::ToggleButton>(&dialog)
        .into_iter()
        .find(|toggle| toggle.label().as_deref() == Some("Set"))
        .expect("the Set mode")
        .set_active(true);
    for (field, value) in [
        ("Year", "1990"),
        ("Month", "2"),
        ("Day", "28"),
        ("Hours", "9"),
        ("Minutes", "5"),
        ("Seconds", "0"),
    ] {
        type_into(&date_field(&dialog, field), value);
    }
    assert!(date_field(&dialog, "Day").is_sensitive());
    let preview = label_starting(&dialog, "1 photo: ").expect("the preview");
    // To the second if the photo's seconds were not 00.
    assert!(preview.contains(" 1990 09:05"), "{preview}");
    click_button(&dialog, "Change");

    let set = crate::source::LocalDateTime::from_civil(crate::source::CivilDateTime {
        year: 1990,
        month: 2,
        day: 28,
        hour: 9,
        minute: 5,
        second: 0,
    });
    assert_eq!(
        *library.date_changes.borrow(),
        [(vec![photo], DateChange::Set(set))]
    );
    // The viewer shows the new date, and stays on the picture.
    assert!(viewer_shown(&root));
    // Read whether or not the header has hidden itself meanwhile.
    let title = viewer_title(&root);
    assert!(title.contains("1990"), "{title}");
    assert!(label_shown(&root, "Changed the date of 1 photo."));

    // The dialog opens again as last used, in Set.
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    assert!(date_field(&dialog, "Day").is_sensitive());
    assert_eq!(date_field(&dialog, "Year").value() as i32, 1990);
    click_button(&dialog, "Cancel");
    window.close();
    run_for(Duration::from_millis(50));
}

/// `count` items of which none is a favourite yet.
fn items_without_favourites(count: usize) -> Vec<TimelineItem> {
    let mut items = generate_items(count, 7);
    for item in &mut items {
        item.favourite = false;
    }
    items
}

/// Chooses the sidebar's row labelled `text`.
fn choose_in_sidebar(root: &gtk::Widget, text: &str) {
    let list = descendants::<gtk::ListBox>(root)
        .into_iter()
        .find(|list| list.has_css_class("sidebar-list"))
        .expect("the sidebar");
    let row = descendants::<gtk::ListBoxRow>(list.upcast_ref())
        .into_iter()
        .find(|row| {
            row.is_visible()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == text)
        })
        .expect("the row");
    list.emit_by_name::<()>("row-activated", &[&row]);
    run_for(Duration::from_millis(100));
}

/// The labels of the sidebar's album rows, in order.
fn sidebar_albums(root: &gtk::Widget) -> Vec<String> {
    sidebar_rows_with_icon(root, "folder-pictures-symbolic")
}

/// The labels of the sidebar's rows with the icon `icon`, in order.
fn sidebar_rows_with_icon(root: &gtk::Widget, icon: &str) -> Vec<String> {
    let list = descendants::<gtk::ListBox>(root)
        .into_iter()
        .find(|list| list.has_css_class("sidebar-list"))
        .expect("the sidebar");
    let mut rows = Vec::new();
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        index += 1;
        let shown = descendants::<gtk::Image>(row.upcast_ref())
            .first()
            .and_then(|image| image.icon_name());
        if shown.as_deref() == Some(icon) {
            let label = descendants::<gtk::Label>(row.upcast_ref())
                .into_iter()
                .find(|label| !label.label().is_empty())
                .expect("the album's name");
            rows.push(label.label().to_string());
        }
    }
    rows
}

/// Types `text` in the entry of the popover open, then presses Enter.
fn answer_popover(root: &gtk::Widget, text: &str) {
    let popover = descendants::<gtk::Popover>(root)
        .into_iter()
        .find(|popover| popover.is_visible())
        .expect("a popover");
    let entry = descendants::<gtk::Text>(popover.upcast_ref())
        .into_iter()
        .next()
        .expect("its entry");
    entry.set_text(text);
    run_for(Duration::from_millis(20));
    entry.emit_by_name::<()>("activate", &[]);
    run_for(Duration::from_millis(100));
}

/// The ids of the items whose tiles show the heart.
fn hearts_shown(view: &TimelineView) -> Vec<ItemId> {
    let mut shown: Vec<ItemId> = descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .filter(|tile| tile.is_child_visible() && tile.is_favourite())
        .filter_map(|tile| tile.id())
        .collect();
    shown.sort_unstable();
    shown
}

#[gtk::test]
fn the_heart_and_ctrl_d_mark_favourites_on_the_tiles_and_in_the_viewer() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    assert!(!press_shortcut(&window, "<Control>d"), "nothing selected");
    let photos = photos(&view);
    let (first, second) = (photos[0] as usize, photos[1] as usize);
    let ids = [view.items()[first].id, view.items()[second].id];
    click(&view, first, NONE);
    click(&view, second, CTRL);

    // The heart marks the selection in one change.
    button_labelled(&root, "Add to favourites")
        .expect("the heart")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Favourite {
            items: ids.to_vec(),
            favourite: true
        })
    );
    let mut sorted = ids;
    sorted.sort_unstable();
    assert_eq!(hearts_shown(&view), sorted);
    assert!(view.items()[first].favourite && view.items()[second].favourite);
    assert!(button_labelled(&root, "Add to favourites").is_none());

    // With all of it a favourite, Ctrl+D takes it out.
    assert!(press_shortcut(&window, "<Control>d"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Favourite {
            items: ids.to_vec(),
            favourite: false
        })
    );
    assert!(hearts_shown(&view).is_empty());
    assert!(button_labelled(&root, "Add to favourites").is_some());

    // In the viewer, the heart and Ctrl+D mark the picture shown.
    view.clear_selection();
    view.emit_by_name::<()>("item-activated", &[&(first as u32)]);
    run_for(Duration::from_millis(100));
    assert!(press_shortcut(&window, "<Control>d"));
    assert!(button_labelled(&root, "Remove from favourites (Ctrl+D)").is_some());
    press_escape(&window);
    assert_eq!(hearts_shown(&view), [ids[0]]);
    assert_eq!(library.changes.borrow().len(), 3);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn videos_lists_the_timeline_s_videos() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let timeline = shown_timeline(&root);
    let is_video =
        |item: &TimelineItem| matches!(item.kind, crate::source::MediaKind::Video { .. });
    let expected: Vec<_> = timeline
        .items()
        .iter()
        .filter(|item| is_video(item))
        .map(|item| item.id)
        .collect();
    assert!(!expected.is_empty());

    choose_in_sidebar(&root, "Videos");
    let videos = shown_timeline(&root);
    assert_ne!(videos, timeline);
    let shown: Vec<_> = videos.items().iter().map(|item| item.id).collect();
    assert_eq!(shown, expected);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn favourites_lists_the_favourites_and_lets_go_of_the_others() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Favourites");
    assert!(label_shown(&root, "No favourites yet"));

    choose_in_sidebar(&root, "Photos");
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let ids = [
        view.items()[photos[0] as usize].id,
        view.items()[photos[1] as usize].id,
    ];
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    assert!(press_shortcut(&window, "<Control>d"));

    choose_in_sidebar(&root, "Favourites");
    let favourites = shown_timeline(&root);
    assert_ne!(favourites, view);
    let shown = |view: &TimelineView| view.items().iter().map(|item| item.id).collect::<Vec<_>>();
    assert_eq!(shown(&favourites), ids);
    assert!(!label_shown(&root, "No favourites yet"));

    // One taken out of the favourites leaves the page.
    click(&favourites, 0, NONE);
    button_labelled(&root, "Remove from favourites")
        .expect("the filled heart")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(shown(&favourites), [ids[1]]);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The toplevel dialog asking `message`, and its button labelled `answer`.
fn dialog_button(message: &str, answer: &str) -> (gtk::Window, gtk::Button) {
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| label_shown(window.upcast_ref(), message))
        .expect("the dialog");
    let button = button_labelled(dialog.upcast_ref(), answer).expect("the answer");
    (dialog, button)
}

#[gtk::test]
fn an_album_is_made_filled_renamed_and_deleted_without_its_pictures() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));

    // "New album" in the sidebar names one and opens it, empty.
    choose_in_sidebar(&root, "New album");
    answer_popover(&root, "Trip");
    let trip = AlbumId(1);
    assert_eq!(sidebar_albums(&root), ["Trip"]);
    assert!(label_shown(&root, "Trip"));
    assert!(label_shown(&root, "This album is empty"));

    // The selection goes to it, or to a new one, from the header.
    choose_in_sidebar(&root, "Photos");
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let ids = [
        view.items()[photos[0] as usize].id,
        view.items()[photos[1] as usize].id,
    ];
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    add_from_header(&root, "To album…");
    // Esc in its search field closes the chooser.
    let chooser_open = || {
        descendants::<gtk::Popover>(&root)
            .iter()
            .any(|popover| popover.is_visible())
    };
    let chooser = descendants::<gtk::Popover>(&root)
        .into_iter()
        .find(|popover| popover.is_visible())
        .expect("the chooser");
    descendants::<gtk::SearchEntry>(chooser.upcast_ref())
        .into_iter()
        .next()
        .expect("the chooser's field")
        .emit_by_name::<()>("stop-search", &[]);
    run_for(Duration::from_millis(50));
    assert!(!chooser_open());
    add_from_header(&root, "To album…");
    answer_popover(&root, "trip");
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddToAlbum {
            album: trip,
            items: ids.to_vec()
        })
    );
    assert!(label_shown(&root, "Added 2 photos to “Trip”."));
    // The note counts what was added: here, nothing new.
    add_from_header(&root, "To album…");
    answer_popover(&root, "Trip");
    assert!(label_shown(&root, "Already in “Trip”."));
    click(&view, photos[0] as usize, NONE);
    add_from_header(&root, "To album…");
    answer_popover(&root, "Beach");
    assert_eq!(library.albums.items(AlbumId(2)), [ids[0]]);
    assert_eq!(sidebar_albums(&root), ["Beach", "Trip"]);

    // The album shows its pictures in the timeline's order; some leave it.
    choose_in_sidebar(&root, "Trip");
    let album = shown_timeline(&root);
    let shown = |view: &TimelineView| view.items().iter().map(|item| item.id).collect::<Vec<_>>();
    assert_eq!(shown(&album), ids);
    click(&album, 0, NONE);
    header_button(&root, "Remove from album")
        .expect("Remove from album")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(shown(&album), [ids[1]]);
    assert!(label_shown(&root, "Removed 1 photo from “Trip”."));

    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    answer_popover(&root, "Holiday");
    assert_eq!(sidebar_albums(&root), ["Beach", "Holiday"]);
    assert!(label_shown(&root, "Holiday"));

    // Deleting asks first, says the pictures stay, and they do.
    header_button(&root, "Delete album…")
        .expect("Delete album")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let (dialog, delete) = dialog_button("Delete the album “Holiday”?", "Delete");
    assert!(label_shown(
        dialog.upcast_ref(),
        "No photo or video is deleted: they stay in your library and in their other \
         albums. Only the album itself is lost."
    ));
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::DeleteAlbum(trip))
    );
    assert_eq!(sidebar_albums(&root), ["Beach"]);
    assert_eq!(shown_timeline(&root), view, "back to Photos");
    assert_eq!(view.item_count(), 20);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The count the sidebar shows on its row labelled `name`.
fn sidebar_count(root: &gtk::Widget, name: &str) -> String {
    let row = descendants::<gtk::ListBoxRow>(root)
        .into_iter()
        .find(|row| {
            row.has_css_class("sidebar-row")
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == name)
        })
        .expect("the row");
    descendants::<gtk::Label>(row.upcast_ref())
        .into_iter()
        .find(|label| label.has_css_class("sidebar-count"))
        .expect("its count")
        .label()
        .to_string()
}

fn ids_of(view: &TimelineView) -> Vec<ItemId> {
    view.items().iter().map(|item| item.id).collect()
}

#[gtk::test]
fn delete_moves_the_selection_to_the_trash_and_out_of_every_view() {
    let mut items = items_without_favourites(20);
    let photo_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.kind == crate::source::MediaKind::Photo)
        .map(|(index, _)| index)
        .take(3)
        .collect();
    for &index in &photo_indices {
        items[index].favourite = true;
    }
    let ids: Vec<ItemId> = photo_indices.iter().map(|&index| items[index].id).collect();
    let library = Rc::new(SmallLibrary::new(items));
    library.albums.create("Trip".to_owned(), ids.clone());
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    assert_eq!(sidebar_count(&root, "Trash"), "");

    // Two selected go at once, without a question.
    click(&view, photo_indices[0], NONE);
    click(&view, photo_indices[1], CTRL);
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::MoveToTrash(ids[..2].to_vec()))
    );
    assert!(label_shown(&root, "Moved 2 photos to the Trash."));
    assert_eq!(view.item_count(), 18);
    assert!(!ids_of(&view).contains(&ids[0]) && !ids_of(&view).contains(&ids[1]));
    assert_eq!(view.selection_count(), 0);
    assert_eq!(sidebar_count(&root, "Photos"), "17");
    assert_eq!(sidebar_count(&root, "Trash"), "2");

    // Nor are they among the favourites, or in their album.
    choose_in_sidebar(&root, "Favourites");
    assert_eq!(ids_of(&shown_timeline(&root)), [ids[2]]);
    choose_in_sidebar(&root, "Trip");
    assert_eq!(ids_of(&shown_timeline(&root)), [ids[2]]);

    // The Trash shows them, in the timeline's order, and the header
    // button does the same as the key.
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    assert_eq!(ids_of(&trash), ids[..2]);
    // In the danger colour, with what emptying it frees.
    let empty = header_button(&root, "Empty Trash (3.0\u{a0}MB)…").expect("Empty Trash");
    assert!(empty.is_sensitive() && empty.has_css_class("destructive-action"));

    // Restored, one is back where it was, a favourite still.
    click(&trash, 0, NONE);
    assert!(button_labelled(&root, "Move to Trash").is_none());
    header_button(&root, "Restore")
        .expect("Restore")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Restore(vec![ids[0]]))
    );
    assert!(label_shown(&root, "Restored 1 photo."));
    assert_eq!(ids_of(&trash), [ids[1]]);
    assert_eq!(sidebar_count(&root, "Trash"), "1");
    choose_in_sidebar(&root, "Favourites");
    assert_eq!(ids_of(&shown_timeline(&root)), [ids[0], ids[2]]);
    choose_in_sidebar(&root, "Photos");
    assert_eq!(view.item_count(), 19);
    assert_eq!(view.items()[photo_indices[0]].id, ids[0]);

    // From the header too.
    click(&view, photo_indices[2], NONE);
    button_labelled(&root, "Move to Trash")
        .expect("the header's Trash")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(sidebar_count(&root, "Trash"), "2");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn deleting_for_good_asks_with_a_count_and_keeps_what_it_cannot_delete() {
    let items = items_without_favourites(20);
    let photos: Vec<ItemId> = items
        .iter()
        .filter(|item| item.kind == crate::source::MediaKind::Photo)
        .map(|item| item.id)
        .take(3)
        .collect();
    let library = Rc::new(SmallLibrary::new(items));
    library
        .trash
        .change(&LibraryChange::MoveToTrash(photos.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(sidebar_count(&root, "Trash"), "3");
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    assert_eq!(ids_of(&trash), photos);

    // Delete asks first; Cancel deletes nothing.
    click(&trash, 0, NONE);
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    let (dialog, cancel) = dialog_button("Permanently delete 1 photo?", "Cancel");
    assert!(label_shown(
        dialog.upcast_ref(),
        "Their files will be deleted from disk for good. This cannot be undone."
    ));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.deletions.borrow().is_empty());
    assert_eq!(trash.item_count(), 3);

    header_button(&root, "Delete permanently…")
        .expect("Delete permanently")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button("Permanently delete 1 photo?", "Delete")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.deletions.borrow(), [vec![photos[0]]]);
    assert!(label_shown(&root, "Deleted 1 photo for good."));
    assert_eq!(ids_of(&trash), photos[1..]);
    assert_eq!(sidebar_count(&root, "Trash"), "2");

    // Emptying names the count; a file that cannot go stays.
    library.undeletable.borrow_mut().push(photos[2]);
    header_button(&root, "Empty Trash (3.0\u{a0}MB)…")
        .expect("Empty Trash")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let (dialog, empty) = dialog_button("Empty the Trash?", "Empty Trash");
    assert!(label_shown(
        dialog.upcast_ref(),
        "The 2 photos in the Trash will be deleted from disk for good. This cannot be undone."
    ));
    empty.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(label_shown(
        &root,
        "Deleted 1 photo for good. 1 photo could not be deleted and stays in the Trash."
    ));
    assert_eq!(ids_of(&trash), [photos[2]]);

    // Once it can, the Trash is empty, and says what it is for.
    library.undeletable.borrow_mut().clear();
    header_button(&root, "Empty Trash (1.5\u{a0}MB)…")
        .expect("Empty Trash")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button("Empty the Trash?", "Empty Trash")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "The Trash is empty"));
    assert_eq!(sidebar_count(&root, "Trash"), "");
    assert!(header_button(&root, "Empty Trash…").is_some_and(|button| !button.is_sensitive()));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn delete_in_the_viewer_moves_on_to_the_next_picture() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let all = ids_of(&view);
    let moved = || library.changes.borrow().last().cloned();
    let trashed = |item: ItemId| Some(LibraryChange::MoveToTrash(vec![item]));

    // From the second item, Delete takes it, then the one after it.
    view.emit_by_name::<()>("item-activated", &[&1u32]);
    run_for(Duration::from_millis(100));
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(moved(), trashed(all[1]));
    assert!(viewer_shown(&root));
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(moved(), trashed(all[2]));

    // At the end, the one before.
    press_escape(&window);
    let last = view.item_count() as u32 - 1;
    view.emit_by_name::<()>("item-activated", &[&last]);
    run_for(Duration::from_millis(100));
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(moved(), trashed(all[19]));
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(moved(), trashed(all[18]));
    press_escape(&window);
    assert_eq!(view.item_count(), 16);

    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn delete_in_the_viewer_of_the_trash_deletes_for_good_once_confirmed() {
    let items = items_without_favourites(20);
    let only = items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;
    let library = Rc::new(SmallLibrary::new(items));
    library
        .trash
        .change(&LibraryChange::MoveToTrash(vec![only]));
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Trash");
    shown_timeline(&root).emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(
        header_button(&root, "Add").is_none(),
        "nothing to add from the Trash"
    );

    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    dialog_button("Permanently delete 1 photo?", "Delete")
        .1
        .emit_clicked();
    // Past the viewer's closing transition: nothing is left to show.
    run_for(Duration::from_millis(400));

    assert_eq!(*library.deletions.borrow(), [vec![only]]);
    assert!(!viewer_shown(&root));
    assert!(label_shown(&root, "The Trash is empty"));
    assert!(library.changes.borrow().is_empty(), "nothing moved");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn undoing_a_move_to_the_trash_takes_it_out_of_the_trash_viewer() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let (first, second) = (
        view.items()[photos[0] as usize].id,
        view.items()[photos[1] as usize].id,
    );
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    assert!(press_shortcut(&window, "Delete"));
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    let shown = trash.items()[0].id;
    trash.emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));

    assert!(press_shortcut(&window, "<Control>z"));
    // Past the viewer's closing transition.
    run_for(Duration::from_millis(400));

    assert!(!viewer_shown(&root), "nothing is left in the Trash to show");
    assert!(label_shown(&root, "The Trash is empty"));
    // Delete now has nothing to move to the Trash again.
    assert!(!press_shortcut(&window, "Delete"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Restore(vec![first, second]))
    );
    assert!([first, second].contains(&shown));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_person_loses_the_photos_moved_to_the_trash() {
    let items = generate_items(20, 7);
    let people = Rc::new(FakePeople::new(&items));
    let (window, root) = people_window(Rc::clone(&people));
    open_people(&root);
    button_labelled(&root, "Ada").expect("Ada").emit_clicked();
    run_for(Duration::from_millis(150));
    let theirs = shown_timeline(&root);
    assert_eq!(theirs.item_count(), 2);

    click(&theirs, 0, NONE);
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));

    assert_eq!(theirs.item_count(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

/// Three imports a day apart, newest first.
const IMPORTS: [ImportBatch; 3] = [
    ImportBatch(1_700_172_800),
    ImportBatch(1_700_086_400),
    ImportBatch(1_700_000_000),
];

/// 30 items from the three [`IMPORTS`], interleaved on the timeline as a
/// camera's and a phone's would be. Items 3 and 6, of the newest import,
/// and 10 and 13, of the second, have no date.
fn imported_items() -> Vec<TimelineItem> {
    let mut items = items_without_favourites(30);
    for (index, item) in items.iter_mut().enumerate() {
        item.import = IMPORTS[index % 3];
        item.dated = !matches!(index, 3 | 6 | 10 | 13);
    }
    items
}

/// The headers of `view` in view, top to bottom.
fn section_titles(view: &TimelineView) -> Vec<String> {
    let mut headers: Vec<(f32, String)> = descendants::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .filter(|row| row.has_css_class("section-header") && row.is_child_visible())
        .map(|row| {
            let top = row.compute_bounds(view).expect("bounds").y();
            let title = descendants::<gtk::Label>(row.upcast_ref())
                .into_iter()
                .find(|label| label.has_css_class("section-title"))
                .expect("a title")
                .label()
                .to_string();
            (top, title)
        })
        .collect();
    headers.sort_by(|a, b| a.0.total_cmp(&b.0));
    headers.into_iter().map(|(_, title)| title).collect()
}

#[gtk::test]
fn recently_imported_shows_each_import_newest_first_and_a_header_selects_it() {
    let items = imported_items();
    let (window, root) = small_window(Rc::new(SmallLibrary::new(items.clone())));

    choose_in_sidebar(&root, "Recently imported");

    assert_eq!(header_title(&root), "Recently imported");
    let view = shown_timeline(&root);
    // Newest import first; within one, the timeline's order.
    let expected: Vec<ItemId> = IMPORTS
        .into_iter()
        .flat_map(|import| {
            items
                .iter()
                .filter(move |item| item.import == import)
                .map(|item| item.id)
        })
        .collect();
    assert_eq!(ids_of(&view), expected);
    let titles = section_titles(&view);
    let imports = IMPORTS.map(crate::format::import_title);
    assert_eq!(titles, imports);
    // A header selects its whole import, ready for Ctrl+Shift+D.
    let header = descendants::<gtk::Box>(view.upcast_ref())
        .into_iter()
        .filter(|row| row.has_css_class("section-header") && row.is_child_visible())
        .find(|row| {
            descendants::<gtk::Label>(row.upcast_ref())
                .iter()
                .any(|label| label.label() == imports[1])
        })
        .expect("the second import's header");
    let centre = header.compute_bounds(&view).expect("bounds").center();
    view.select_at(centre.x(), centre.y(), NONE);
    run_for(Duration::from_millis(20));
    let second: Vec<ItemId> = view.selected_items().iter().map(|item| item.id).collect();
    assert_eq!(second, expected[10..20]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn no_date_lists_the_undated_by_import_until_they_are_dated() {
    let items = imported_items();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(sidebar_count(&root, "No date"), "4");

    choose_in_sidebar(&root, "No date");

    assert_eq!(header_title(&root), "No date");
    let view = shown_timeline(&root);
    let undated = [3, 6, 10, 13].map(|index| items[index].id);
    assert_eq!(ids_of(&view), undated);
    assert_eq!(
        section_titles(&view),
        IMPORTS[..2]
            .iter()
            .map(|import| crate::format::import_title(*import))
            .collect::<Vec<_>>()
    );
    // Select all, then set their year: they leave the view, and No date
    // leaves the sidebar.
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    let year = date_field(&dialog, "Year");
    type_into(&year, "1990");
    press_enter_in(&year);

    assert_eq!(
        *library.date_changes.borrow(),
        [(undated.to_vec(), DateChange::Year(1990))]
    );
    assert!(ids_of(&view).is_empty());
    assert!(label_shown(&root, "Every photo and video has a date"));
    let row_shown = descendants::<gtk::ListBoxRow>(&root)
        .into_iter()
        .any(|row| {
            row.is_visible()
                && row.has_css_class("sidebar-row")
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == "No date")
        });
    assert!(!row_shown);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn no_date_leaves_out_the_trash() {
    let items = imported_items();
    let (window, root) = small_window(Rc::new(SmallLibrary::new(items.clone())));
    choose_in_sidebar(&root, "No date");
    let view = shown_timeline(&root);
    click(&view, 0, NONE);

    assert!(press_shortcut(&window, "Delete"));

    assert_eq!(ids_of(&view), [6, 10, 13].map(|index| items[index].id));
    window.close();
    run_for(Duration::from_millis(50));
}

/// The note's Undo button, if it shows one.
fn undo_button(root: &gtk::Widget) -> Option<gtk::Button> {
    descendants::<gtk::Stack>(root)
        .into_iter()
        .find(|widget| widget.has_css_class("notification"))
        .and_then(|note| button_labelled(note.upcast_ref(), "Undo"))
}

#[gtk::test]
fn ctrl_z_undoes_a_move_to_the_trash_and_ctrl_shift_z_redoes_it() {
    let items = items_without_favourites(20);
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    // Nothing done yet: nothing to undo.
    assert!(press_shortcut(&window, "<Control>z"));
    assert!(library.changes.borrow().is_empty());
    let photos = photos(&view);
    let ids = [
        view.items()[photos[0] as usize].id,
        view.items()[photos[1] as usize].id,
    ];
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    assert!(press_shortcut(&window, "Delete"));
    assert!(label_shown(&root, "Moved 2 photos to the Trash."));
    assert!(undo_button(&root).is_some());

    assert!(press_shortcut(&window, "<Control>z"));

    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Restore(ids.to_vec()))
    );
    assert!(label_shown(&root, "Undid: moved 2 photos to the Trash."));
    assert!(undo_button(&root).is_none());
    assert_eq!(view.item_count(), 20);
    assert_eq!(view.items()[photos[0] as usize].id, ids[0]);
    assert_eq!(sidebar_count(&root, "Trash"), "");
    // Undone already: nothing more to undo.
    let stored = library.changes.borrow().len();
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(library.changes.borrow().len(), stored);

    assert!(press_shortcut(&window, "<Shift><Control>z"));

    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::MoveToTrash(ids.to_vec()))
    );
    assert!(label_shown(&root, "Redid: moved 2 photos to the Trash."));
    assert_eq!(view.item_count(), 18);
    assert_eq!(sidebar_count(&root, "Trash"), "2");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_z_while_a_move_is_stored_undoes_that_move() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let pictures = photos(&view);
    let (favourite, moved) = (
        view.items()[pictures[0] as usize].id,
        view.items()[pictures[1] as usize].id,
    );
    click(&view, pictures[0] as usize, NONE);
    assert!(press_shortcut(&window, "<Control>d"));
    // The library is slow to store the move.
    let (open, gate) = async_channel::unbounded();
    library.change_gate.replace(Some(gate));
    click(&view, pictures[1] as usize, NONE);
    assert!(press_shortcut(&window, "Delete"));

    assert!(press_shortcut(&window, "<Control>z"));

    // Ctrl+Z waits for the move, the last action, instead of undoing the
    // favourite before it.
    assert_eq!(library.changes.borrow().len(), 2);
    library.change_gate.take();
    open.try_send(()).expect("open");
    run_for(Duration::from_millis(100));
    assert_eq!(
        *library.changes.borrow(),
        [
            LibraryChange::Favourite {
                items: vec![favourite],
                favourite: true
            },
            LibraryChange::MoveToTrash(vec![moved]),
            LibraryChange::Restore(vec![moved]),
        ]
    );
    assert!(label_shown(&root, "Undid: moved 1 photo to the Trash."));
    assert_eq!(view.item_count(), 20);
    assert_eq!(hearts_shown(&view).len(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_z_takes_the_undo_button_away_at_once() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let pictures = photos(&view);
    let (favourite, moved) = (
        view.items()[pictures[0] as usize].id,
        view.items()[pictures[1] as usize].id,
    );
    click(&view, pictures[0] as usize, NONE);
    assert!(press_shortcut(&window, "<Control>d"));
    click(&view, pictures[1] as usize, NONE);
    assert!(press_shortcut(&window, "Delete"));
    let button = undo_button(&root).expect("Undo");
    // The library is slow to store the undo.
    let (open, gate) = async_channel::unbounded();
    library.change_gate.replace(Some(gate));

    assert!(press_shortcut(&window, "<Control>z"));

    assert!(undo_button(&root).is_none());
    // A click that made it in time undoes nothing else, such as the
    // favourite underneath.
    button.emit_clicked();
    library.change_gate.take();
    open.try_send(()).expect("open");
    run_for(Duration::from_millis(100));
    assert_eq!(
        *library.changes.borrow(),
        [
            LibraryChange::Favourite {
                items: vec![favourite],
                favourite: true
            },
            LibraryChange::MoveToTrash(vec![moved]),
            LibraryChange::Restore(vec![moved]),
        ]
    );
    assert_eq!(hearts_shown(&view).len(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_notes_undo_button_undoes_what_it_reports() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let trip = library.albums.create("Trip".to_owned(), Vec::new());
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let pictures = photos(&view);
    let ids = [
        view.items()[pictures[0] as usize].id,
        view.items()[pictures[1] as usize].id,
    ];
    click(&view, pictures[0] as usize, NONE);
    click(&view, pictures[1] as usize, CTRL);
    add_from_header(&root, "To album…");
    answer_popover(&root, "Trip");
    assert!(label_shown(&root, "Added 2 photos to “Trip”."));
    assert_eq!(library.albums.items(trip), ids);

    undo_button(&root).expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));

    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::RemoveFromAlbum {
            album: trip,
            items: ids.to_vec()
        })
    );
    assert!(library.albums.items(trip).is_empty());
    assert!(label_shown(&root, "Undid: added 2 photos to “Trip”."));

    // A favourite, which no note reports, takes the Undo button away:
    // Ctrl+Z now undoes it.
    click(&view, pictures[0] as usize, NONE);
    assert!(press_shortcut(&window, "Delete"));
    assert!(undo_button(&root).is_some());
    // The pictures moved up by one: look the photo up again.
    let photo = photos(&view)[1] as usize;
    let favourite = view.items()[photo].id;
    click(&view, photo, NONE);
    assert!(press_shortcut(&window, "<Control>d"));
    assert!(undo_button(&root).is_none());
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Favourite {
            items: vec![favourite],
            favourite: false
        })
    );
    assert!(hearts_shown(&view).is_empty());
    assert!(label_shown(
        &root,
        "Undid: added 1 photo to the favourites."
    ));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_deleted_album_comes_back_with_its_pictures() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let held = vec![ItemId(3), ItemId(5)];
    let trip = library.albums.create("Trip".to_owned(), held.clone());
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Trip");
    header_button(&root, "Delete album…")
        .expect("Delete album")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button("Delete the album “Trip”?", "Delete")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(sidebar_albums(&root).is_empty());
    assert!(label_shown(&root, "Deleted the album “Trip”."));

    assert!(press_shortcut(&window, "<Control>z"));

    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::RestoreAlbum {
            album: trip,
            name: "Trip".to_owned(),
            query: None,
            folder: None,
            items: held.clone(),
        })
    );
    assert_eq!(sidebar_albums(&root), ["Trip"]);
    assert_eq!(library.albums.items(trip), held);
    assert!(label_shown(&root, "Undid: deleted the album “Trip”."));
    // Redone, it goes again.
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert!(sidebar_albums(&root).is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_date_change_is_undone_exactly_and_redone() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    click(&view, 2, SHIFT);
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    let year = date_field(&dialog, "Year");
    type_into(&year, "1990");
    press_enter_in(&year);
    assert!(label_shown(&root, "Changed the date of 3 photos."));
    let moved = |view: &TimelineView| {
        view.items()
            .iter()
            .filter(|item| item.captured_at.civil().year == 1990)
            .count()
    };
    assert_eq!(moved(&view), 3);

    undo_button(&root).expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));

    // The dates as they were, from what the change reported.
    let before: Vec<_> = items[..3]
        .iter()
        .map(|item| (item.id, Some((item.captured_at, None))))
        .collect();
    let restored: Vec<_> = library
        .restored_dates
        .borrow()
        .last()
        .expect("put back")
        .iter()
        .map(|date| (date.id, date.captured))
        .collect();
    assert_eq!(restored, before);
    assert_eq!(moved(&view), 0);
    assert_eq!(
        ids_of(&view)[..3],
        before.iter().map(|(id, _)| *id).collect::<Vec<_>>()
    );
    assert!(label_shown(&root, "Undid: changed the date of 3 photos."));

    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert_eq!(moved(&view), 3);
    assert_eq!(library.restored_dates.borrow().len(), 2);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_date_already_set_records_nothing_and_keeps_redo() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let set_year = |year: &str| {
        assert!(press_shortcut(&window, "<Shift><Control>d"));
        let dialog = date_dialog(&window)
            .expect("the dialog")
            .upcast::<gtk::Widget>();
        let field = date_field(&dialog, "Year");
        type_into(&field, year);
        press_enter_in(&field);
    };
    let moved = |view: &TimelineView| {
        view.items()
            .iter()
            .filter(|item| item.captured_at.civil().year == 1990)
            .count()
    };
    click(&view, 0, NONE);
    set_year("1990");
    assert_eq!(moved(&view), 1);
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(moved(&view), 0);

    // The newest picture, still selected, set to its own year: nothing
    // changes.
    assert_eq!(selected(&view), [0]);
    let year = view.items()[0].captured_at.civil().year;
    set_year(&year.to_string());

    assert!(label_shown(&root, "Already at that date."));
    // What was undone can still be redone.
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert_eq!(moved(&view), 1);
    assert!(label_shown(&root, "Redid: changed the date of 1 photo."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn items_deleted_for_good_leave_the_undo_history() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let photo_ids: Vec<ItemId> = library
        .items
        .iter()
        .filter(|item| item.kind == crate::source::MediaKind::Photo)
        .map(|item| item.id)
        .collect();
    let (first, second) = (photo_ids[0], photo_ids[1]);
    let trip = library
        .albums
        .create("Trip".to_owned(), vec![first, second]);
    let (window, root) = small_window(Rc::clone(&library));
    // The album deleted, then a favourite, then a move to the Trash.
    choose_in_sidebar(&root, "Trip");
    header_button(&root, "Delete album…")
        .expect("Delete album")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button("Delete the album “Trip”?", "Delete")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Photos");
    let view = shown_timeline(&root);
    let at = |id: ItemId| {
        view.items()
            .iter()
            .position(|item| item.id == id)
            .expect("shown")
    };
    click(&view, at(second), NONE);
    assert!(press_shortcut(&window, "<Control>d"));
    click(&view, at(first), NONE);
    assert!(press_shortcut(&window, "Delete"));
    // The first photo is deleted for good: a new one may get its id.
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    click(&trash, 0, NONE);
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    dialog_button("Permanently delete 1 photo?", "Delete")
        .1
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.deletions.borrow(), [vec![first]]);

    // The move to the Trash left the history with it: Ctrl+Z undoes the
    // favourite.
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Favourite {
            items: vec![second],
            favourite: false
        })
    );
    assert_eq!(trash.item_count(), 0);
    // The album comes back without the deleted photo's id.
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::RestoreAlbum {
            album: trip,
            name: "Trip".to_owned(),
            query: None,
            folder: None,
            items: vec![second],
        })
    );
    assert_eq!(library.albums.items(trip), [second]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn undoing_a_date_puts_the_undated_back_into_no_date() {
    let items = imported_items();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "No date");
    let view = shown_timeline(&root);
    let undated = [3, 6, 10, 13].map(|index| items[index].id);
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(press_shortcut(&window, "<Shift><Control>d"));
    let dialog = date_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    let year = date_field(&dialog, "Year");
    type_into(&year, "1990");
    press_enter_in(&year);
    assert!(ids_of(&view).is_empty());

    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));

    // They had no date: they have none again.
    let restored = library.restored_dates.borrow();
    assert!(restored[0].iter().all(|date| date.captured.is_none()));
    assert_eq!(ids_of(&view), undated);
    assert_eq!(sidebar_count(&root, "No date"), "4");
    drop(restored);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn an_undone_move_to_the_trash_comes_back_to_recently_imported() {
    let items = imported_items();
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Recently imported");
    let view = shown_timeline(&root);
    let before = ids_of(&view);
    click(&view, 0, NONE);
    assert!(press_shortcut(&window, "Delete"));
    assert_eq!(ids_of(&view), before[1..]);

    assert!(press_shortcut(&window, "<Control>z"));

    assert_eq!(ids_of(&view), before);
    assert_eq!(sidebar_count(&root, "Trash"), "");
    window.close();
    run_for(Duration::from_millis(50));
}

/// The window's card, of "Export…" or "Shrink…", while `window` shows
/// it.
fn window_card(window: &gtk::ApplicationWindow) -> Option<gtk::Widget> {
    descendants::<gtk::Box>(window.upcast_ref())
        .into_iter()
        .find(|card| card.has_css_class("window-card") && card.is_visible())
        .map(Cast::upcast)
}

/// The size written in the part of the card's bar, and how full the bar
/// is.
fn export_bar(dialog: &gtk::Widget) -> (String, f64) {
    let (size, fraction, _) = size_bar(dialog);
    (size, fraction)
}

/// The size written in the part of the card's bar, how full the bar is,
/// and its tooltip.
fn size_bar(card: &gtk::Widget) -> (String, f64, String) {
    let bar = descendants::<gtk::ProgressBar>(card)
        .into_iter()
        .next()
        .expect("the bar");
    let written = bar.parent().expect("the bar's texts");
    // The part's size is written first, at the left.
    let part = descendants::<gtk::Label>(&written)
        .into_iter()
        .find(|label| label.prev_sibling().is_none())
        .expect("the part's size");
    assert!(part.is_drawable());
    (
        part.label().to_string(),
        bar.fraction(),
        written.tooltip_text().unwrap_or_default().to_string(),
    )
}

/// Turns the setting titled `title` on or off in `window`'s Settings,
/// without showing them.
fn switch_setting(window: &gtk::ApplicationWindow, title: &str, on: bool) {
    let settings = settings_of(window).expect("Settings");
    let switch = descendants::<gtk::Switch>(settings.upcast_ref())
        .into_iter()
        .find(|switch| {
            switch.parent().is_some_and(|row| {
                descendants::<gtk::Label>(&row)
                    .iter()
                    .any(|label| label.label() == title)
            })
        })
        .expect("the setting's switch");
    switch.set_active(on);
    run_for(Duration::from_millis(50));
}

/// The export panel's widgets the tests set and read, for photos.
struct ExportForm {
    sizes: gtk::DropDown,
    custom_edge: gtk::SpinButton,
    quality: gtk::Scale,
    folder: gtk::Button,
}

/// What a list of the panel offers.
fn offered(list: &gtk::DropDown) -> Vec<String> {
    let model = list.model().expect("a model");
    (0..model.n_items())
        .filter_map(|position| model.item(position).and_downcast::<gtk::StringObject>())
        .map(|entry| entry.string().to_string())
        .collect()
}

/// The panel's list whose first entry is `first`: "Original size" for
/// the photos' sizes, "Original" for the videos'.
fn export_list(dialog: &gtk::Widget, first: &str) -> Option<gtk::DropDown> {
    descendants::<gtk::DropDown>(dialog)
        .into_iter()
        .find(|list| offered(list).first().map(String::as_str) == Some(first))
}

fn export_form(root: &gtk::Widget) -> ExportForm {
    ExportForm {
        sizes: export_list(root, "Original size").expect("the sizes"),
        custom_edge: descendants(root).into_iter().next().expect("the edge"),
        quality: descendants(root).into_iter().next().expect("the quality"),
        folder: descendants::<gtk::Button>(root)
            .into_iter()
            .find(|button| {
                descendants::<gtk::Image>(button.upcast_ref())
                    .iter()
                    .any(|image| image.icon_name().as_deref() == Some("folder-symbolic"))
            })
            .expect("the folder"),
    }
}

#[gtk::test]
fn ctrl_shift_e_exports_a_selection_with_its_progress_cancel_and_report() {
    let (open_gate, gate) = async_channel::bounded(1);
    let mut library = SmallLibrary::new(generate_items(20, 7));
    library.export_gate = Some(gate);
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    assert!(
        header_button(&root, "Export…").is_none(),
        "in the Share menu"
    );
    assert!(header_button(&root, "Share").is_some());
    let chosen: Vec<ItemId> = selected(&view)
        .iter()
        .map(|&index| view.items()[index].id)
        .collect();

    // It opens with the private defaults, and the folder is Pictures.
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    let dialog = window_card(&window).expect("the dialog");
    // No title: the button says what it will do. No row for videos.
    assert!(button_labelled(&dialog, "Export 2 Photos").is_some());
    assert!(
        descendants::<gtk::Label>(&dialog)
            .iter()
            .all(|label| !label.has_css_class("dialog-title"))
    );
    assert!(export_list(&dialog, "Original").is_none());
    let form = export_form(&dialog);
    assert_eq!(form.sizes.selected(), 1, "2048 pixels");
    assert!(!form.custom_edge.is_visible());
    assert_eq!(form.quality.value(), 90.0);
    // The bar: the originals' size, and about the copies' in it.
    assert!(label_shown(&dialog, "Originals 12.0\u{a0}MB"));
    let (copies, fraction, tooltip) = size_bar(&dialog);
    assert_eq!(copies, "1.6\u{a0}MB");
    // That it is an estimate, the tooltip says.
    assert_eq!(
        tooltip,
        "The copies will take about 1.6\u{a0}MB, an estimate; the originals take 12.0\u{a0}MB."
    );
    assert!((fraction - 2.0 * 2048.0 * 1536.0 * 0.25 / 12e6).abs() < 1e-6);
    // What a size means, beside the list. What the copies keep is set in
    // Settings: the panel has neither a row nor a note for it.
    assert!(label_shown(&dialog, "on the long edge,\nnever enlarged"));
    assert!(descendants::<gtk::Label>(&dialog).iter().all(|label| {
        let text = label.text();
        text != "Metadata" && !text.contains("Settings") && !text.contains("replaced")
    }));
    assert!(descendants::<gtk::CheckButton>(&dialog).is_empty());
    let pictures = crate::export_dialog::Choices::default().folder();
    assert_eq!(
        form.folder.tooltip_text().as_deref(),
        Some(pictures.display().to_string().as_str())
    );

    // A custom size, a lower quality, then Export.
    form.sizes.set_selected(3);
    assert!(form.custom_edge.is_visible());
    form.custom_edge.set_value(1000.0);
    form.quality.set_value(80.0);
    // The bar follows: 1000 × 750 pixels a photo, at quality 80.
    let (copies, fraction) = export_bar(&dialog);
    assert_eq!(copies, "235.0\u{a0}kB");
    assert!((fraction - 2.0 * 750_000.0 * (0.11 + 0.14 / 3.0) / 12e6).abs() < 1e-6);
    click_button(&dialog, "Export 2 Photos");
    assert!(window_card(&window).is_none(), "Export closes the dialog");
    assert_eq!(
        *library.exports.borrow(),
        [(
            chosen,
            ExportSettings {
                long_edge: Some(1000),
                video_height: None,
                quality: 80,
                metadata: ExportMetadata::WithoutLocation,
                folder: pictures.clone(),
            }
        )]
    );

    // Its progress shows in the notifications; Cancel stops it after the
    // current photo.
    assert!(pill_says(&root, "Exporting 1 of 2"));
    let cancel = pill_button(&root, "Cancel").expect("Cancel");
    cancel.emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(!cancel.is_sensitive());
    assert!(label_shown(&root, "Stopping…"));
    // One export at a time.
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    click_button(
        &window_card(&window).expect("the dialog"),
        "Export 2 Photos",
    );
    assert!(label_shown(
        &root,
        "Another export is under way: wait for it, or cancel it."
    ));
    assert_eq!(library.exports.borrow().len(), 1);

    // Done: what it did, its numbers first, in the notifications until
    // closed, as it left photos out.
    open_gate.send_blocking(()).expect("let the export finish");
    run_for(Duration::from_millis(400));
    let name = pictures.file_name().map_or_else(
        || pictures.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    assert!(pill_says(
        &root,
        &format!(
            "1 photo exported. Copied to {name} in 0.8 s.\n\
             1 could not be read: Input/output error (os error 5).\n\
             Cancelled: the rest was not exported."
        )
    ));
    pill_button(&root, "Close").expect("Close").emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(pill(&root).is_none());

    // From the Share menu, it opens as last used; with the location kept
    // once Settings say so.
    switch_setting(&window, "Remove location", false);
    WidgetExt::activate_action(&window, "selection.export", None).expect("export");
    run_for(Duration::from_millis(50));
    let dialog = window_card(&window).expect("the dialog");
    let form = export_form(&dialog);
    assert_eq!(form.sizes.selected(), 3);
    assert_eq!(form.custom_edge.value(), 1000.0);
    assert_eq!(form.quality.value(), 80.0);
    click_button(&dialog, "Cancel");
    assert!(window_card(&window).is_none());
    assert_eq!(library.exports.borrow().len(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_exports_its_picture_and_videos_are_exported_too() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    let photo = items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;

    // Ctrl+Shift+E opens the dialog there too; Esc closes it.
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    let dialog = window_card(&window).expect("the dialog");
    assert!(button_labelled(&dialog, "Export 1 Photo").is_some());
    // While it shows, the window's other shortcuts wait: the picture is
    // not trashed under it.
    assert!(!press_shortcut(&window, "Delete"));
    assert_eq!(sidebar_count(&root, "Trash"), "");
    activate_escape(window.upcast_ref());
    run_for(Duration::from_millis(50));
    assert!(window_card(&window).is_none());
    assert!(viewer_shown(&root), "Esc closed the panel alone");

    // Its Share menu's "Export to a folder…" exports the picture without
    // any metadata, as Settings say; then, Settings keeping it all, with
    // it.
    let export_from_menu = || {
        click_button(&viewer_widget(&root), "Share");
        let menu = descendants::<gtk::PopoverMenu>(&root)
            .into_iter()
            .find(|menu| menu.is_visible())
            .expect("the Share menu");
        WidgetExt::activate_action(&menu, "viewer-share.export", None).expect("export");
        menu.popdown();
        run_for(Duration::from_millis(50));
        window_card(&window).expect("the dialog")
    };
    switch_setting(&window, "Remove all metadata from exported copies", true);
    let dialog = export_from_menu();
    click_button(&dialog, "Export 1 Photo");
    let exports = library.exports.borrow().clone();
    assert_eq!(exports.len(), 1);
    assert_eq!(exports[0].0, [photo]);
    assert_eq!(exports[0].1.metadata, ExportMetadata::Nothing);
    assert_eq!(exports[0].1.long_edge, Some(2048));
    switch_setting(&window, "Remove all metadata from exported copies", false);
    switch_setting(&window, "Remove location", false);
    let dialog = export_from_menu();
    click_button(&dialog, "Export 1 Photo");
    assert_eq!(
        library.exports.borrow()[1].1.metadata,
        ExportMetadata::Everything
    );
    press_escape(&window);
    assert!(!viewer_shown(&root));

    // A video alone: its size only, "Original" first and chosen, then
    // the standard heights under its 1080.
    let view = shown_timeline(&root);
    let video = view
        .items()
        .iter()
        .position(|item| item.kind != crate::source::MediaKind::Photo)
        .expect("a video");
    click(&view, video, NONE);
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    let dialog = window_card(&window).expect("the dialog");
    assert!(export_list(&dialog, "Original size").is_none());
    assert!(descendants::<gtk::Scale>(&dialog).is_empty());
    let heights = export_list(&dialog, "Original").expect("the videos' sizes");
    assert_eq!(offered(&heights), ["Original", "720p", "480p"]);
    assert_eq!(heights.selected(), 0);
    assert!(!label_shown(&dialog, "on the long edge,\nnever enlarged"));
    assert!(label_shown(&dialog, "Originals 100.0\u{a0}MB"));
    assert_eq!(export_bar(&dialog), ("100.0\u{a0}MB".to_owned(), 1.0));
    heights.set_selected(1);
    let (copies, fraction) = export_bar(&dialog);
    assert_eq!(copies, "44.4\u{a0}MB");
    assert!((fraction - 4.0 / 9.0).abs() < 1e-6);
    click_button(&dialog, "Export 1 Video");
    run_for(Duration::from_millis(400));
    {
        let exports = library.exports.borrow();
        assert_eq!(exports.len(), 3);
        assert_eq!(exports[2].0, [view.items()[video].id]);
        assert_eq!(exports[2].1.video_height, Some(720));
    }
    assert!(label_starting(&root, "1 video exported.").is_some());

    // With a photo: both kinds' rows, the height kept from before, and
    // one bar for both.
    click(&view, photos(&view)[0] as usize, CTRL);
    assert!(press_shortcut(&window, "<Shift><Control>e"));
    let dialog = window_card(&window).expect("the dialog");
    assert!(button_labelled(&dialog, "Export 1 Photo and 1 Video").is_some());
    assert!(label_shown(&dialog, "Photo size"));
    let heights = export_list(&dialog, "Original").expect("the videos' sizes");
    assert_eq!(heights.selected(), 1, "720p, as last chosen");
    assert!(label_shown(&dialog, "Originals 106.0\u{a0}MB"));
    assert_eq!(export_bar(&dialog).0, "45.2\u{a0}MB");
    click_button(&dialog, "Cancel");
    assert!(window_card(&window).is_none());
    assert_eq!(library.exports.borrow().len(), 3);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_closed_export_panels_form_is_freed() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, photos(&view)[0] as usize, NONE);
    // Closed by Cancel, then after exporting.
    for export in [false, true] {
        assert!(press_shortcut(&window, "<Shift><Control>e"));
        let dialog = window_card(&window).expect("the dialog");
        let form = export_form(&dialog);
        let button = button_labelled(&dialog, "Cancel").expect("Cancel");
        let (button_ref, sizes_ref) = (button.downgrade(), form.sizes.downgrade());
        if export {
            click_button(&dialog, "Export 1 Photo");
        } else {
            click_button(&dialog, "Cancel");
        }
        drop((dialog, form, button));
        run_for(Duration::from_millis(100));
        assert!(button_ref.upgrade().is_none(), "export: {export}");
        assert!(sizes_ref.upgrade().is_none(), "export: {export}");
    }
    assert_eq!(library.exports.borrow().len(), 1);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The triggers `shortcuts`, sorted.
fn triggers_of(shortcuts: &[gtk::Shortcut]) -> Vec<String> {
    let mut triggers: Vec<String> = shortcuts
        .iter()
        .filter_map(|shortcut| shortcut.trigger())
        .map(|trigger| trigger.to_str().to_string())
        .collect();
    triggers.sort();
    triggers
}

/// The triggers of the table's rows in `scopes`, sorted.
fn table_triggers(scopes: &[Scope]) -> Vec<String> {
    let mut triggers: Vec<String> = shortcuts::all()
        .filter(|shortcut| scopes.contains(&shortcut.command.scope()))
        .map(|shortcut| {
            shortcuts::trigger(shortcut.keys)
                .expect("valid keys")
                .to_str()
                .to_string()
        })
        .collect();
    triggers.sort();
    triggers
}

#[gtk::test]
fn the_shortcuts_listed_are_exactly_the_ones_registered() {
    // The table itself: every key is one GTK reads, and no command or key
    // comes twice.
    let mut commands = Vec::new();
    let mut keys = Vec::new();
    for shortcut in shortcuts::all() {
        assert!(
            !commands.contains(&shortcut.command),
            "{:?}",
            shortcut.command
        );
        commands.push(shortcut.command);
        for key in shortcut.keys {
            assert!(gtk::accelerator_parse(*key).is_some(), "{key}");
            assert!(!keys.contains(key), "{key}");
            keys.push(*key);
        }
    }

    let items = generate_items(20, 7);
    let (window, root) = people_window(Rc::new(FakePeople::new(&items)));
    let mut timelines = 0;
    let mut viewers = 0;
    let mut sidebars = 0;
    for widget in descendants::<gtk::Widget>(&root) {
        let own = own_shortcuts(&widget);
        if own.is_empty() {
            continue;
        }
        let registered = triggers_of(&own);
        if widget == root {
            assert_eq!(
                registered,
                table_triggers(&[Scope::Window, Scope::WindowAfterFocus])
            );
        } else if widget.is::<TimelineView>() {
            timelines += 1;
            assert_eq!(registered, table_triggers(&[Scope::Timeline, Scope::Menu]));
        } else if widget
            .downcast_ref::<gtk::ListBox>()
            .is_some_and(|list| list.has_css_class("sidebar-list"))
        {
            // The menu of the row with the focus.
            sidebars += 1;
            assert_eq!(registered, table_triggers(&[Scope::Menu]));
        } else if widget.is::<crate::glass::GlassFrame>() {
            viewers += 1;
            assert_eq!(registered, table_triggers(&[Scope::Viewer]));
        } else if widget.type_().name() == "GtkModelButton" {
            // A menu entry's key, which the table gives.
            for trigger in registered {
                assert!(
                    table_triggers(&[Scope::Window]).contains(&trigger),
                    "{trigger}"
                );
            }
        } else {
            assert!(
                registered.is_empty(),
                "{} has keys outside the table: {registered:?}",
                widget.type_().name()
            );
        }
    }
    // Photos, the collections, a person's photos and the files to
    // import; one viewer.
    assert_eq!(timelines, 4);
    assert_eq!(viewers, 1);
    assert_eq!(sidebars, 1);

    // The window's keys come before the widget with the focus, except
    // Esc, which an open menu takes first.
    let controllers = window.observe_controllers();
    for controller in controllers
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
        .filter(|controller| controller.name().is_none())
    {
        let escape = controller
            .item(0)
            .and_downcast::<gtk::Shortcut>()
            .and_then(|shortcut| shortcut.trigger())
            .is_some_and(|trigger| trigger.to_str() == "Escape");
        let phase = if escape {
            gtk::PropagationPhase::Bubble
        } else {
            gtk::PropagationPhase::Capture
        };
        assert_eq!(controller.propagation_phase(), phase);
    }
    window.close();
    run_for(Duration::from_millis(50));
}

/// The "Keyboard Shortcuts" window shown over `parent`.
fn shortcuts_window(parent: &gtk::ApplicationWindow) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.is_visible()
                && window.title().as_deref() == Some("Keyboard Shortcuts")
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        })
}

#[gtk::test]
fn ctrl_question_lists_every_shortcut_and_esc_closes_the_list() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    assert!(press_shortcut(&window, "<Control>question"));
    let list = shortcuts_window(&window).expect("the list");
    let list_root = list.clone().upcast::<gtk::Widget>();
    for section in shortcuts::SECTIONS {
        assert!(label_shown(&list_root, section.title), "{}", section.title);
        for shortcut in section.shortcuts {
            assert!(
                label_shown(&list_root, shortcut.title),
                "{}",
                shortcut.title
            );
        }
    }
    for key in ["Ctrl+?", "Shift+Ctrl+D", "Escape", "Page Up"] {
        assert!(label_shown(&list_root, key), "{key}");
    }
    let list_ref = list.downgrade();
    assert!(press_own_shortcut(&list_root, "Escape"));
    drop((list, list_root));
    run_for(Duration::from_millis(100));
    assert!(list_ref.upgrade().is_none(), "closed and freed");

    // The main menu opens it too.
    assert!(main_menu(&root).contains(&"Keyboard Shortcuts".to_owned()));
    WidgetExt::activate_action(&window, "win.shortcuts", None).expect("the menu's entry");
    run_for(Duration::from_millis(50));
    shortcuts_window(&window).expect("the list").close();
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn about_credits_the_licence_and_the_place_names() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    assert!(main_menu(&root).contains(&"About Glister".to_owned()));
    WidgetExt::activate_action(&window, "win.about", None).expect("the menu's entry");
    run_for(Duration::from_millis(100));
    let about = settings_shown(&window).expect("Settings, on About");
    let shown: Vec<String> = descendants::<gtk::Label>(about.upcast_ref())
        .into_iter()
        .filter(|label| label.is_drawable())
        .map(|label| label.label().to_string())
        .collect();
    for credit in [
        "GNU General Public License",
        "Reduced to names, regions and countries and converted to Glister's index.",
        "https://www.geonames.org/",
        "https://creativecommons.org/licenses/by/4.0/",
    ] {
        assert!(shown.iter().any(|label| label.contains(credit)), "{credit}");
    }
    about.close();
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_new_shortcuts_reach_the_settings_sidebar_menu_and_selection() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let view = shown_timeline(&root);

    assert!(press_shortcut(&window, "<Control>a"));
    assert_eq!(selected(&view).len(), view.items().len());
    assert!(press_shortcut(&window, "<Shift><Control>a"));
    assert!(selected(&view).is_empty());
    assert!(
        !press_shortcut(&window, "<Shift><Control>a"),
        "nothing selected"
    );

    let sidebar = descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|toggle| toggle.tooltip_text().as_deref() == Some("Sidebar"))
        .expect("the sidebar toggle");
    assert!(press_shortcut(&window, "F9"));
    assert!(!sidebar.is_active());
    assert!(press_shortcut(&window, "F9"));
    assert!(sidebar.is_active());

    assert!(press_shortcut(&window, "F10"));
    assert!(
        descendants::<gtk::PopoverMenu>(&root)
            .iter()
            .any(|menu| menu.is_visible()),
        "the main menu"
    );
    press_escape(&window);

    assert!(press_shortcut(&window, "<Control>comma"));
    run_for(Duration::from_millis(100));
    let settings = settings_shown(&window)
        .expect("Settings")
        .upcast::<gtk::Widget>();
    press_escape_in_settings(&settings);
    assert!(settings_shown(&window).is_none());
    assert_eq!(header_title(&root), "Photos");

    // Over the viewer, which hides them, the main menu's and the sidebar's
    // keys do nothing.
    open_first_photo(&root);
    assert!(!press_shortcut(&window, "F9"));
    assert!(!press_shortcut(&window, "<Control>comma"));
    press_escape(&window);

    assert!(press_shortcut(&window, "<Control>q"));
    assert!(!window.is_visible());
    run_for(Duration::from_millis(50));
}

/// The viewer, laid over the window's content.
fn viewer_widget(root: &gtk::Widget) -> gtk::Widget {
    descendants::<gtk::Widget>(root)
        .into_iter()
        .find(|widget| widget.has_css_class("viewer"))
        .expect("the viewer")
}

/// The viewer's title, shown or not: when the item it shows was captured.
fn viewer_title(root: &gtk::Widget) -> String {
    descendants::<gtk::Label>(&viewer_widget(root))
        .into_iter()
        .find(|label| label.has_css_class("header-title"))
        .expect("the viewer's title")
        .label()
        .to_string()
}

#[gtk::test]
fn the_viewers_keys_move_through_the_pictures() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    open_first_photo(&root);
    let frame = descendants::<crate::glass::GlassFrame>(&root)
        .into_iter()
        .find(|frame| !own_shortcuts(frame.upcast_ref()).is_empty())
        .expect("the viewer")
        .upcast::<gtk::Widget>();
    let first = viewer_title(&root);
    assert!(press_own_shortcut(&frame, "Right|Page_Down"));
    run_for(Duration::from_millis(50));
    let second = viewer_title(&root);
    assert_ne!(second, first);
    assert!(press_own_shortcut(&frame, "End"));
    run_for(Duration::from_millis(50));
    assert_ne!(viewer_title(&root), second);
    assert!(press_own_shortcut(&frame, "Home"));
    run_for(Duration::from_millis(50));
    assert_eq!(viewer_title(&root), first);
    assert!(press_own_shortcut(&frame, "Right|Page_Down"));
    assert!(press_own_shortcut(&frame, "Left|Page_Up"));
    run_for(Duration::from_millis(50));
    assert_eq!(viewer_title(&root), first);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The viewer's title for `item`.
fn title_of(item: &TimelineItem) -> String {
    let captured = item.captured_at.civil();
    format!(
        "{} · {}",
        crate::format::short_date(captured),
        crate::format::time_of_day(captured)
    )
}

/// Runs the viewer's shortcut for `trigger`, as its picture with the
/// focus would: whether the viewer took it.
fn press_in_viewer(root: &gtk::Widget, trigger: &str) -> bool {
    let taken = press_own_shortcut(&viewer_widget(root), trigger);
    run_for(Duration::from_millis(50));
    taken
}

/// Past a slideshow's interval.
const PAST_INTERVAL: Duration = Duration::from_millis(4500);

#[gtk::test]
fn f5_plays_the_selection_full_screen_until_esc() {
    assert_eq!(
        crate::slideshow::INTERVAL + Duration::from_millis(500),
        PAST_INTERVAL
    );
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let chosen = [photos[0], photos[2], photos[4]].map(|index| index as usize);
    let titles: Vec<String> = chosen
        .iter()
        .map(|&index| title_of(&view.items()[index]))
        .collect();
    assert!(titles[0] != titles[1] && titles[1] != titles[2] && titles[0] != titles[2]);
    click(&view, chosen[0], NONE);
    click(&view, chosen[1], CTRL);
    click(&view, chosen[2], CTRL);

    // F5 plays the selection from its first picture, keeping the screen
    // awake, with the controls instead of the header.
    assert!(press_shortcut(&window, "F5"));
    run_for(Duration::from_millis(200));
    assert!(viewer_shown(&root));
    assert_eq!(viewer_title(&root), titles[0]);
    assert_eq!(crate::slideshow::keeping_awake(), 1);
    assert!(button_labelled(&root, "Pause (Space)").is_some());
    assert!(button_labelled(&root, "Slideshow").is_none(), "no header");

    // After the interval, the next picture.
    run_for(PAST_INTERVAL);
    assert_eq!(viewer_title(&root), titles[1]);

    // Space pauses: it stays.
    assert!(press_in_viewer(&root, "space"));
    assert!(button_labelled(&root, "Play (Space)").is_some());
    run_for(PAST_INTERVAL);
    assert_eq!(viewer_title(&root), titles[1]);

    // The arrows move, round past either end.
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert_eq!(viewer_title(&root), titles[2]);
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert_eq!(viewer_title(&root), titles[0]);
    assert!(press_in_viewer(&root, "Left|Page_Up"));
    assert_eq!(viewer_title(&root), titles[2]);

    // Esc ends it, back to the timeline and its selection; the screen
    // may blank again.
    press_escape(&window);
    assert!(!viewer_shown(&root));
    assert_eq!(crate::slideshow::keeping_awake(), 0);
    let mut chosen = chosen.to_vec();
    chosen.sort_unstable();
    assert_eq!(selected(&view), chosen);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_lone_slideshow_item_whose_picture_fails_is_not_asked_for_again_and_again() {
    let library = Rc::new(SmallLibrary::new(generate_items(1, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    shown_timeline(&root);
    assert!(press_shortcut(&window, "F5"));
    run_for(Duration::from_millis(500));
    assert!(viewer_shown(&root));
    // Every picture fails here: the item is asked for once or twice, not
    // again as its own neighbour after each failure.
    assert!(
        library.picture_requests.get() <= 2,
        "{} requests",
        library.picture_requests.get()
    );
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn an_albums_slideshow_plays_in_its_order_and_the_trash_never_plays() {
    let items = items_without_favourites(20);
    let held: Vec<ItemId> = items
        .iter()
        .filter(|item| item.kind == crate::source::MediaKind::Photo)
        .map(|item| item.id)
        .take(4)
        .collect();
    let library = Rc::new(SmallLibrary::new(items));
    // Added out of order: the album shows them in its own.
    library
        .albums
        .create("Trip".to_owned(), held.iter().rev().copied().collect());
    let (window, root) = small_window(Rc::clone(&library));

    // One of them goes to the Trash.
    let view = shown_timeline(&root);
    let gone = ids_of(&view)
        .iter()
        .position(|id| *id == held[3])
        .expect("the photo");
    click(&view, gone, NONE);
    assert!(press_shortcut(&window, "Delete"));
    choose_in_sidebar(&root, "Trip");
    let album = shown_timeline(&root);
    let titles: Vec<String> = album.items().iter().map(title_of).collect();
    assert_eq!(titles.len(), 3);
    assert!(titles[0] != titles[1] && titles[1] != titles[2] && titles[0] != titles[2]);

    // Without a selection, F5 plays the whole album, in its order.
    assert!(press_shortcut(&window, "F5"));
    run_for(Duration::from_millis(200));
    assert_eq!(viewer_title(&root), titles[0]);
    for title in [&titles[1], &titles[2], &titles[0]] {
        assert!(press_in_viewer(&root, "Right|Page_Down"));
        assert_eq!(&viewer_title(&root), title);
    }
    press_escape(&window);
    assert!(!viewer_shown(&root));

    // One picture selected: the album plays from it.
    click(&album, 1, NONE);
    assert!(press_shortcut(&window, "F5"));
    run_for(Duration::from_millis(200));
    assert_eq!(viewer_title(&root), titles[1]);
    press_escape(&window);
    assert!(!viewer_shown(&root));

    // The viewer's Slideshow plays from its picture; Esc goes back to the
    // viewer, then out.
    album.emit_by_name::<()>("item-activated", &[&2u32]);
    run_for(Duration::from_millis(100));
    header_button(&root, "Slideshow")
        .expect("the viewer's Slideshow")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(crate::slideshow::keeping_awake(), 1);
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert_eq!(viewer_title(&root), titles[0]);
    press_escape(&window);
    assert!(viewer_shown(&root), "back to the viewer");
    assert_eq!(crate::slideshow::keeping_awake(), 0);
    assert_eq!(viewer_title(&root), titles[0]);
    assert!(!press_in_viewer(&root, "space"));
    press_escape(&window);
    assert!(!viewer_shown(&root));

    // The Trash's items never play, from its page or its viewer.
    choose_in_sidebar(&root, "Trash");
    assert!(!press_shortcut(&window, "F5"));
    assert!(!viewer_shown(&root));
    shown_timeline(&root).emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    assert!(header_button(&root, "Slideshow").is_none());
    assert!(!press_shortcut(&window, "F5"));
    assert_eq!(crate::slideshow::keeping_awake(), 0);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_slideshow_waiting_for_a_picture_that_leaves_waits_for_the_next_one() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let chosen = &photos(&view)[..4];
    let items = view.items();
    let titles: Vec<String> = chosen
        .iter()
        .map(|&index| title_of(&items[index as usize]))
        .collect();
    let second = items[chosen[1] as usize].id;
    let third = items[chosen[2] as usize].id;

    // The second goes to the Trash and comes back: redo takes it again.
    click(&view, chosen[1] as usize, NONE);
    assert!(press_shortcut(&window, "Delete"));
    assert!(press_shortcut(&window, "<Control>z"));
    let view = shown_timeline(&root);
    let at = |id: ItemId| ids_of(&view).iter().position(|known| *known == id);
    for (position, &index) in chosen.iter().enumerate() {
        let index = at(items[index as usize].id).expect("in the timeline");
        click(&view, index, if position == 0 { NONE } else { CTRL });
    }

    // The second's and third's pictures take their time: after the
    // interval, the slideshow waits for the second's.
    let (release, gate) = async_channel::unbounded::<()>();
    library
        .picture_gate
        .replace(Some((vec![second, third], gate)));
    assert!(press_shortcut(&window, "F5"));
    run_for(PAST_INTERVAL);
    assert_eq!(viewer_title(&root), titles[0]);

    // It leaves: the slideshow waits for the third's, then shows it.
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::MoveToTrash(vec![second]))
    );
    drop(release);
    run_for(Duration::from_millis(200));
    assert_eq!(viewer_title(&root), titles[2]);
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewers_slideshow_button_gives_the_picture_the_keys() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(generate_items(20, 7))));
    let view = shown_timeline(&root);
    view.emit_by_name::<()>("item-activated", &[&photos(&view)[0]]);
    run_for(Duration::from_millis(100));
    let button = header_button(&root, "Slideshow").expect("the viewer's Slideshow");
    assert!(button.grab_focus(), "as Tab reaches it");
    button.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(
        GtkWindowExt::focus(&window)
            .is_some_and(|focus| focus.is::<crate::picture_view::PictureView>())
    );
    assert!(press_in_viewer(&root, "space"), "Space pauses");
    press_escape(&window);
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The sidebar's tag rows, in order: each name with its indentation.
fn sidebar_tags(root: &gtk::Widget) -> Vec<(String, i32)> {
    descendants::<gtk::ListBox>(root)
        .into_iter()
        .find(|list| list.has_css_class("sidebar-list"))
        .map(|list| {
            let mut rows = Vec::new();
            let mut index = 0;
            while let Some(row) = list.row_at_index(index) {
                index += 1;
                if !row.has_css_class("sidebar-tag") {
                    continue;
                }
                // Not the row's: a popover asking for a name may be over it.
                let content = row.child().expect("the row's content");
                let name = descendants::<gtk::Label>(&content)
                    .into_iter()
                    .find(|label| !label.has_css_class("sidebar-count"))
                    .expect("the tag's name");
                let indent = content.margin_start();
                rows.push((name.label().to_string(), indent));
            }
            rows
        })
        .expect("the sidebar")
}

#[gtk::test]
fn a_tag_is_given_listed_renamed_and_deleted_without_its_pictures() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    assert!(label_shown(&root, "No tags yet"));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let ids = [
        view.items()[photos[0] as usize].id,
        view.items()[photos[1] as usize].id,
        view.items()[photos[2] as usize].id,
    ];
    assert!(!press_shortcut(&window, "<Control>t"), "nothing selected");

    // Ctrl+T tags the selection, with a new tag.
    click(&view, photos[0] as usize, NONE);
    click(&view, photos[1] as usize, CTRL);
    assert!(press_shortcut(&window, "<Control>t"));
    answer_popover(&root, "Trip");
    let trip = TagId(1);
    assert_eq!(library.tags.items(trip), ids[..2]);
    assert_eq!(sidebar_tags(&root), [("Trip".to_owned(), 0)]);
    assert_eq!(sidebar_count(&root, "Trip"), "2");
    assert!(!label_shown(&root, "No tags yet"));
    assert!(label_shown(
        &root,
        "Tagged 2 photos with the new tag “Trip”."
    ));

    // Undone, the tag goes; redone, it comes back with its id.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), []);
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), [("Trip".to_owned(), 0)]);
    assert_eq!(library.tags.items(trip), ids[..2]);

    // The header's "Add", "Tag…" finds it, whatever its case.
    click(&view, photos[2] as usize, NONE);
    add_from_header(&root, "Tag…");
    answer_popover(&root, "trip");
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddTag {
            tag: trip,
            items: vec![ids[2]]
        })
    );
    assert!(label_shown(&root, "Tagged 1 photo with “Trip”."));
    assert_eq!(sidebar_count(&root, "Trip"), "3");

    // Its page shows its pictures; one loses the tag.
    choose_in_sidebar(&root, "Trip");
    let tagged = shown_timeline(&root);
    assert_eq!(ids_of(&tagged), ids);
    click(&tagged, 0, NONE);
    let remove = header_button(&root, "Remove tag").expect("Remove tag");
    // In the danger colour, as every action that deletes or takes out.
    assert!(remove.has_css_class("destructive-action"));
    assert!(
        !header_button(&root, "Rename…")
            .expect("Rename")
            .has_css_class("destructive-action")
    );
    remove.emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(ids_of(&tagged), ids[1..]);
    assert!(label_shown(&root, "Removed the tag “Trip” from 1 photo."));

    // A typed name cannot hold the level separator other programs read.
    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    answer_popover(&root, "Day|Night");
    assert!(label_shown(
        &root,
        "A tag name cannot hold “|”, which other programs read as a level."
    ));
    assert_eq!(sidebar_tags(&root), [("Trip".to_owned(), 0)]);

    // Nor a control character, which no sidecar can store.
    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    answer_popover(&root, "Day\u{b}Night");
    assert!(label_shown(
        &root,
        "A tag name cannot hold control characters; the text pasted hides one."
    ));
    assert_eq!(sidebar_tags(&root), [("Trip".to_owned(), 0)]);

    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    answer_popover(&root, "Holiday");
    assert_eq!(sidebar_tags(&root), [("Holiday".to_owned(), 0)]);
    assert!(label_shown(&root, "Holiday"));

    // Deleting asks first, with how many pictures have it, which stay.
    let delete_tag = header_button(&root, "Delete tag…").expect("Delete tag");
    assert!(delete_tag.has_css_class("destructive-action"));
    delete_tag.emit_clicked();
    run_for(Duration::from_millis(100));
    let (dialog, delete) = dialog_button("Delete the tag “Holiday”?", "Delete");
    assert!(label_shown(
        dialog.upcast_ref(),
        "No photo or video is deleted: only the tag itself is lost, and the tags under \
         it. Photos and videos with it, or with a tag under it: 2."
    ));
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::DeleteTag(trip))
    );
    assert_eq!(sidebar_tags(&root), []);
    assert_eq!(shown_timeline(&root), view, "back to Photos");
    assert_eq!(view.item_count(), 20);

    // Undone, it comes back with its pictures.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), [("Holiday".to_owned(), 0)]);
    assert_eq!(library.tags.items(trip), ids[1..]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_tags_suggestions_show_most_alike_first_and_join_it_undoably() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(8)));
    let all: Vec<ItemId> = library.items.iter().map(|item| item.id).collect();
    let cars = library.tags.create("Cars", None, &all[..3]).expect("Cars");
    let (window, root) = small_window(Rc::clone(&library));

    choose_in_sidebar(&root, "Cars");
    header_button(&root, "Find suggestions")
        .expect("Find suggestions")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, "Suggested for “Cars”"));
    assert!(label_shown(&root, "Most alike first"));
    let suggested = shown_timeline(&root);
    // In the source's order, the most alike first, not the timeline's.
    let ranked: Vec<ItemId> = all[3..].iter().rev().copied().collect();
    assert_eq!(ids_of(&suggested), ranked);
    assert!(
        header_button(&root, "Add to tag").is_none(),
        "nothing selected"
    );

    click(&suggested, 0, NONE);
    click(&suggested, 1, CTRL);
    let add = header_button(&root, "Add to tag").expect("Add to tag");
    add.emit_clicked();
    run_for(Duration::from_millis(50));
    let mut tagged = library.tags.items(cars);
    tagged.sort_unstable();
    let mut expected = [&all[..3], &ranked[..2]].concat();
    expected.sort_unstable();
    assert_eq!(tagged, expected);
    assert_eq!(
        ids_of(&suggested),
        ranked[2..],
        "those added leave the suggestions"
    );

    // Undone, they are suggested again; back returns to the tag.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(library.tags.items(cars), all[..3]);
    assert_eq!(ids_of(&suggested), ranked);
    assert!(press_shortcut(&window, "Escape"));
    run_for(Duration::from_millis(50));
    assert!(label_shown(&root, "Cars"));
    assert!(header_button(&root, "Find suggestions").is_some());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn tags_show_as_a_tree_and_the_inspector_lists_a_pictures_tags() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let photo = library
        .items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;
    let places = library.tags.create("Places", None, &[]).expect("Places");
    library
        .tags
        .create("Paris", Some(places), &[photo])
        .expect("Paris");
    library
        .tags
        .create("Family", None, &[photo])
        .expect("Family");
    let (window, root) = small_window(Rc::clone(&library));

    assert_eq!(
        sidebar_tags(&root),
        [
            ("Family".to_owned(), 0),
            ("Places".to_owned(), 0),
            ("Paris".to_owned(), 14)
        ]
    );

    // The viewer's inspector lists the photo's tags, and Ctrl+T adds one
    // there.
    let view = shown_timeline(&root);
    let index = view
        .items()
        .iter()
        .position(|item| item.id == photo)
        .expect("shown");
    view.emit_by_name::<()>("item-activated", &[&(index as u32)]);
    run_for(Duration::from_millis(100));
    descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Information"))
        .expect("the info toggle")
        .set_active(true);
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "Family, Paris"));

    assert!(press_shortcut(&window, "<Control>t"));
    run_for(Duration::from_millis(50));
    // The chooser says where each tag sits.
    let chooser = descendants::<gtk::Popover>(&root)
        .into_iter()
        .find(|popover| popover.is_visible())
        .expect("the chooser");
    assert!(label_shown(chooser.upcast_ref(), "Places"));
    // The header, which it hangs from, stays while it is open.
    run_for(Duration::from_millis(1300));
    assert!(chooser.is_mapped(), "the header hid the chooser");
    answer_popover(&root, "Beach");
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "Beach, Family, Paris"));
    window.close();
    run_for(Duration::from_millis(50));
}

mod video;

/// The header's search field.
fn search_field(root: &gtk::Widget) -> gtk::SearchEntry {
    descendants::<gtk::SearchEntry>(root)
        .into_iter()
        .find(|entry| entry.placeholder_text().as_deref() == Some("Search…"))
        .expect("the search field")
}

/// Types `text` into the search field, as one change, and waits past the
/// pause it leaves for the next key.
fn search_for(root: &gtk::Widget, text: &str) {
    search_field(root).set_text(text);
    run_for(Duration::from_millis(400));
}

/// Presses Esc in `entry`, through GTK's own key binding for it.
fn press_escape_in(entry: &gtk::SearchEntry) -> bool {
    let taken = entry
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
        .flat_map(|controller| {
            (0..controller.n_items())
                .filter_map(|position| controller.item(position).and_downcast::<gtk::Shortcut>())
                .collect::<Vec<_>>()
        })
        .find(|shortcut| {
            shortcut
                .trigger()
                .is_some_and(|trigger| trigger.to_str() == "Escape")
        })
        .and_then(|shortcut| shortcut.action())
        .expect("the field's Esc")
        .activate(gtk::ShortcutActionFlags::empty(), entry, None);
    run_for(Duration::from_millis(300));
    taken
}

#[gtk::test]
fn typing_a_search_shows_what_it_finds_and_emptying_it_goes_back() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(40)));
    let in_paris: Vec<ItemId> = library
        .items
        .iter()
        .step_by(5)
        .map(|item| item.id)
        .collect();
    let places = library.tags.create("Places", None, &[]).expect("Places");
    library
        .tags
        .create("Paris", Some(places), &in_paris)
        .expect("Paris");
    let on_holiday: Vec<ItemId> = library.items[1..4].iter().map(|item| item.id).collect();
    library
        .albums
        .create("Holidays".to_owned(), on_holiday.clone());
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Holidays");
    assert_eq!(header_title(&root), "Holidays");

    // A tag finds its pictures, in the timeline's order, and so does the
    // tag above it.
    search_for(&root, "paris");
    assert_eq!(header_title(&root), "Search");
    assert_eq!(ids_of(&shown_timeline(&root)), in_paris);
    search_for(&root, "PLACES");
    assert_eq!(ids_of(&shown_timeline(&root)), in_paris);
    // An album's name, a year, and every word at once.
    search_for(&root, "holi");
    assert_eq!(ids_of(&shown_timeline(&root)), on_holiday);
    let year = library.items[0].captured_at.civil().year;
    let that_year: Vec<ItemId> = library
        .items
        .iter()
        .filter(|item| item.dated && item.captured_at.civil().year == year)
        .map(|item| item.id)
        .collect();
    search_for(&root, &year.to_string());
    assert_eq!(ids_of(&shown_timeline(&root)), that_year);
    search_for(&root, &format!("{year} paris"));
    assert_eq!(
        ids_of(&shown_timeline(&root)),
        that_year
            .iter()
            .copied()
            .filter(|id| in_paris.contains(id))
            .collect::<Vec<_>>()
    );
    // Finding nothing says what search looks at.
    search_for(&root, "nothing-like-this");
    assert!(label_shown(&root, "Nothing found"));

    // The viewer opened from the results comes back to them.
    search_for(&root, "paris");
    open_first_photo(&root);
    press_escape(&window);
    assert_eq!(header_title(&root), "Search");
    assert_eq!(search_field(&root).text(), "paris");

    // An empty field goes back to the page searched from.
    search_for(&root, "");
    assert_eq!(header_title(&root), "Holidays");
    assert_eq!(ids_of(&shown_timeline(&root)), on_holiday);

    // Going elsewhere from the results leaves the search behind.
    search_for(&root, "paris");
    choose_in_sidebar(&root, "Photos");
    assert_eq!(header_title(&root), "Photos");
    assert_eq!(search_field(&root).text(), "");
    assert_eq!(
        library.searches.borrow().last().map(String::as_str),
        Some("paris")
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn esc_in_the_search_field_empties_it_then_goes_back_as_elsewhere() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let all: Vec<ItemId> = library.items.iter().map(|item| item.id).collect();
    library.tags.create("Cars", None, &all[..3]).expect("Cars");
    let (window, root) = small_window(Rc::clone(&library));
    // A page with somewhere to go back to: a tag's suggestions.
    choose_in_sidebar(&root, "Cars");
    header_button(&root, "Find suggestions")
        .expect("the tag's suggestions")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let suggestions = header_title(&root);
    let field = search_field(&root);
    search_for(&root, "photo");
    assert_eq!(header_title(&root), "Search");
    assert!(!ids_of(&shown_timeline(&root)).is_empty());

    assert!(press_escape_in(&field));
    assert_eq!(field.text(), "");
    assert_eq!(header_title(&root), suggestions);

    // Once empty, Esc closes it, and the page takes the keys again.
    let (_, button) = search_slot(&root);
    assert!(field.is_drawable());
    assert!(press_escape_in(&field));
    assert!(!field.is_drawable() && button.is_drawable());
    assert_eq!(header_title(&root), suggestions);
    // Closed, Esc goes back as elsewhere.
    assert!(press_escape_in(&field));
    assert_eq!(header_title(&root), "Cars");
    assert_eq!(
        GtkWindowExt::focus(&window),
        Some(shown_timeline(&root).upcast::<gtk::Widget>())
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_f_puts_the_keys_in_the_search_field() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(items_without_favourites(20))));
    let field = search_field(&root);
    let (_, button) = search_slot(&root);
    // Closed, only its button shows.
    assert!(!field.is_drawable() && button.is_drawable());
    assert!(press_shortcut(&window, "<Control>f"));
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable() && field.ancestor(gtk::Popover::static_type()).is_none());
    assert!(
        GtkWindowExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&field)),
        "the field has the keys"
    );
    // The button closes it again.
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(!field.is_drawable() && button.is_drawable());
    // And opens it.
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable());
    assert!(
        GtkWindowExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&field)),
        "the field has the keys"
    );
    press_escape_in(&field);

    // Over the viewer, which hides the header, it does nothing.
    open_first_photo(&root);
    assert!(!press_shortcut(&window, "<Control>f"));
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

/// The search field's slot in the header, and its search button.
fn search_slot(root: &gtk::Widget) -> (gtk::Widget, gtk::ToggleButton) {
    let slot = search_field(root)
        .ancestor(crate::search_field::SearchField::static_type())
        .expect("the field's slot");
    let button = descendants::<gtk::ToggleButton>(&slot)
        .into_iter()
        .find(|button| button.icon_name().as_deref() == Some("system-search-symbolic"))
        .expect("the search button");
    (slot, button)
}

#[gtk::test]
fn a_query_left_in_a_closed_popover_comes_back_with_the_button() {
    let (window, root) = small_window(Rc::new(SmallLibrary::new(items_without_favourites(20))));
    let (_, button) = search_slot(&root);
    let field = search_field(&root);
    // A selection leaves no room for the field in place: it opens in a
    // popover.
    let select_first = || {
        let view = shown_timeline(&root);
        click(&view, photos(&view)[0] as usize, NONE);
        run_for(Duration::from_millis(300));
    };
    select_first();
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(field.ancestor(gtk::Popover::static_type()).is_some());
    search_for(&root, "photo");
    assert_eq!(header_title(&root), "Search");

    // A click outside closes the popover; the query stays, out of sight
    // while a found photo is selected.
    field
        .ancestor(gtk::Popover::static_type())
        .and_downcast::<gtk::Popover>()
        .expect("the popover")
        .popdown();
    select_first();
    assert!(!field.is_drawable() && button.is_active());
    assert_eq!(field.text(), "photo");

    // The button shows it again, query intact.
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable() && field.ancestor(gtk::Popover::static_type()).is_some());
    assert!(button.is_active());
    assert_eq!(field.text(), "photo");
    assert_eq!(header_title(&root), "Search");

    // Shown, the button closes it.
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(!field.is_drawable() && !button.is_active());
    assert_eq!(field.text(), "");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_narrow_header_opens_the_search_field_under_its_button_or_shows_nothing() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    // Wide enough for the selection's actions beside the header's
    // controls, the rotate and crop buttons included.
    window.set_default_size(1100, 700);
    run_for(Duration::from_millis(300));
    let view = shown_timeline(&root);
    let (slot, button) = search_slot(&root);
    // The search adds nothing to the window's minimum width, with or
    // without a selection.
    let minimum = || window.measure(gtk::Orientation::Horizontal, -1).0;
    let minimum_without_search = || {
        slot.set_visible(false);
        let width = minimum();
        slot.set_visible(true);
        width
    };
    assert_eq!(minimum(), minimum_without_search());
    let width = window.width();
    let photo = photos(&view)[0] as usize;
    click(&view, photo, NONE);
    run_for(Duration::from_millis(50));
    assert_eq!(minimum(), minimum_without_search());
    assert_eq!(
        window.width(),
        width,
        "the selection does not widen the window"
    );

    // At 1,100 px, the closed field shows only its button.
    let field = search_field(&root);
    assert!(!field.is_drawable() && button.is_drawable());
    // At the narrowest, the selection's actions leave too little: nothing
    // shows.
    window.set_default_size(960, 700);
    run_for(Duration::from_millis(300));
    assert!(!field.is_drawable() && !button.is_drawable());
    window.set_default_size(1100, 700);
    run_for(Duration::from_millis(300));
    assert!(!field.is_drawable() && button.is_drawable());

    // Ctrl+F opens the field under it, with the keys.
    assert!(press_shortcut(&window, "<Control>f"));
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable());
    assert!(field.ancestor(gtk::Popover::static_type()).is_some());
    assert!(
        GtkWindowExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&field)),
        "the field has the keys"
    );
    search_for(&root, "photo");
    assert_eq!(header_title(&root), "Search");
    // Esc empties it, then closes it back to the button.
    assert!(press_escape_in(&field));
    assert_eq!(field.text(), "");
    assert_eq!(header_title(&root), "Photos");
    assert!(field.is_drawable());
    assert!(press_escape_in(&field));
    assert!(field.ancestor(gtk::Popover::static_type()).is_none());
    assert!(field.is_ancestor(&slot));
    assert!(!field.is_drawable() && button.is_drawable());
    // The button opens the same field.
    button.emit_clicked();
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable() && field.ancestor(gtk::Popover::static_type()).is_some());
    assert!(press_escape_in(&field));

    // Wide enough, it opens in place, beside its button.
    window.set_default_size(1240, 700);
    run_for(Duration::from_millis(300));
    assert!(press_shortcut(&window, "<Control>f"));
    run_for(Duration::from_millis(300));
    assert!(field.is_drawable() && button.is_drawable());
    assert!(field.ancestor(gtk::Popover::static_type()).is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn background_work_takes_three_stops_and_says_what_each_means() {
    use crate::source::BackgroundUsage;
    let library = Rc::new(SmallLibrary::new(generate_items(4, 7)));
    let (window, _) = small_window(Rc::clone(&library));
    let root = open_settings(&window, Tab::Library);
    let scale = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| {
            scale.is_drawable()
                && scale
                    .parent()
                    .is_some_and(|card| label_shown(&card, "Background resource usage"))
        })
        .expect("the slider");
    assert_eq!(scale.value(), 1.0, "Balanced by default");
    assert!(label_shown(
        &root,
        "Uses 6 of 16 processors, only while they have nothing else to do."
    ));

    scale.set_value(1.8);
    run_for(Duration::from_millis(50));
    assert_eq!(scale.value(), 2.0, "between stops, the nearest");
    assert_eq!(library.background_usage.get(), BackgroundUsage::Aggressive);
    assert!(label_shown(
        &root,
        "Uses 14 of 16 processors, only while they have nothing else to do."
    ));

    scale.set_value(0.0);
    run_for(Duration::from_millis(50));
    assert_eq!(library.background_usage.get(), BackgroundUsage::Innocuous);
    assert!(label_shown(
        &root,
        "Uses 1 of 16 processors, only while they have nothing else to do."
    ));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_device_being_listed_shows_a_spinner_and_no_number() {
    let library = Rc::new(SmallLibrary::new(Vec::new()));
    let (open, gate) = async_channel::bounded(1);
    library.scan_gate.replace(Some(gate));
    let notifications = crate::notifications::Notifications::new();
    let page = crate::folder_import_page::FolderImportPage::new(library.clone(), &notifications, 0);
    let page_root: gtk::Widget = page.widget.clone().upcast();
    let pill: gtk::Widget = notifications.widget.clone().upcast();
    let spinning = |root: &gtk::Widget| {
        descendants::<gtk::Spinner>(root)
            .iter()
            .any(|spinner| spinner.is_visible() && spinner.is_spinning())
    };
    let said = |root: &gtk::Widget| {
        descendants::<gtk::Label>(root)
            .iter()
            .filter(|label| label.is_visible())
            .map(|label| label.label().to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    };

    assert!(page.scan(
        ImportFrom::Device {
            name: "Pixel 9 Pro".to_owned(),
            uri: "mtp://Google_Pixel_9_Pro_1A2B3C/".to_owned(),
            all: false,
        },
        None,
    ));
    run_for(Duration::from_millis(50));
    // Listed so far: 3, which it does not say, nor anything else partial.
    for root in [&page_root, &pill] {
        assert!(spinning(root));
        let text = said(root);
        assert!(
            text.contains("Listing the photos and videos on Pixel 9 Pro…"),
            "{text}"
        );
        assert!(text.contains("This can take a few minutes."), "{text}");
        assert!(!text.contains('3') && !text.contains("found"), "{text}");
    }

    // Once listed, it says how far comparing is, and then what it found.
    open.send_blocking(()).expect("the gate");
    run_for(Duration::from_millis(50));
    assert!(!spinning(&page_root));
    assert!(!said(&page_root).contains("Listing"));
}

#[gtk::test]
fn a_device_that_left_files_unread_offers_to_check_them_all() {
    let mut library = SmallLibrary::new(Vec::new());
    library.folder_scan = FolderScan {
        files: vec![ScannedFile {
            kind: crate::source::MediaKind::Photo,
            modified: Some(LocalDateTime(1_700_000_000)),
            bytes: 2_000_000,
        }],
        imported_before: 1_200,
        ..FolderScan::default()
    };
    let library = Rc::new(library);
    let page = crate::folder_import_page::FolderImportPage::new(
        library.clone(),
        &crate::notifications::Notifications::new(),
        0,
    );
    let check_all = || {
        page.header_items()
            .into_iter()
            .find_map(|item| match item {
                crate::header_actions::HeaderItem::Button(button)
                    if button.label().as_deref() == Some("Check All Files") =>
                {
                    Some(button)
                }
                _ => None,
            })
            .expect("Check All Files")
    };
    assert!(!check_all().is_visible());

    assert!(page.scan(
        ImportFrom::Device {
            name: "Pixel 9 Pro".to_owned(),
            uri: "mtp://Google_Pixel_9_Pro_1A2B3C/".to_owned(),
            all: false,
        },
        None,
    ));
    run_for(Duration::from_millis(100));
    // The device holds them too.
    assert_eq!(page.title(), "Pixel 9 Pro (1,201 photos and videos)");
    assert!(check_all().is_visible());

    check_all().emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.devices_read.borrow(), [false, true]);
}

#[gtk::test]
fn files_dropped_are_listed_to_import_and_glisters_own_are_not_pasted() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));

    // What Glister copied is in the library already: Ctrl+V leaves it.
    click(&shown_timeline(&root), 2, NONE);
    assert!(press_shortcut(&window, "<Control>c"));
    assert!(window.clipboard().is_local());
    assert!(!press_shortcut(&window, "<Control>v"));
    assert_eq!(header_title(&root), "Photos");
    assert!(library.scanned.borrow().is_empty());

    // Files dropped from another application are read and listed; none
    // is imported before the import button is clicked.
    let dropped = [
        PathBuf::from("/home/user/Downloads/IMG_1.jpg"),
        PathBuf::from("/home/user/Downloads/trip"),
    ];
    let files = gdk::FileList::from_array(&dropped.clone().map(gtk::gio::File::for_path));
    let target = window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
        .expect("the window's drop target");
    assert!(
        target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &10.0, &10.0])
    );
    run_for(Duration::from_millis(100));
    assert!(header_title(&root).starts_with("IMG_1.jpg and 1 more"));
    assert_eq!(*library.scanned.borrow(), dropped);
    assert!(library.chosen.borrow().is_empty());
    window.close();
}

/// The item the test library's import stores for the new file numbered
/// `index`.
fn imported_item(index: u32) -> ItemId {
    ItemId(9_000 + u64::from(index))
}

/// Drops `files`, from another application, on the sidebar's row named
/// `name`: whether it took them.
fn drop_on_sidebar_row(root: &gtk::Widget, name: &str, files: &[PathBuf]) -> bool {
    let row = descendants::<gtk::ListBoxRow>(root)
        .into_iter()
        .find(|row| {
            row.is_visible()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == name)
        })
        .expect("the row");
    let Some(target) = row
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
    else {
        return false;
    };
    let files: Vec<_> = files.iter().map(gtk::gio::File::for_path).collect();
    let files = gdk::FileList::from_array(&files);
    let taken =
        target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &10.0, &10.0]);
    run_for(Duration::from_millis(100));
    taken
}

#[gtk::test]
fn files_dropped_on_an_album_or_a_tag_are_imported_into_it() {
    let items = items_without_favourites(20);
    let held = items[3].id;
    let mut library = SmallLibrary::new(items);
    // Two new photos, and one the library holds already.
    library.folder_scan = FolderScan {
        files: vec![
            ScannedFile {
                kind: crate::source::MediaKind::Photo,
                modified: Some(LocalDateTime(1_700_000_000)),
                bytes: 2_000_000,
            };
            2
        ],
        in_library: 1,
        held: vec![held],
        ..FolderScan::default()
    };
    let trip = library.albums.create("Trip".to_owned(), Vec::new());
    library
        .albums
        .create_smart("Summers".to_owned(), "summer".to_owned());
    let cars = library.tags.create("Cars", None, &[]).expect("Cars");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let dropped = [
        PathBuf::from("/home/user/Downloads/IMG_1.jpg"),
        PathBuf::from("/home/user/Downloads/IMG_2.jpg"),
        PathBuf::from("/home/user/Downloads/IMG_3.jpg"),
    ];
    let all = vec![held, imported_item(0), imported_item(1)];

    // Only albums that take pictures by hand, and tags, take files.
    assert!(!drop_on_sidebar_row(&root, "Photos", &dropped));
    assert!(!drop_on_sidebar_row(&root, "Summers", &dropped));
    assert!(library.scanned.borrow().is_empty());

    // On an album: listed as any files dropped, and the title says
    // where they go. Nothing is imported or added before the click.
    assert!(drop_on_sidebar_row(&root, "Trip", &dropped));
    assert_eq!(*library.scanned.borrow(), dropped);
    assert_eq!(
        header_title(&root),
        "For the album “Trip” (3 photos and videos)"
    );
    let import_all = format!(
        "Import All (2 photos, {})",
        crate::format::file_size(4_000_000)
    );
    let import = header_button(&root, &import_all).expect("the import button");
    assert!(library.chosen.borrow().is_empty());
    assert!(library.changes.borrow().is_empty());
    import.emit_clicked();
    run_for(Duration::from_millis(100));
    // The new ones and the one held are added, as one action; the
    // report says so, and Undo takes them out again, not the import.
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddToAlbum {
            album: trip,
            items: all.clone()
        })
    );
    let report = label_starting(&root, "2 photos and videos imported").expect("the report");
    assert!(
        report.contains("Copied in 1.5 s. Added 3 photos and videos to “Trip”."),
        "{report}"
    );
    pill_button(&root, "Undo").expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::RemoveFromAlbum {
            album: trip,
            items: all.clone()
        })
    );

    // On a tag: the same, and they are given the tag.
    assert!(drop_on_sidebar_row(&root, "Cars", &dropped));
    assert_eq!(
        header_title(&root),
        "For the tag “Cars” (3 photos and videos)"
    );
    header_button(&root, &import_all)
        .expect("the import button")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddTag {
            tag: cars,
            items: all.clone()
        })
    );
    let report = label_starting(&root, "2 photos and videos imported").expect("the report");
    assert!(
        report.contains("Tagged 3 photos and videos with “Cars”."),
        "{report}"
    );

    // Files dropped on the window after that go nowhere else.
    let files = gdk::FileList::from_array(&dropped.clone().map(gtk::gio::File::for_path));
    let target = window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
        .expect("the window's drop target");
    assert!(
        target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &10.0, &10.0])
    );
    run_for(Duration::from_millis(100));
    assert!(header_title(&root).starts_with("IMG_1.jpg and 2 more"));
    assert!(header_button(&root, &import_all).is_some());
    window.close();
}

#[gtk::test]
fn files_the_library_holds_dropped_on_an_album_are_added_at_once() {
    let items = items_without_favourites(20);
    let held = vec![items[3].id, items[5].id];
    let mut library = SmallLibrary::new(items);
    library.folder_scan = FolderScan {
        in_library: 2,
        held: held.clone(),
        ..FolderScan::default()
    };
    let trip = library.albums.create("Trip".to_owned(), Vec::new());
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));

    let dropped = [PathBuf::from("/home/user/Downloads/IMG_1.jpg")];
    assert!(drop_on_sidebar_row(&root, "Trip", &dropped));
    // Nothing to import: the page says so, and they are in the album.
    assert!(label_shown(&root, "Nothing new to import."));
    assert!(header_title(&root).starts_with("IMG_1.jpg"));
    assert!(library.chosen.borrow().is_empty());
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddToAlbum {
            album: trip,
            items: held
        })
    );
    assert!(pill_button(&root, "Undo").is_some());
    window.close();
}

#[gtk::test]
fn show_in_library_selects_the_picture_in_photos() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photos = photos(&view);
    let id = view.items()[photos[1] as usize].id;
    click(&view, photos[1] as usize, NONE);
    assert!(press_shortcut(&window, "<Control>d"));
    click(&view, photos[0] as usize, NONE);

    // From Favourites: Photos, the picture alone selected; back returns.
    choose_in_sidebar(&root, "Favourites");
    let favourites = shown_timeline(&root);
    assert_ne!(favourites, view);
    click(&favourites, 0, NONE);
    WidgetExt::activate_action(&window, "selection.show-in-library", None).expect("show");
    run_for(Duration::from_millis(50));
    assert_eq!(shown_timeline(&root), view);
    assert_eq!(selected(&view), [photos[1] as usize]);
    assert_eq!(view.single_selected().map(|(_, item)| item.id), Some(id));
    press_escape(&window);
    press_escape(&window);
    assert_eq!(shown_timeline(&root), favourites);
    window.close();
}

#[gtk::test]
fn the_menu_lists_its_sections_in_order_without_the_faces() {
    let actions = crate::selection_actions::SelectionActions::new(|_| {});
    let menu = &actions.menu;
    let sections: Vec<Vec<String>> = (0..menu.n_items())
        .map(|index| {
            let section = menu
                .item_link(index, gtk::gio::MENU_LINK_SECTION)
                .expect("a section");
            (0..section.n_items())
                .filter_map(|item| {
                    section
                        .item_attribute_value(item, "label", Some(glib::VariantTy::STRING))
                        .and_then(|label| label.get::<String>())
                })
                .collect()
        })
        .collect();
    let expected: [&[&str]; 5] = [
        &[
            "Open",
            "Open with…",
            "Show in folder",
            "Show in library",
            "Show pictures nearby",
            "Slideshow",
            "Select all",
            "Select none",
        ],
        &[
            "Add to favourites",
            "Remove from favourites",
            "Add to album…",
            "Remove from album",
            "Add tag…",
            "Remove tag",
            "Set as event cover",
            "Move to new event",
        ],
        &[
            "Change date…",
            "Set place…",
            "Replace with…",
            "Rebuild thumbnails",
            "Shrink…",
        ],
        &[
            "Copy",
            "Export to a folder…",
            "Send by email…",
            "Print…",
            "Set as wallpaper…",
        ],
        &[
            "Hide",
            "Unhide",
            "Move to Trash",
            "Restore",
            "Delete permanently…",
            "Remove from library…",
        ],
    ];
    assert_eq!(sections, expected);
}
