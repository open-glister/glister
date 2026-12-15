// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The user interface's view of the library: the timeline and the hover
//! card's facts from the library thread, thumbnails from the thumbnail
//! pool, full pictures from the viewer's decoders, and the Shotwell import,
//! favourites, events, albums and the Trash on the library thread. Everything is
//! awaited on the GTK main loop; nothing here blocks it.
//!
//! Once the library is open, after its first timeline, the Trash empties
//! itself of the items trashed 30 days ago or more ([`trash::empty_expired`]).

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

use glister_domain::{
    CaptureTime, GeoPoint, MediaItemId, MediaKind, QuarterTurn, RelativePath, UtcOffset,
};
use glister_face_scanner::Scanner;
use glister_library_store::DeletedTag as StoreDeletedTag;
use glister_library_store::{
    CaptureTimeChange, CaptureTimeState, EditedFacts, EditsState, LibraryStore, LocationChanged,
    LocationState, OrientationChanged, OrientationState, StoreResult, TimelineEntry,
};
use glister_media::{
    Edited, PaddedThumbnail, PoolConfig, Thumbnail, ThumbnailCache, ThumbnailError, ThumbnailPool,
    ThumbnailTicket, video_edit::Edit,
};
use glister_shotwell_import::{ImportOptions, import_shotwell, survey_shotwell};
use glister_ui_gtk::source::{
    Album, AlbumId, Atlas, Colours, Crop, DateChange, DatesChanged, DeletedTag, DuplicateGroup,
    DuplicateRemoval, EditsChanged, EmbeddedVideo, Event, EventId, EventPlacement, EventsChanged,
    ExportFailure, ExportMetadata, ExportProgress, ExportReport, ExportSettings, ExportSize,
    FolderFailure, FolderProgress, FolderReport, FolderScan, FolderScanStep, FoundFiles,
    GridLabels, HeavyItem, ImportFrom, ImportReport, ImportStep, ItemDetails, ItemId, ItemLabels,
    LibraryChange, LibrarySource, LocalDateTime, LocalFuture, Located, NearbyItems, NoThumbnail,
    OrganiseProgress, OrganiseReport, PhotoEditor, PhotoRescaling, PlaceChoice, PlaceMap,
    PlacesChanged, Position, Relinked, RemovedDuplicates, Rotated, ScannedFile, SelectionPlaces,
    ShotwellLibrary, ShotwellSearch, ShrinkProgress, ShrinkReport, StoredDate, StoredEdits,
    StoredEye, StoredOrientation, StoredPlace, Tag, TagId, TagPlacement, TagsMoved, TimelineItem,
    Turn, VideoEdit, VideoRescaling,
};
use gtk::{gdk, gio, glib, prelude::*};

use crate::{
    changed,
    details::{item_details, timeline_item},
    duplicates::{self, Signer},
    editor::{self, Editor},
    export,
    folder_import::{self, Failure, ImportError},
    heavy, heavy_videos, import,
    library::{Indexer, Library, LibraryLock, Opened},
    missing, now_unix, organise,
    people_source::StorePeople,
    photo_edits::{self, EditedPhoto},
    pictures::Pictures,
    places::{self, Namer},
    replace,
    scanned_thumbnails::ScannedThumbnails,
    sidecars::SidecarWriter,
    themes::{self, Describer},
    trash, video_edits,
};

/// How long the timeline waits after a change before it is read again, so
/// that a run of changes (the indexer's batches) costs one reload.
const RELOAD_DELAY: Duration = Duration::from_secs(1);

/// How many places "Set place…" lists for a name typed.
const PLACES_FOUND: usize = 20;

/// When the timeline is read again after a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    /// After a short delay (one second): more changes may follow.
    Soon,
    /// At once: the user changed items and waits to see them move.
    Now,
}

/// What a thumbnail is made from.
pub(crate) struct ThumbnailFile {
    pub(crate) path: PathBuf,
    kind: glister_media::MediaKind,
    aspect_ratio: f32,
    /// The edits made in Shotwell, rendered over the photo, and the
    /// orientation of a photo rotated in Glister.
    pub(crate) edited: Option<Arc<Edited>>,
}

type Outcome = Result<PaddedThumbnail, ThumbnailError>;

/// Who waits for which thumbnail request, by ticket id.
type Waiting = Rc<RefCell<HashMap<u64, async_channel::Sender<Outcome>>>>;

pub struct StoreSource {
    library: Library,
    pool: ThumbnailPool,
    waiting: Waiting,
    pictures: Pictures,
    /// The thumbnail cache, which deleting an item for good empties of it.
    cache: ThumbnailCache,
    /// What each item handed to the interface, in the timeline or the
    /// Trash, is made from, until it is deleted for good.
    files: Rc<RefCell<HashMap<ItemId, ThumbnailFile>>>,
    /// Gets a message when the timeline changed; the indexer holds a
    /// sender once it runs.
    changed: async_channel::Sender<Reload>,
    changes: async_channel::Receiver<Reload>,
    indexer: Indexer,
    /// Names the located items' places, after the indexer and once the
    /// place index is read ([`StoreSource::use_places`]).
    namer: Namer,
    /// What the map draws, once read ([`StoreSource::use_places`]), and
    /// until then where it will arrive.
    atlas: Rc<RefCell<Option<Atlas>>>,
    atlas_read: RefCell<Option<async_channel::Receiver<Atlas>>>,
    /// Describes the photos for tag suggestions, after the indexer and
    /// once the model is known ([`StoreSource::use_themes`]).
    describer: Describer,
    /// Gets a message after each batch of photos signed for Duplicates.
    signed: async_channel::Receiver<()>,
    /// Writes the edited values to the files' sidecars once committed.
    sidecars: SidecarWriter,
    /// Where to look for a Shotwell library, first found first.
    shotwell: Rc<[PathBuf]>,
    /// The first timeline, read from the moment the library opens, until
    /// the interface asks for it.
    first_timeline: RefCell<Option<async_channel::Receiver<TimelineRead>>>,
    /// People's face scanner, once [`StoreSource::people`] started it: an
    /// import that adds items asks it to look for work.
    scanner: RefCell<Weak<Scanner>>,
    /// The folder last read for an import, until it is imported.
    folder_scan: Rc<RefCell<Option<folder_import::Scan>>>,
    /// The new files it holds, by number, for their thumbnails: kept while
    /// they are imported.
    scanned: Rc<RefCell<Vec<folder_import::SourceFile>>>,
    /// What reads their thumbnails, once asked for one.
    scanned_thumbnails: std::cell::OnceCell<ScannedThumbnails>,
    /// The jobs that replace items' files ("Shrink…", videos turned):
    /// what stops each, and its thread, which
    /// [`StoreSource::stop_shrinking`] waits for on quit.
    shrinking: RefCell<Vec<(Arc<AtomicBool>, thread::JoinHandle<()>)>>,
    /// The check for files changed outside Glister, while it runs: what
    /// stops it, and its thread, which [`StoreSource::stop_checking`]
    /// waits for on quit.
    checking: RefCell<Option<(Arc<AtomicBool>, thread::JoinHandle<()>)>>,
}

/// The timeline or the Trash, with what each item's thumbnail is made from.
type TimelineRead = Result<(Vec<TimelineItem>, HashMap<ItemId, ThumbnailFile>), String>;

impl StoreSource {
    /// The library whose database is at `database`, opened (or created)
    /// on its own thread, with thumbnails from `cache`, and a Shotwell
    /// library to import looked for at `shotwell`, first found first. Must
    /// be called on the GTK main thread.
    pub fn open(database: PathBuf, cache: ThumbnailCache, shotwell: Vec<PathBuf>) -> Self {
        Self::opening(Library::open(database, read_timeline), cache, shotwell)
    }

    /// [`Self::open`] with the library's lock, already taken.
    pub fn open_locked(
        lock: LibraryLock,
        database: PathBuf,
        cache: ThumbnailCache,
        shotwell: Vec<PathBuf>,
    ) -> Self {
        Self::opening(
            Library::open_with(lock, database, read_timeline),
            cache,
            shotwell,
        )
    }

    fn opening(
        (library, first_timeline): (Library, async_channel::Receiver<TimelineRead>),
        cache: ThumbnailCache,
        shotwell: Vec<PathBuf>,
    ) -> Self {
        let (pool, results) = ThumbnailPool::new(cache.clone(), PoolConfig::default());
        let waiting = Waiting::default();
        // Hand each finished thumbnail to the request waiting for it, if
        // any: results are matched by ticket id, so a stale one is dropped.
        let deliver_to = Rc::clone(&waiting);
        glib::spawn_future_local(async move {
            while let Ok(result) = results.recv().await {
                let sender = deliver_to.borrow_mut().remove(&result.id);
                if let Some(sender) = sender {
                    let _ = sender.try_send(result.outcome);
                }
            }
        });
        let (changed, changes) = async_channel::unbounded();
        // After the first timeline, so the window never waits for it;
        // under the files lock, as every deletion of files is.
        let (emptying, expired) = (library.clone(), cache.clone());
        drop(on_thread("glister-trash", move || {
            let _files = emptying.lock_files();
            let emptied = emptying.run(move |opened| empty_expired_trash(opened, &expired));
            let _ = emptied.recv_blocking();
        }));
        let sidecars = SidecarWriter::default();
        // Each gets a message after each batch of photos signed.
        let (signer, signed) = async_channel::unbounded();
        let signer = Signer::new(signer, cache.clone());
        let namer = Namer::default();
        let describer = Describer::new(cache.clone());
        Self {
            library,
            pool,
            waiting,
            pictures: Pictures::new(),
            cache,
            files: Rc::default(),
            changed,
            changes,
            indexer: Indexer::new(sidecars.clone(), signer, namer.clone(), describer.clone()),
            namer,
            atlas: Rc::default(),
            atlas_read: RefCell::default(),
            describer,
            signed,
            sidecars,
            shotwell: shotwell.into(),
            first_timeline: RefCell::new(Some(first_timeline)),
            scanner: RefCell::default(),
            folder_scan: Rc::default(),
            scanned: Rc::default(),
            scanned_thumbnails: std::cell::OnceCell::new(),
            shrinking: RefCell::default(),
            checking: RefCell::default(),
        }
    }

    /// Names the located items' places from the place index at `path`,
    /// read on a thread of its own. Without it, places are simply absent
    /// (`crate::places`). The same thread then reads what the map draws,
    /// from the index and the file beside it, for [`Self::atlas`].
    pub fn use_places(&self, path: PathBuf) {
        let (library, namer) = (self.library.clone(), self.namer.clone());
        let read = on_thread("glister-places", move || {
            let loaded = places::load(&path);
            let index = loaded.as_ref().map(|(index, _)| Arc::clone(index));
            if let Some((index, identity)) = loaded {
                let set = library.run(move |opened| opened.store.set_places(index, &identity));
                match set.recv_blocking() {
                    Ok(Ok(())) => namer.request(&library),
                    Ok(Err(error)) => eprintln!("glister: cannot use the place names: {error}"),
                    // The library did not open.
                    Err(_) => {}
                }
            }
            places::atlas(&places::map_beside(&path), index)
        });
        self.atlas_read.replace(Some(read));
    }

    /// Names no more places after the batch under way. Called once the
    /// application has quit: the rest waits for the next start.
    pub fn stop_naming(&self) {
        self.namer.stop();
    }

    /// Describes the photos for tag suggestions with the theme model in
    /// `models`, if it is there.
    pub fn use_themes(&self, models: &std::path::Path) {
        self.describer.use_model(
            models.join(glister_faces::theme::THEME_MODEL_FILE),
            &self.library,
        );
    }

    /// Describes no more photos after the batch under way. Called once the
    /// application has quit: the rest waits for the next start.
    pub fn stop_describing(&self) {
        self.describer.stop();
    }

    /// The library's people, read through the same library thread and
    /// showing the timeline's files; the face scanner uses the models in
    /// `models`.
    pub fn people(&self, database: &std::path::Path, models: Option<PathBuf>) -> StorePeople {
        let people = StorePeople::new(
            self.library.clone(),
            Rc::clone(&self.files),
            database,
            models,
        );
        self.scanner.replace(people.scanner());
        people
    }
}

/// A thumbnail request in flight. Dropping it, because its tile no longer
/// wants it, cancels it.
struct Pending {
    ticket: ThumbnailTicket,
    waiting: Waiting,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.waiting.borrow_mut().remove(&self.ticket.id());
    }
}

/// Deletes for good the items trashed 30 days ago or more, and logs it.
fn empty_expired_trash(opened: &mut Opened, cache: &ThumbnailCache) {
    // A library without a root has no item, so none in the Trash.
    let Some(root) = opened.root.clone() else {
        return;
    };
    let started = Instant::now();
    match trash::empty_expired(&mut opened.store, &root, cache, now_unix()) {
        Ok(emptied) => {
            trash::log("the Trash emptied itself after 30 days", &emptied);
            glister_profiler::profile!(
                "trash: {} expired items deleted in {:.1}ms",
                emptied.deleted.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        Err(error) => eprintln!("glister: {error}"),
    }
}

fn read_timeline(opened: &mut Opened) -> TimelineRead {
    let started = Instant::now();
    // A library gets its root with its first items.
    let Some(root) = opened.root.clone() else {
        return Ok((Vec::new(), HashMap::new()));
    };
    let entries = opened
        .store
        .timeline()
        .map_err(|error| format!("Cannot read the timeline: {error}"))?;
    let edited = photo_edits::read(&opened.store)
        .map_err(|error| format!("Cannot read the edits made in Shotwell: {error}"))?;
    let queried_ms = started.elapsed().as_secs_f64() * 1000.0;
    let read = with_files(&entries, &root, edited);
    glister_profiler::profile!(
        "library: timeline read in {:.1}ms, {queried_ms:.1}ms of it querying",
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(read)
}

/// What the thumbnails and pictures of `ids`, out of the Trash, are made
/// from now: read again once their files were replaced, before the
/// timeline is.
fn files_of(opened: &mut Opened, ids: &[MediaItemId]) -> TimelineRead {
    let Some(root) = opened.root.clone() else {
        return Ok((Vec::new(), HashMap::new()));
    };
    let mut entries = Vec::with_capacity(ids.len());
    let mut edited = HashMap::new();
    for &id in ids {
        let entry = opened.store.timeline_entry(id);
        let Some(entry) = entry.map_err(|error| format!("Cannot read an item: {error}"))? else {
            continue;
        };
        let photo = shown_photo(&opened.store, id)
            .map_err(|error| format!("Cannot read an item's edits: {error}"))?;
        if let (_, Some(photo)) = photo {
            edited.insert(id, photo);
        }
        entries.push(entry);
    }
    Ok(with_files(&entries, &root, edited))
}

fn read_trash(opened: &mut Opened) -> TimelineRead {
    let Some(root) = opened.root.clone() else {
        return Ok((Vec::new(), HashMap::new()));
    };
    let entries = opened
        .store
        .trash()
        .map_err(|error| format!("Cannot read the Trash: {error}"))?;
    let edited = photo_edits::read(&opened.store)
        .map_err(|error| format!("Cannot read the edits made in Shotwell: {error}"))?;
    let replaced: HashSet<ItemId> = opened
        .store
        .replaced_files()
        .map_err(|error| format!("Cannot read the Trash: {error}"))?
        .into_iter()
        .map(item_id)
        .collect();
    let (mut items, files) = with_files(&entries, &root, edited);
    for item in &mut items {
        item.replaced = replaced.contains(&item.id);
    }
    Ok((items, files))
}

/// The interface's items for `entries`, and what their thumbnails are made
/// from, under the library's `root`, the `edited` photos shown edited.
fn with_files(
    entries: &[TimelineEntry],
    root: &Path,
    mut edited: HashMap<MediaItemId, EditedPhoto>,
) -> (Vec<TimelineItem>, HashMap<ItemId, ThumbnailFile>) {
    let mut files = HashMap::with_capacity(entries.len());
    let items = entries
        .iter()
        .map(|entry| {
            let mut item = timeline_item(entry);
            let edited = edited.remove(&entry.id);
            if let Some(aspect_ratio) = edited.as_ref().and_then(|photo| photo.aspect_ratio) {
                item.aspect_ratio = aspect_ratio;
            }
            files.insert(
                item.id,
                ThumbnailFile {
                    path: entry.path.resolve(root),
                    kind: match entry.kind {
                        MediaKind::Photo => glister_media::MediaKind::Photo,
                        MediaKind::Video => glister_media::MediaKind::Video,
                    },
                    aspect_ratio: item.aspect_ratio,
                    edited: edited.map(|photo| photo.edited),
                },
            );
            item
        })
        .collect();
    (items, files)
}

/// Puts `read` among the files the interface's thumbnails are made from.
/// When an item's Shotwell edits changed (a re-import), the thumbnails the
/// interface keeps are forgotten, to be made again with the new edits.
fn install(files: &RefCell<HashMap<ItemId, ThumbnailFile>>, read: HashMap<ItemId, ThumbnailFile>) {
    let mut files = files.borrow_mut();
    let changed = |edited: &HashMap<ItemId, ThumbnailFile>,
                   other: &HashMap<ItemId, ThumbnailFile>| {
        edited
            .iter()
            .filter(|(_, file)| file.edited.is_some())
            .any(|(id, file)| {
                other
                    .get(id)
                    .is_some_and(|known| known.edited != file.edited)
            })
    };
    let edits_changed = changed(&read, &files) || changed(&files, &read);
    files.extend(read);
    if edits_changed {
        glister_ui_gtk::thumbnails::forget_all();
    }
}

/// The first of `candidates` that is a file.
fn find_shotwell(candidates: &[PathBuf]) -> Option<&Path> {
    candidates
        .iter()
        .map(PathBuf::as_path)
        .find(|path| path.is_file())
}

/// Whether there is a Shotwell library, and what it holds.
fn search_shotwell(opened: &Opened, candidates: &[PathBuf]) -> Result<ShotwellSearch, String> {
    let Some(shotwell) = find_shotwell(candidates) else {
        let looked_at = candidates.first().map(|path| path.display().to_string());
        return Ok(ShotwellSearch::NotFound {
            looked_at: looked_at.unwrap_or_default(),
        });
    };
    let survey = survey_shotwell(shotwell)
        .map_err(|error| format!("Cannot read Shotwell's library: {error}"))?;
    Ok(ShotwellSearch::Found(ShotwellLibrary {
        photos: survey.photos,
        videos: survey.videos,
        events: survey.events,
        tags: survey.tags,
        folder: opened
            .root
            .clone()
            .or(survey.common_folder)
            .map(|folder| folder.display().to_string()),
    }))
}

/// Imports the Shotwell library found among `candidates` into the open
/// library, taking the state of Shotwell's database before and after. A
/// library without a root yet takes the deepest folder holding all of
/// Shotwell's pictures.
fn import_found_shotwell(
    opened: &mut Opened,
    candidates: &[PathBuf],
    step: impl Fn(ImportStep),
) -> Result<ImportReport, String> {
    let started = Instant::now();
    let shotwell = find_shotwell(candidates).ok_or("No Shotwell library found.")?;
    let unreadable =
        |error: &dyn std::fmt::Display| format!("Cannot read Shotwell's library: {error}");
    step(ImportStep::Checking);
    let before = import::fingerprint(shotwell).map_err(|error| unreadable(&error))?;
    step(ImportStep::Importing);
    let root = match &opened.root {
        Some(root) => root.clone(),
        None => survey_shotwell(shotwell)
            .map_err(|error| unreadable(&error))?
            .common_folder
            .ok_or("Shotwell's library has no photos or videos.")?,
    };
    let summary = import_shotwell(shotwell, &mut opened.store, &ImportOptions::new(root))
        .map_err(|error| format!("The import failed: {error}"))?;
    opened.root = opened
        .store
        .library_root()
        .map_err(|error| format!("Cannot read the library: {error}"))?;
    step(ImportStep::Verifying);
    let after = import::fingerprint(shotwell).map_err(|error| unreadable(&error))?;
    let added = summary.added;
    Ok(ImportReport {
        added: added.items_added,
        already_there: added.items_already_there,
        outside: summary.skipped_outside_root,
        missing: summary.missing,
        events: added.events_added,
        tags: summary.tags_read,
        elapsed: started.elapsed(),
        shotwell_unchanged: before == after,
    })
}

/// Runs `job` on a thread of its own named `name`: a folder import's
/// reading and copying, or an export, wait on the disks and on the library
/// thread. Its result arrives on the returned channel, which closes
/// without one if the thread could not start.
fn on_thread<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    on_joinable_thread(name, job).0
}

/// [`on_thread`], with the thread to wait for, if it started.
fn on_joinable_thread<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> T + Send + 'static,
) -> (async_channel::Receiver<T>, Option<thread::JoinHandle<()>>) {
    let (reply, result) = async_channel::bounded(1);
    let spawned = thread::Builder::new().name(name.to_owned()).spawn(move || {
        let _ = reply.send_blocking(job());
    });
    match spawned {
        Ok(thread) => (result, Some(thread)),
        Err(error) => {
            eprintln!("glister: cannot start {name}: {error}");
            (result, None)
        }
    }
}

/// What the interface shows of a step of a folder's scan.
fn scan_step(step: folder_import::ScanStep) -> FolderScanStep {
    match step {
        folder_import::ScanStep::Listing { found } => FolderScanStep::Listing {
            found: count(found),
        },
        folder_import::ScanStep::Comparing { done, total } => FolderScanStep::Comparing {
            done: count(done),
            total: count(total),
        },
    }
}

/// What the interface shows of a run of organising: its failures by
/// reason, with the first error of each.
fn organise_report(report: &organise::Report) -> OrganiseReport {
    let reasons = [
        (
            organise::Failure::NotAFile,
            "are not regular files, left where they are",
        ),
        (organise::Failure::Write, "could not be moved"),
    ];
    OrganiseReport {
        moved: count(report.moved),
        missing: count(report.missing),
        failed: reasons
            .into_iter()
            .filter_map(|(failure, reason)| {
                let mut errors = report
                    .failed
                    .iter()
                    .filter(|(failed, _)| *failed == failure)
                    .map(|(_, error)| error.clone());
                let error = errors.next()?;
                Some(FolderFailure {
                    count: count(1 + errors.count()),
                    reason: reason.to_owned(),
                    error: Some(error),
                })
            })
            .collect(),
        stopped: report.stopped,
    }
}

/// What the interface shows of `scan`.
fn folder_scan(scan: &folder_import::Scan) -> FolderScan {
    let zone = jiff::tz::TimeZone::system();
    FolderScan {
        files: scan
            .new
            .iter()
            .map(|file| ScannedFile {
                kind: match file.kind {
                    MediaKind::Photo => glister_ui_gtk::source::MediaKind::Photo,
                    // Not read yet.
                    MediaKind::Video => glister_ui_gtk::source::MediaKind::Video {
                        duration: Duration::ZERO,
                    },
                },
                modified: file
                    .modified
                    .and_then(|time| {
                        crate::facts::wall_clock(folder_import::unix_seconds(time), &zone)
                    })
                    .map(|time| LocalDateTime(time.local.seconds())),
                bytes: file.bytes(),
            })
            .collect(),
        in_library: count(scan.in_library),
        held: scan.held.iter().copied().map(item_id).collect(),
        repeated: count(scan.repeated),
        unsupported: count(scan.unsupported),
        unreadable: count(scan.unreadable),
        imported_before: count(scan.imported_before),
    }
}

/// What the interface shows of the import of `scan`: its failures by
/// reason, the files the scan could not read with those that failed to
/// read, and every duplicate, found by the scan or by the import.
fn folder_report(
    scan: &folder_import::Scan,
    report: &folder_import::Report,
    elapsed: Duration,
) -> FolderReport {
    let reasons = [
        (Failure::Read, "could not be read", scan.unreadable),
        (
            Failure::Write,
            "could not be written into the library folder",
            0,
        ),
        (
            Failure::Mismatch,
            "did not match the original when read back",
            0,
        ),
    ];
    let failed = reasons
        .into_iter()
        .filter_map(|(failure, reason, before)| {
            let total = before + report.failed(failure);
            let error = report
                .failed
                .iter()
                .find(|(failed, _)| *failed == failure)
                .map(|(_, error)| error.clone());
            (total > 0).then(|| FolderFailure {
                count: count(total),
                reason: reason.to_owned(),
                error,
            })
        })
        .collect();
    FolderReport {
        imported: count(report.imported),
        items: report.items.iter().copied().map(item_id).collect(),
        // A copy found in place, with its item, is one the library holds.
        in_library: count(scan.in_library + report.duplicates),
        repeated: count(scan.repeated),
        failed,
        unsupported: count(scan.unsupported),
        cancelled: report.cancelled,
        stopped: report.stopped.clone(),
        elapsed,
        deleted: count(report.deleted),
        not_deleted: report.not_deleted.first().map(|error| FolderFailure {
            count: count(report.not_deleted.len()),
            reason: "could not be deleted from the device".to_owned(),
            error: Some(error.clone()),
        }),
        imported_before: count(scan.imported_before),
    }
}

/// What the interface shows of an export's report: its failures by
/// reason, each with the first error.
fn export_report(report: &export::Report, elapsed: Duration) -> ExportReport {
    let reasons = [
        (export::Failure::Read, "could not be read"),
        (export::Failure::Encode, "could not be made into a JPEG"),
        (
            export::Failure::Write,
            "could not be written into the folder",
        ),
        (export::Failure::Video, "could not be copied as videos"),
    ];
    let failed = reasons
        .into_iter()
        .filter_map(|(failure, reason)| {
            let error = report
                .failed
                .iter()
                .find(|(failed, _)| *failed == failure)?
                .1
                .clone();
            Some(ExportFailure {
                count: count(report.failed(failure)),
                reason: reason.to_owned(),
                error,
            })
        })
        .collect();
    ExportReport {
        photos: count(report.photos),
        videos: count(report.videos),
        copies: report.copies.clone(),
        not_reduced: count(report.not_reduced),
        failed,
        cancelled: report.cancelled,
        stopped: report.stopped.clone(),
        elapsed,
    }
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The short edge of a picture whose long edge is `edge` pixels.
fn short_edge(edge: u32, aspect_ratio: f32) -> u32 {
    let ratio = aspect_ratio.max(1.0 / aspect_ratio.max(f32::MIN_POSITIVE));
    ((edge as f32 / ratio).ceil() as u32).max(1)
}

/// The thumbnail as a texture. Its pixels stay four bytes wide, as the pool
/// padded them: GTK would widen three-byte pixels itself, while drawing the
/// frame that first shows them.
fn padded_texture(thumbnail: PaddedThumbnail) -> gdk::Texture {
    let PaddedThumbnail {
        width,
        height,
        pixels,
    } = thumbnail;
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8x8,
        &glib::Bytes::from_owned(pixels),
        width as usize * 4,
    )
    .upcast()
}

/// The height of the frames on the strip a video is trimmed on: three
/// times the strip's, so that an upright video still covers its stretch
/// on a display at twice the scale.
const STRIP_FRAME_HEIGHT: u32 = 144;

/// A three-byte RGB thumbnail (a face crop) as a texture.
pub(crate) fn texture(thumbnail: Thumbnail) -> gdk::Texture {
    let Thumbnail {
        width,
        height,
        pixels,
    } = thumbnail;
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(pixels),
        width as usize * 3,
    )
    .upcast()
}

impl StoreSource {
    /// Runs `job` on the library thread. Its error reads "Cannot
    /// {doing}: …".
    fn with_store<T: Send + 'static>(
        &self,
        doing: &'static str,
        job: impl FnOnce(&mut LibraryStore) -> StoreResult<T> + Send + 'static,
    ) -> LocalFuture<Result<T, String>> {
        let result = self.library.run(move |opened| job(&mut opened.store));
        Box::pin(async move {
            result
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot {doing}: {error}"))
        })
    }

    /// Stores [`LibraryChange::Relink`]: what undoes or redoes a relink.
    fn relink_to(&self, moves: Vec<(ItemId, PathBuf)>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let stored = self.library.run(move |opened| {
            let root = opened
                .root
                .clone()
                .ok_or_else(|| "The library has no folder yet.".to_owned())?;
            let moves: Vec<(MediaItemId, RelativePath)> = moves
                .into_iter()
                .filter_map(|(item, path)| {
                    let item = *media_items(&[item]).first()?;
                    Some((item, RelativePath::new(path.strip_prefix(&root).ok()?)?))
                })
                .collect();
            opened
                .store
                .relink(&moves)
                .map_err(|error| format!("Cannot relink: {error}"))
        });
        let (library, changed, indexer) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
        );
        Box::pin(async move {
            let moved: Vec<ItemId> = stored
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??
                .into_iter()
                .map(item_id)
                .collect();
            relinked(&library, &changed, &indexer);
            Ok(moved)
        })
    }
}

impl StoreSource {
    /// Stores [`LibraryChange::PutBack`]: each of `files` back as its
    /// item's file. Completes with those put back; with the first error
    /// if none was.
    fn put_back(&self, files: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let files = media_items(&files);
        let (library, cache) = (self.library.clone(), self.cache.clone());
        let putting = on_thread("glister-replace", move || {
            let mut put = Vec::with_capacity(files.len());
            let mut failed = None;
            for file in files {
                match replace::put_back(&library, &organise::files::Disk, &cache, file) {
                    Ok(_) => put.push(item_id(file)),
                    Err(error) => {
                        eprintln!(
                            "glister: replace: cannot put back file {}: {error}",
                            file.get()
                        );
                        failed.get_or_insert(error);
                    }
                }
            }
            match failed {
                Some(error) if put.is_empty() => Err(error),
                _ => Ok(put),
            }
        });
        let (library, changed, indexer, scanner) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
        );
        Box::pin(async move {
            let put = putting
                .recv()
                .await
                .map_err(|_| "Cannot put the original back.".to_owned())??;
            if !put.is_empty() {
                replaced(&library, &changed, &indexer, &scanner);
            }
            Ok(put)
        })
    }

    /// [`Self::with_store`] for a change to tags: once committed, the
    /// sidecars follow, on their own thread.
    fn change_tags<T: Send + 'static>(
        &self,
        doing: &'static str,
        job: impl FnOnce(&mut LibraryStore) -> StoreResult<T> + Send + 'static,
    ) -> LocalFuture<Result<T, String>> {
        let changed = self.with_store(doing, job);
        let (library, sidecars) = (self.library.clone(), self.sidecars.clone());
        Box::pin(async move {
            let result = changed.await;
            if result.is_ok() {
                sidecars.request(&library);
            }
            result
        })
    }
}

pub(crate) fn media_items(items: &[ItemId]) -> Vec<MediaItemId> {
    items
        .iter()
        .filter_map(|item| MediaItemId::new(i64::try_from(item.0).ok()?))
        .collect()
}

pub(crate) fn item_id(item: MediaItemId) -> ItemId {
    ItemId(item.get() as u64)
}

/// The key of `item`'s thumbnail in the thumbnail cache.
pub(crate) fn thumbnail_key(item: ItemId) -> String {
    item.0.to_string()
}

/// `state` as the interface holds it.
fn stored_date(state: CaptureTimeState) -> StoredDate {
    StoredDate {
        id: item_id(state.id),
        captured: state.captured.map(|captured| {
            (
                LocalDateTime(captured.local.seconds()),
                captured.utc_offset.map(UtcOffset::seconds),
            )
        }),
        marks: state.edited.bits(),
    }
}

/// A place to choose, as the interface holds it.
fn place_choice((label, location): (String, GeoPoint)) -> PlaceChoice {
    PlaceChoice {
        label,
        position: Position {
            latitude: location.latitude,
            longitude: location.longitude,
        },
    }
}

/// `state` as the interface holds it.
fn stored_place(state: LocationState) -> StoredPlace {
    StoredPlace {
        id: item_id(state.id),
        position: state.location.map(|location| Position {
            latitude: location.latitude,
            longitude: location.longitude,
        }),
        marks: state.edited.bits(),
    }
}

/// `place` as the store holds it; `None` for an item it never gave.
fn location_state(place: StoredPlace) -> Option<LocationState> {
    let location = match place.position {
        Some(position) => Some(GeoPoint::new(position.latitude, position.longitude)?),
        None => None,
    };
    Some(LocationState {
        id: MediaItemId::new(i64::try_from(place.id.0).ok()?)?,
        location,
        edited: EditedFacts::from_bits(place.marks),
    })
}

/// `date` as the store holds it; `None` for an item it never gave.
fn capture_time_state(date: StoredDate) -> Option<CaptureTimeState> {
    let captured = match date.captured {
        Some((local, offset)) => Some(CaptureTime {
            local: glister_domain::LocalDateTime::from_seconds(local.0),
            utc_offset: match offset {
                Some(seconds) => Some(UtcOffset::from_seconds(seconds)?),
                None => None,
            },
        }),
        None => None,
    };
    Some(CaptureTimeState {
        id: MediaItemId::new(i64::try_from(date.id.0).ok()?)?,
        captured,
        edited: EditedFacts::from_bits(date.marks),
    })
}

/// `state` as the interface holds it.
fn stored_orientation(state: OrientationState) -> StoredOrientation {
    StoredOrientation {
        id: item_id(state.id),
        // 1 to 8.
        orientation: state.orientation.exif() as u8,
        marks: state.edited.bits(),
    }
}

/// `stored` as the store holds it; `None` for one it never gave.
fn orientation_state(stored: StoredOrientation) -> Option<OrientationState> {
    Some(OrientationState {
        id: MediaItemId::new(i64::try_from(stored.id.0).ok()?)?,
        orientation: glister_domain::Orientation::from_exif(u16::from(stored.orientation))?,
        edited: EditedFacts::from_bits(stored.marks),
    })
}

/// Makes the thumbnails and pictures of the photos of `changes` as the
/// library now shows them, from the next one asked for: a photo rotated
/// is shown in the library's orientation, and one whose rotation was
/// undone as its file says again, unless Shotwell's edits say otherwise.
fn show_turned(files: &RefCell<HashMap<ItemId, ThumbnailFile>>, changes: &[OrientationChanged]) {
    let mut files = files.borrow_mut();
    for change in changes {
        let Some(file) = files.get_mut(&item_id(change.after.id)) else {
            continue;
        };
        let Some(orientation) = glister_media::metadata::Orientation::from_exif(u32::from(
            change.after.orientation.exif(),
        )) else {
            continue;
        };
        let turned = change.after.edited.contains(EditedFacts::ORIENTATION);
        file.edited = match &file.edited {
            Some(edited) => edited.shown_in(orientation, turned),
            None => turned.then(|| Edited::turned(orientation)),
        }
        .map(Arc::new);
    }
}

/// `state` as the interface holds it.
fn stored_edits(state: EditsState) -> StoredEdits {
    StoredEdits {
        id: item_id(state.id),
        edits: state.transformations,
        orientation: stored_orientation(state.orientation),
    }
}

/// `stored` as the store holds it; `None` for one it never gave.
fn edits_state(stored: StoredEdits) -> Option<EditsState> {
    Some(EditsState {
        id: MediaItemId::new(i64::try_from(stored.id.0).ok()?)?,
        transformations: stored.edits,
        orientation: orientation_state(stored.orientation)?,
    })
}

/// A photo as the library now shows it, read once it was edited: `None`
/// when shown as its file says.
type ShownPhoto = (MediaItemId, Option<EditedPhoto>);

/// Makes the thumbnails and pictures of `photos` as the library now
/// shows them, from the next one asked for, before the timeline is read
/// again.
fn show_edited(files: &RefCell<HashMap<ItemId, ThumbnailFile>>, photos: Vec<ShownPhoto>) {
    let mut files = files.borrow_mut();
    for (id, photo) in photos {
        let Some(file) = files.get_mut(&item_id(id)) else {
            continue;
        };
        if let Some(aspect_ratio) = photo.as_ref().and_then(|photo| photo.aspect_ratio) {
            file.aspect_ratio = aspect_ratio;
        }
        file.edited = photo.map(|photo| photo.edited);
    }
}

/// `id` as the library now shows it.
fn shown_photo(store: &LibraryStore, id: MediaItemId) -> StoreResult<ShownPhoto> {
    let photo = store.edited_photo(id)?;
    Ok((id, photo.as_ref().and_then(photo_edits::shown)))
}

/// The store's id of `event`; `None` for one it never gave.
fn store_event(event: EventId) -> Option<glister_domain::EventId> {
    glister_domain::EventId::new(i64::try_from(event.0).ok()?)
}

/// `placement` as the store holds it; `None` if it names an event the
/// store never gave. Items it never gave are left out.
fn store_placement(placement: EventPlacement) -> Option<glister_library_store::EventPlacement> {
    let mut items = Vec::with_capacity(placement.items.len());
    for (item, event) in placement.items {
        let event = match event {
            Some(event) => Some(store_event(event)?),
            None => None,
        };
        items.extend(media_items(&[item]).first().map(|item| (*item, event)));
    }
    let names = placement
        .names
        .into_iter()
        .map(|(event, name)| Some((store_event(event)?, name)))
        .collect::<Option<_>>()?;
    Some(glister_library_store::EventPlacement { items, names })
}

/// `changed` as the interface holds it.
fn events_changed(changed: glister_library_store::EventsChanged) -> EventsChanged {
    let placement = |placement: glister_library_store::EventPlacement| EventPlacement {
        items: placement
            .items
            .into_iter()
            .map(|(item, event)| (item_id(item), event.map(event_id)))
            .collect(),
        names: placement
            .names
            .into_iter()
            .map(|(event, name)| (event_id(event), name))
            .collect(),
    };
    EventsChanged {
        event: event_id(changed.event),
        before: placement(changed.before),
        after: placement(changed.after),
    }
}

fn event_id(event: glister_domain::EventId) -> EventId {
    EventId(event.get() as u64)
}

fn event_gone<T: 'static>() -> LocalFuture<Result<T, String>> {
    Box::pin(std::future::ready(Err(
        "The event no longer exists.".to_owned()
    )))
}

/// The store's id of `album`; `None` for one it never gave.
fn store_album(album: AlbumId) -> Option<glister_domain::AlbumId> {
    glister_domain::AlbumId::new(i64::try_from(album.0).ok()?)
}

/// The store's id of `tag`; `None` for one it never gave.
fn store_tag(tag: TagId) -> Option<glister_domain::TagId> {
    glister_domain::TagId::new(i64::try_from(tag.0).ok()?)
}

fn tag_id(tag: glister_domain::TagId) -> TagId {
    TagId(tag.get() as u64)
}

fn tag_gone<T: 'static>() -> LocalFuture<Result<T, String>> {
    Box::pin(std::future::ready(Err(
        "The tag no longer exists.".to_owned()
    )))
}

/// `deleted` as the interface holds it.
fn deleted_tag(deleted: StoreDeletedTag) -> DeletedTag {
    DeletedTag {
        id: tag_id(deleted.id),
        parent: deleted.tag.parent.map(tag_id),
        name: deleted.tag.name,
        items: deleted.items.into_iter().map(item_id).collect(),
    }
}

/// `deleted` as the store holds it; `None` for a tag it never gave.
fn store_deleted_tag(deleted: DeletedTag) -> Option<StoreDeletedTag> {
    let parent = match deleted.parent {
        Some(parent) => Some(store_tag(parent)?),
        None => None,
    };
    Some(StoreDeletedTag {
        id: store_tag(deleted.id)?,
        tag: glister_domain::Tag {
            name: deleted.name,
            parent,
        },
        items: media_items(&deleted.items),
    })
}

/// `placement` as the interface holds it.
fn tag_placement(placement: glister_library_store::TagPlacement) -> TagPlacement {
    TagPlacement {
        restored: placement.restored.into_iter().map(deleted_tag).collect(),
        parents: placement
            .parents
            .into_iter()
            .map(|(tag, parent)| (tag_id(tag), parent.map(tag_id)))
            .collect(),
    }
}

/// `placement` as the store holds it; `None` with a tag it never gave.
fn store_tag_placement(placement: TagPlacement) -> Option<glister_library_store::TagPlacement> {
    Some(glister_library_store::TagPlacement {
        restored: placement
            .restored
            .into_iter()
            .map(store_deleted_tag)
            .collect::<Option<_>>()?,
        parents: placement
            .parents
            .into_iter()
            .map(|(tag, parent)| {
                let parent = match parent {
                    Some(parent) => Some(store_tag(parent)?),
                    None => None,
                };
                Some((store_tag(tag)?, parent))
            })
            .collect::<Option<_>>()?,
    })
}

fn album_gone<T: 'static>() -> LocalFuture<Result<T, String>> {
    Box::pin(std::future::ready(Err(
        "The album no longer exists.".to_owned()
    )))
}

/// Items were pointed at other files: the timeline is read again, with
/// their new files, and every thumbnail shown is asked for again, as one
/// may now be missing; the indexer reads those it never could.
fn relinked(library: &Library, changed: &async_channel::Sender<Reload>, indexer: &Indexer) {
    glister_ui_gtk::thumbnails::forget_all();
    let _ = changed.try_send(Reload::Now);
    indexer.request(library, changed);
}

/// Items' files were replaced, or put back: as [`relinked`], and the
/// indexer signs them again and writes their sidecars; the face scanner,
/// while People is on, scans them again.
fn replaced(
    library: &Library,
    changed: &async_channel::Sender<Reload>,
    indexer: &Indexer,
    scanner: &Weak<Scanner>,
) {
    relinked(library, changed, indexer);
    if let Some(scanner) = scanner.upgrade() {
        scanner.rescan();
    }
}

/// What [`StoreSource::shrink_heavy`] runs: a job of [`heavy`],
/// [`heavy_videos`] or [`video_edits`], given the library, the thumbnail
/// cache, the items, the cancel and where progress goes.
type ShrinkJob = Box<
    dyn FnOnce(
            &Library,
            &ThumbnailCache,
            &[MediaItemId],
            &AtomicBool,
            &dyn Fn(heavy::Progress),
        ) -> Result<heavy::Report, String>
        + Send,
>;

impl StoreSource {
    /// Stops the jobs that replace items' files ("Shrink…", videos
    /// turned) under way, if any, and waits for them: an encoder is killed
    /// and its working file removed, and the item each was on stays as it
    /// is. Called once the application has quit, so that no `ffmpeg`
    /// outlives Glister.
    pub fn stop_shrinking(&self) {
        let jobs = self.shrinking.take();
        for (cancel, _) in &jobs {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        for (_, thread) in jobs {
            if thread.join().is_err() {
                eprintln!("glister: a job replacing files panicked");
            }
        }
    }

    /// Stops the check for files changed outside Glister, if it runs, and
    /// waits for it: it stops between two files. Called once the
    /// application has quit.
    pub fn stop_checking(&self) {
        let Some((cancel, thread)) = self.checking.take() else {
            return;
        };
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        if thread.join().is_err() {
            eprintln!("glister: the check for changed files panicked");
        }
    }

    /// Runs `job` on `items` on a thread of its own at idle priority, as
    /// "Shrink…" in `what` (Heavy pictures or videos) or a video's turn
    /// asks; reads the library again once anything was replaced.
    fn shrink_heavy(
        &self,
        what: &'static str,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
        job: ShrinkJob,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        let started = Instant::now();
        let ids = media_items(&items);
        let (library, cache) = (self.library.clone(), self.cache.clone());
        // Only the last step matters: a newer one replaces one not shown.
        let (steps, stepped) = async_channel::bounded(1);
        let stop = Arc::clone(&cancel);
        // `steps` goes with the job: the channel closes once it is done.
        let (job, thread) = on_joinable_thread("glister-shrink", move || {
            // Only when nothing else wants the processor or the disk;
            // `cjxl`, `ffmpeg` and the decoders inherit it.
            if let Err(error) = glister_faces::priority::make_current_thread_idle() {
                eprintln!("glister: shrinking runs at normal priority: {error}");
            }
            job(&library, &cache, &ids, &cancel, &|done| {
                let _ = steps.force_send(ShrinkProgress {
                    done: count(done.done),
                    total: count(done.total),
                    within: done.within,
                });
            })
        });
        if let Some(thread) = thread {
            let mut jobs = self.shrinking.borrow_mut();
            jobs.retain(|(_, thread)| !thread.is_finished());
            jobs.push((stop, thread));
        }
        let (library, changed, indexer, scanner, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            while let Ok(next) = stepped.recv().await {
                progress(next);
            }
            let report = job
                .recv()
                .await
                .map_err(|_| format!("The job on the {what} stopped short."))??;
            if !report.replaced.is_empty() {
                // Their new files, before anyone asks for their pictures
                // again: a turned copy has its original's size and date.
                let ids: Vec<MediaItemId> = report.replaced.iter().map(|(item, _)| *item).collect();
                if let Ok(Ok((_, fresh))) = library
                    .run(move |opened| files_of(opened, &ids))
                    .recv()
                    .await
                {
                    install(&files, fresh);
                }
                replaced(&library, &changed, &indexer, &scanner);
            }
            glister_profiler::profile!(
                "{what}: {} replaced, {} bytes saved, in {:.1}ms",
                report.replaced.len(),
                report.saved,
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(ShrinkReport {
                replaced: report
                    .replaced
                    .iter()
                    .map(|&(item, file)| (item_id(item), item_id(file)))
                    .collect(),
                saved: report.saved,
                too_small: count(report.too_small.len()),
                kept: report
                    .kept
                    .into_iter()
                    .map(|(item, why)| (item_id(item), why))
                    .collect(),
                cancelled: report.cancelled,
            })
        })
    }
}

impl StoreSource {
    /// The file of the photo `id` and the orientation it is shown in,
    /// when it is not its file's; `None` unless it is a photo.
    fn photo_file(
        &self,
        id: ItemId,
    ) -> Option<(PathBuf, Option<glister_media::metadata::Orientation>)> {
        let files = self.files.borrow();
        let file = files
            .get(&id)
            .filter(|file| file.kind == glister_media::MediaKind::Photo)?;
        Some((
            file.path.clone(),
            file.edited.as_ref().map(|edited| edited.orientation()),
        ))
    }

    /// Gives the photo `id` the edits `change` makes of those it shows,
    /// in the orientation it is shown in, and shows it with them.
    fn store_edits(
        &self,
        id: ItemId,
        change: impl FnOnce(
            glister_edits::Edits,
            glister_media::metadata::Orientation,
        ) -> glister_edits::Edits
        + Send
        + 'static,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        let gone = || -> LocalFuture<Result<EditsChanged, String>> {
            Box::pin(std::future::ready(Err(
                "The photo is no longer in the library.".to_owned(),
            )))
        };
        let (Some((path, orientation)), Some(media)) =
            (self.photo_file(id), media_items(&[id]).first().copied())
        else {
            return gone();
        };
        let edits = self
            .files
            .borrow()
            .get(&id)
            .and_then(|file| file.edited.as_ref().map(|edited| edited.edits().clone()))
            .unwrap_or_default();
        let started = Instant::now();
        let write = self.library.run(move |opened| {
            // A photo shown as its file says is edited that way.
            let shown = match orientation {
                Some(orientation) => orientation,
                None => {
                    glister_media::metadata::read_photo_metadata(&path)
                        .map_err(|error| error.to_string())?
                        .orientation
                }
            };
            let transformations = change(edits, shown).to_text();
            let shown = glister_domain::Orientation::from_exif(shown.exif_value())
                .ok_or_else(|| "its orientation is not one".to_owned())?;
            let changed = opened
                .store
                .set_edits(media, &transformations, shown)
                .map_err(|error| error.to_string())?;
            let photo = shown_photo(&opened.store, media).map_err(|error| error.to_string())?;
            Ok::<_, String>(changed.map(|changed| (changed, photo)))
        });
        let (library, changed, sidecars, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            let (change, photo) = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot edit the photo: {error}"))?
                .ok_or_else(|| "The photo is no longer in the library.".to_owned())?;
            glister_profiler::profile!(
                "edit: stored in {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            show_edited(&files, vec![photo]);
            let _ = changed.try_send(Reload::Now);
            sidecars.request(&library);
            Ok(EditsChanged {
                before: stored_edits(change.before),
                after: stored_edits(change.after),
            })
        })
    }
}

impl LibrarySource for StoreSource {
    fn timeline(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        let first_timeline = self.first_timeline.take();
        let first = first_timeline.is_some();
        let library = self.library.clone();
        let changes = self.changes.clone();
        let changed = first.then(|| self.changed.clone());
        let indexer = self.indexer.clone();
        let files = Rc::clone(&self.files);
        Box::pin(async move {
            let reading = match first_timeline {
                Some(reading) => reading,
                None => {
                    // The source holds a sender: this waits for a change,
                    // then for more until RELOAD_DELAY passes, unless one
                    // asks for the reload now.
                    let mut reload = changes.recv().await;
                    let deadline = Instant::now() + RELOAD_DELAY;
                    while reload == Ok(Reload::Soon) {
                        let left = deadline.saturating_duration_since(Instant::now());
                        match glib::future_with_timeout(left, changes.recv()).await {
                            Ok(next) => reload = next,
                            Err(_) => break,
                        }
                    }
                    while changes.try_recv().is_ok() {}
                    library.run(read_timeline)
                }
            };
            let (items, thumbnail_files) = reading.recv().await.map_err(|_| {
                "The library thread stopped before the timeline was ready.".to_owned()
            })??;
            // Added to: the Trash's items stay, as an item read before
            // does unless deleted for good.
            install(&files, thumbnail_files);
            // Files are read once the timeline is up, not before.
            if let Some(changed) = changed {
                indexer.request(&library, &changed);
            }
            Ok(items)
        })
    }

    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>> {
        let details = self.library.run(move |opened| {
            let id = MediaItemId::new(i64::try_from(id.0).ok()?)?;
            let item = opened.store.item(id).ok().flatten()?;
            Some(ItemDetails {
                tags: opened.store.item_tag_names(id).unwrap_or_default(),
                place_name: opened.store.item_place(id).ok().flatten(),
                ..item_details(&item)
            })
        });
        Box::pin(async move { details.recv().await.ok().flatten() })
    }

    fn labels(&self, ids: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemLabels>, String>> {
        let read = self.library.run(move |opened| {
            let ids: Vec<MediaItemId> = ids
                .iter()
                .filter_map(|id| MediaItemId::new(i64::try_from(id.0).ok()?))
                .collect();
            opened.store.item_labels(&ids)
        });
        Box::pin(async move {
            let labels = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the pictures' tags and places: {error}"))?;
            Ok(labels
                .into_iter()
                .map(|labels| ItemLabels {
                    id: ItemId(labels.id.get() as u64),
                    place: labels.place,
                    tags: labels.tags,
                })
                .collect())
        })
    }

    fn thumbnail(&self, id: ItemId, edge: u32) -> LocalFuture<Result<gdk::Texture, NoThumbnail>> {
        let files = self.files.borrow();
        let Some(file) = files.get(&id) else {
            return Box::pin(std::future::ready(Err(NoThumbnail::Unavailable)));
        };
        let size = short_edge(edge, file.aspect_ratio);
        let ticket = match &file.edited {
            Some(edited) => self.pool.request_edited(
                thumbnail_key(id),
                file.path.clone(),
                Arc::clone(edited),
                size,
            ),
            None => self
                .pool
                .request(thumbnail_key(id), file.path.clone(), file.kind, size),
        };
        let (sender, outcome) = async_channel::bounded(1);
        self.waiting.borrow_mut().insert(ticket.id(), sender);
        let pending = Pending {
            ticket,
            waiting: Rc::clone(&self.waiting),
        };
        let path = file.path.clone();
        Box::pin(async move {
            let outcome = outcome.recv().await;
            drop(pending);
            match outcome {
                Ok(Ok(thumbnail)) => Ok(padded_texture(thumbnail)),
                // The pool reads the file's state first: a file that is
                // not there fails at once, before any decode.
                Ok(Err(ThumbnailError::Io(error))) if error.kind() == io::ErrorKind::NotFound => {
                    Err(NoThumbnail::Missing(path))
                }
                _ => Err(NoThumbnail::Unavailable),
            }
        })
    }

    fn picture(&self, id: ItemId) -> LocalFuture<Option<gdk::Texture>> {
        match self.files.borrow().get(&id) {
            Some(file) if file.kind == glister_media::MediaKind::Video => {
                self.pictures.video_poster(file.path.clone())
            }
            Some(file) => self
                .pictures
                .picture(file.path.clone(), file.edited.clone()),
            None => Box::pin(std::future::ready(None)),
        }
    }

    fn video(&self, id: ItemId) -> LocalFuture<Option<PathBuf>> {
        let path = self
            .files
            .borrow()
            .get(&id)
            .filter(|file| file.kind == glister_media::MediaKind::Video)
            .map(|file| file.path.clone());
        Box::pin(std::future::ready(path))
    }

    /// A photo edited in Shotwell (cropped, turned) has none to offer:
    /// its clip would not match it.
    fn video_strip(
        &self,
        id: ItemId,
        count: u32,
        frame: Box<dyn Fn(u32, gdk::Texture)>,
    ) -> LocalFuture<()> {
        let path = self
            .files
            .borrow()
            .get(&id)
            .filter(|file| file.kind == glister_media::MediaKind::Video)
            .map(|file| file.path.clone());
        let Some(path) = path else {
            return Box::pin(std::future::ready(()));
        };
        let (decoded, frames) = async_channel::unbounded();
        let cancellable = gio::Cancellable::new();
        let stop = crate::pictures::CancelOnDrop(cancellable.clone());
        let _ = on_thread("glister-video-strip", move || {
            let read = glister_media::video_strip(
                &path,
                count,
                STRIP_FRAME_HEIGHT,
                &cancellable,
                |index, frame| {
                    let _ = decoded.send_blocking((index, frame));
                },
            );
            if let Err(error) = read
                && !cancellable.is_cancelled()
            {
                eprintln!("glister: cannot show a video's frames: {error}");
            }
        });
        Box::pin(async move {
            let _stop = stop;
            while let Ok((index, thumbnail)) = frames.recv().await {
                frame(index, texture(thumbnail));
            }
        })
    }

    fn motion_video(&self, id: ItemId) -> LocalFuture<Option<EmbeddedVideo>> {
        let file = self
            .files
            .borrow()
            .get(&id)
            .filter(|file| file.kind == glister_media::MediaKind::Photo && file.edited.is_none())
            .map(|file| file.path.clone());
        let Some(file) = file else {
            return Box::pin(std::future::ready(None));
        };
        // A few header segments of the photo, read off the main loop.
        let found = on_thread("glister-motion-photo", move || {
            let range = glister_media::metadata::read_motion_video(&file)
                .ok()
                .flatten()?;
            Some(EmbeddedVideo {
                file,
                offset: range.offset,
                length: range.length,
            })
        });
        Box::pin(async move { found.recv().await.ok().flatten() })
    }

    fn originals(&self, ids: &[ItemId]) -> Vec<PathBuf> {
        let files = self.files.borrow();
        ids.iter()
            .filter_map(|id| files.get(id).map(|file| file.path.clone()))
            .collect()
    }

    fn edited(&self, ids: &[ItemId]) -> HashSet<ItemId> {
        let files = self.files.borrow();
        ids.iter()
            .filter(|id| files.get(id).is_some_and(|file| file.edited.is_some()))
            .copied()
            .collect()
    }

    fn viewer_blurred_fill(&self) -> LocalFuture<Result<bool, String>> {
        let read = self
            .library
            .run(|opened| opened.store.viewer_blurred_fill());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_viewer_blurred_fill(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_viewer_blurred_fill(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn export_tags(&self) -> LocalFuture<Result<bool, String>> {
        let read = self.library.run(|opened| opened.store.export_tags());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_export_tags(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_export_tags(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn remove_location(&self) -> LocalFuture<Result<bool, String>> {
        let read = self.library.run(|opened| opened.store.remove_location());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn tag_suggestions_enabled(&self) -> LocalFuture<Result<bool, String>> {
        let read = self
            .library
            .run(|opened| opened.store.tag_suggestions_enabled());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_tag_suggestions_enabled(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_tag_suggestions_enabled(on));
        let (describer, library) = (self.describer.clone(), self.library.clone());
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))?;
            // Turned on: the photos are described from now. Turned off,
            // the pass under way sees it before its next batch.
            if on {
                describer.request(&library);
            }
            Ok(())
        })
    }

    fn remove_all_metadata(&self) -> LocalFuture<Result<bool, String>> {
        let read = self
            .library
            .run(|opened| opened.store.remove_all_metadata());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_remove_all_metadata(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_remove_all_metadata(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn set_remove_location(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_remove_location(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn play_videos_on_hover(&self) -> LocalFuture<Result<bool, String>> {
        let read = self
            .library
            .run(|opened| opened.store.play_videos_on_hover());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn background_usage(
        &self,
    ) -> LocalFuture<Result<glister_ui_gtk::source::BackgroundUsage, String>> {
        let read = self.library.run(|opened| opened.store.background_usage());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_background_usage(
        &self,
        usage: glister_ui_gtk::source::BackgroundUsage,
    ) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_background_usage(usage));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn background_threads(&self, usage: glister_ui_gtk::source::BackgroundUsage) -> (usize, usize) {
        (usage.threads_here(), glister_domain::processors_here())
    }

    fn set_play_videos_on_hover(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_play_videos_on_hover(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn person_page_faces(&self) -> LocalFuture<Result<bool, String>> {
        let read = self.library.run(|opened| opened.store.person_page_faces());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_person_page_faces(&self, on: bool) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_person_page_faces(on));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn grid_labels(&self) -> LocalFuture<Result<GridLabels, String>> {
        let read = self.library.run(|opened| opened.store.grid_labels());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map(|(tags, places)| GridLabels { tags, places })
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_grid_labels(&self, labels: GridLabels) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_grid_labels(labels.tags, labels.places));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn place_map(&self) -> LocalFuture<Result<PlaceMap, String>> {
        let read = self.library.run(|opened| opened.store.place_map_width_km());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                // The library holds no width the map does not offer.
                .map(|width| PlaceMap::with_width_km(width).unwrap_or_default())
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_place_map(&self, map: PlaceMap) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_place_map_width_km(map.width_km()));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn is_empty(&self) -> LocalFuture<Result<bool, String>> {
        let read = self.library.run(|opened| opened.store.is_empty());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the library: {error}"))
        })
    }

    fn shotwell(&self) -> LocalFuture<Result<ShotwellSearch, String>> {
        let candidates = Rc::clone(&self.shotwell).to_vec();
        let search = self
            .library
            .run(move |opened| search_shotwell(opened, &candidates));
        Box::pin(async move {
            search
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
        })
    }

    fn change_dates(
        &self,
        ids: Vec<ItemId>,
        change: DateChange,
    ) -> LocalFuture<Result<DatesChanged, String>> {
        let media_id = |id: ItemId| MediaItemId::new(i64::try_from(id.0).ok()?);
        let change = match change {
            DateChange::Set(time) => {
                CaptureTimeChange::Set(glister_domain::LocalDateTime::from_seconds(time.0))
            }
            DateChange::Shift { reference, to } => {
                let Some(reference) = media_id(reference) else {
                    return Box::pin(std::future::ready(Err(
                        "Cannot change the dates: no such item.".to_owned(),
                    )));
                };
                CaptureTimeChange::Shift {
                    reference,
                    to: glister_domain::LocalDateTime::from_seconds(to.0),
                }
            }
            DateChange::Year(year) => CaptureTimeChange::Year(year),
        };
        let ids: Vec<MediaItemId> = ids.into_iter().filter_map(media_id).collect();
        let started = Instant::now();
        let write = self
            .library
            .run(move |opened| opened.store.change_capture_times(&ids, change));
        let (library, changed, sidecars) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
        );
        Box::pin(async move {
            let mut changes = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot change the dates: {error}"))?;
            // An item already at that date, edited, did not change: there
            // is nothing to show or undo for it.
            changes.retain(|change| change.before() != change.after());
            glister_profiler::profile!(
                "dates: {} items changed in {:.1}ms",
                changes.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            let _ = changed.try_send(Reload::Now);
            // Committed: the sidecars follow, on their own thread.
            sidecars.request(&library);
            Ok(DatesChanged {
                times: changes
                    .iter()
                    .map(|change| {
                        (
                            item_id(change.id),
                            LocalDateTime(change.captured.local.seconds()),
                        )
                    })
                    .collect(),
                before: changes
                    .iter()
                    .map(|change| stored_date(change.before()))
                    .collect(),
                after: changes
                    .iter()
                    .map(|change| stored_date(change.after()))
                    .collect(),
            })
        })
    }

    fn restore_dates(
        &self,
        dates: Vec<StoredDate>,
    ) -> LocalFuture<Result<Vec<(ItemId, LocalDateTime)>, String>> {
        let states: Vec<CaptureTimeState> =
            dates.into_iter().filter_map(capture_time_state).collect();
        let started = Instant::now();
        let write = self
            .library
            .run(move |opened| opened.store.restore_capture_times(&states));
        let (library, changed, sidecars) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
        );
        Box::pin(async move {
            let restored = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot put the dates back: {error}"))?;
            glister_profiler::profile!(
                "dates: {} items put back in {:.1}ms",
                restored.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            let _ = changed.try_send(Reload::Now);
            // Committed: the sidecars follow, written again or emptied.
            sidecars.request(&library);
            Ok(restored
                .into_iter()
                .map(|(id, time)| (item_id(id), LocalDateTime(time.seconds())))
                .collect())
        })
    }

    fn selection_places(&self, ids: Vec<ItemId>) -> LocalFuture<Result<SelectionPlaces, String>> {
        let ids = media_items(&ids);
        let read = self.library.run(move |opened| opened.store.locations(&ids));
        Box::pin(async move {
            let locations = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the places: {error}"))?;
            Ok(SelectionPlaces {
                unlocated: locations.unlocated.into_iter().map(item_id).collect(),
                located: locations.located,
                places: locations.places.into_iter().map(place_choice).collect(),
            })
        })
    }

    fn atlas(&self) -> LocalFuture<Atlas> {
        if let Some(atlas) = self.atlas.borrow().as_ref() {
            return Box::pin(std::future::ready(atlas.clone()));
        }
        let (read, kept) = (self.atlas_read.borrow().clone(), Rc::clone(&self.atlas));
        Box::pin(async move {
            // Nothing without a place index to read, as in the tests.
            let Some(read) = read else {
                return Atlas::default();
            };
            match read.recv().await {
                Ok(atlas) => {
                    kept.replace(Some(atlas.clone()));
                    atlas
                }
                // Another asker got it first.
                Err(_) => kept.borrow().clone().unwrap_or_default(),
            }
        })
    }

    fn find_places(&self, text: String) -> LocalFuture<Result<Vec<PlaceChoice>, String>> {
        let started = Instant::now();
        let letters = text.chars().count();
        let search = self
            .library
            .run(move |opened| opened.store.find_places(&text, PLACES_FOUND));
        Box::pin(async move {
            let found = search
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot search the places: {error}"))?
                .ok_or_else(|| "Place names are not installed.".to_owned())?;
            // Counts only: no line names a place.
            glister_profiler::profile!(
                "places: {} found for {letters} letters in {:.2}ms",
                found.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(found.into_iter().map(place_choice).collect())
        })
    }

    fn set_place(
        &self,
        ids: Vec<ItemId>,
        position: Position,
    ) -> LocalFuture<Result<PlacesChanged, String>> {
        let Some(location) = GeoPoint::new(position.latitude, position.longitude) else {
            return Box::pin(std::future::ready(Err(
                "Cannot set the place: not a position.".to_owned(),
            )));
        };
        let ids = media_items(&ids);
        let started = Instant::now();
        let write = self.library.run(move |opened| {
            let changed = opened.store.set_locations(&ids, location)?;
            places::name_now(&mut opened.store)?;
            Ok(changed)
        });
        let (library, changed, sidecars) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
        );
        Box::pin(async move {
            let mut changes: Vec<LocationChanged> = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error: glister_library_store::StoreError| {
                    format!("Cannot set the place: {error}")
                })?;
            // An item already there, set by hand, did not change: there
            // is nothing to show or undo for it.
            changes.retain(|change| change.before() != change.after());
            glister_profiler::profile!(
                "places: {} items placed in {:.1}ms",
                changes.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            // The timeline says which items are located.
            if !changes.is_empty() {
                let _ = changed.try_send(Reload::Now);
            }
            // Committed: the sidecars follow, on their own thread.
            sidecars.request(&library);
            Ok(PlacesChanged {
                before: changes
                    .iter()
                    .map(|change| stored_place(change.before()))
                    .collect(),
                after: changes
                    .iter()
                    .map(|change| stored_place(change.after()))
                    .collect(),
            })
        })
    }

    fn restore_places(&self, places: Vec<StoredPlace>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let states: Vec<LocationState> = places.into_iter().filter_map(location_state).collect();
        let started = Instant::now();
        let write = self.library.run(move |opened| {
            let restored = opened.store.restore_locations(&states)?;
            places::name_now(&mut opened.store)?;
            Ok(restored)
        });
        let (library, changed, sidecars) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
        );
        Box::pin(async move {
            let restored: Vec<MediaItemId> = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error: glister_library_store::StoreError| {
                    format!("Cannot put the places back: {error}")
                })?;
            glister_profiler::profile!(
                "places: {} items put back in {:.1}ms",
                restored.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            if !restored.is_empty() {
                let _ = changed.try_send(Reload::Now);
            }
            // Committed: the sidecars follow, written again or emptied.
            sidecars.request(&library);
            Ok(restored.into_iter().map(item_id).collect())
        })
    }

    fn rotate(&self, ids: Vec<ItemId>, turn: Turn) -> LocalFuture<Result<Rotated, String>> {
        let ids = media_items(&ids);
        let turn = match turn {
            Turn::Left => QuarterTurn::CounterClockwise,
            Turn::Right => QuarterTurn::Clockwise,
        };
        let started = Instant::now();
        let write = self.library.run(move |opened| {
            // A photo whose file the library has not read yet is shown as
            // its file says, and turns from there: its file is read, on
            // the library's thread.
            let shown: Vec<_> = match &opened.root {
                Some(root) => opened
                    .store
                    .shown_as_their_files(&ids)?
                    .into_iter()
                    .filter_map(|(id, path)| {
                        let metadata =
                            glister_media::metadata::read_photo_metadata(&path.resolve(root))
                                .ok()?;
                        let orientation = glister_domain::Orientation::from_exif(
                            metadata.orientation.exif_value(),
                        )?;
                        Some((id, orientation))
                    })
                    .collect(),
                None => Vec::new(),
            };
            opened.store.rotate(&ids, turn, &shown)
        });
        let (library, changed, sidecars, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            let changes = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot rotate: {error}"))?;
            glister_profiler::profile!(
                "rotate: {} photos turned in {:.1}ms",
                changes.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            // Before the interface asks for their pictures again.
            show_turned(&files, &changes);
            let _ = changed.try_send(Reload::Now);
            // Committed: the sidecars follow, on their own thread.
            sidecars.request(&library);
            Ok(Rotated {
                before: changes
                    .iter()
                    .map(|change| stored_orientation(change.before))
                    .collect(),
                after: changes
                    .iter()
                    .map(|change| stored_orientation(change.after))
                    .collect(),
            })
        })
    }

    fn restore_orientations(
        &self,
        orientations: Vec<StoredOrientation>,
    ) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let states: Vec<OrientationState> = orientations
            .into_iter()
            .filter_map(orientation_state)
            .collect();
        let started = Instant::now();
        let write = self
            .library
            .run(move |opened| opened.store.restore_orientations(&states));
        let (library, changed, sidecars, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            let mut changes = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot put the rotation back: {error}"))?;
            // A photo already shown that way did not turn.
            changes.retain(|change| change.before != change.after);
            glister_profiler::profile!(
                "rotate: {} photos put back in {:.1}ms",
                changes.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            show_turned(&files, &changes);
            let _ = changed.try_send(Reload::Now);
            // Committed: the sidecars follow, written again or emptied.
            sidecars.request(&library);
            Ok(changes
                .iter()
                .map(|change| item_id(change.after.id))
                .collect())
        })
    }

    fn edit(&self, id: ItemId, long_edge: u32) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>> {
        let Some((path, orientation)) = self.photo_file(id) else {
            return Box::pin(std::future::ready(Err(
                "Only a photo can be edited.".to_owned()
            )));
        };
        let files = Rc::downgrade(&self.files);
        let edits = Box::new(move || {
            let files = files.upgrade()?;
            let files = files.borrow();
            let file = files.get(&id)?;
            Some(
                file.edited
                    .as_ref()
                    .map(|edited| edited.edits().clone())
                    .unwrap_or_default(),
            )
        });
        Editor::open(path, orientation, edits, long_edge)
    }

    fn set_colours(
        &self,
        id: ItemId,
        colours: Colours,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        self.store_edits(id, move |edits, _| editor::with_colours(edits, colours))
    }

    fn revert_edits(&self, id: ItemId) -> LocalFuture<Result<EditsChanged, String>> {
        self.store_edits(id, |_, _| glister_edits::Edits::default())
    }

    fn set_crop(&self, id: ItemId, crop: Crop) -> LocalFuture<Result<EditsChanged, String>> {
        self.store_edits(id, move |mut edits, shown| {
            (edits.straighten_degrees, edits.crop) = editor::crop_box(&crop, shown);
            edits
        })
    }

    fn set_red_eyes(
        &self,
        id: ItemId,
        eyes: Vec<StoredEye>,
    ) -> LocalFuture<Result<EditsChanged, String>> {
        self.store_edits(id, move |mut edits, _| {
            edits.red_eyes = eyes.iter().map(editor::red_eye).collect();
            edits
        })
    }

    fn restore_edits(&self, edits: Vec<StoredEdits>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let states: Vec<EditsState> = edits.into_iter().filter_map(edits_state).collect();
        let write = self.library.run(move |opened| {
            let mut shown = Vec::with_capacity(states.len());
            for state in &states {
                if let Some(change) = opened.store.restore_edits(state)?
                    && change.before != change.after
                {
                    shown.push(shown_photo(&opened.store, state.id)?);
                }
            }
            StoreResult::Ok(shown)
        });
        let (library, changed, sidecars, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            let shown = write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot put the edits back: {error}"))?;
            let ids = shown.iter().map(|(id, _)| item_id(*id)).collect();
            show_edited(&files, shown);
            let _ = changed.try_send(Reload::Now);
            sidecars.request(&library);
            Ok(ids)
        })
    }

    fn import_shotwell(
        &self,
        step: Box<dyn Fn(ImportStep)>,
    ) -> LocalFuture<Result<ImportReport, String>> {
        let candidates = self.shotwell.to_vec();
        let (steps, started) = async_channel::unbounded();
        // `steps` goes with the job: the channel closes once it is done.
        let import = self.library.run(move |opened| {
            import_found_shotwell(opened, &candidates, |step| {
                let _ = steps.send_blocking(step);
            })
        });
        let (library, changed, indexer, scanner) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
        );
        Box::pin(async move {
            while let Ok(next) = started.recv().await {
                step(next);
            }
            let report = import
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??;
            // The timeline reads the new items, and the indexer their files.
            let _ = changed.try_send(Reload::Soon);
            indexer.request(&library, &changed);
            // The scanner does nothing while People is off.
            if report.added > 0
                && let Some(scanner) = scanner.upgrade()
            {
                scanner.rescan();
            }
            Ok(report)
        })
    }

    fn library_folder(&self) -> LocalFuture<Result<Option<PathBuf>, String>> {
        let root = self.library.run(|opened| opened.root.clone());
        Box::pin(async move {
            root.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())
        })
    }

    fn set_library_folder(&self, folder: PathBuf) -> LocalFuture<Result<(), String>> {
        let library = self.library.clone();
        let set = on_thread("glister-import", move || {
            let had = library
                .run(|opened| opened.root.is_some())
                .recv_blocking()
                .unwrap_or(false);
            folder_import::change_library_folder(&library, folder, &organise::files::Disk)
                .map(|()| had)
        });
        let (library, changed, indexer) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
        );
        Box::pin(async move {
            let had = set
                .recv()
                .await
                .map_err(|_| "Cannot set the library folder.".to_owned())?
                .map_err(|error| error.to_string())?;
            // Every file is read from the new folder: the timeline, the
            // thumbnails and the indexer follow.
            if had {
                relinked(&library, &changed, &indexer);
            }
            Ok(())
        })
    }

    fn add_found_files(
        &self,
        step: Box<dyn Fn(FolderScanStep)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FoundFiles>, String>> {
        let started = Instant::now();
        let library = self.library.clone();
        let batch = now_unix();
        // Only the last step matters: a newer one replaces one not shown.
        let (steps, stepped) = async_channel::bounded(1);
        // `steps` goes with the job: the channel closes once it is done.
        let search = on_thread("glister-import", move || {
            let scan = folder_import::scan_library_folder(&library, &cancel, &|step| {
                let _ = steps.force_send(scan_step(step));
            })?;
            let added = folder_import::add_found(&library, &scan, batch, &cancel)?;
            Ok::<_, ImportError>((scan, added))
        });
        let (library, changed, indexer, scanner) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
        );
        Box::pin(async move {
            while let Ok(next) = stepped.recv().await {
                step(next);
            }
            let (scan, added) = match search.recv().await {
                Ok(Ok(found)) => found,
                Ok(Err(ImportError::Cancelled)) => return Ok(None),
                Ok(Err(error)) => return Err(error.to_string()),
                Err(_) => return Err("Cannot read the library folder.".to_owned()),
            };
            glister_profiler::profile!(
                "library folder: {} files added in {:.1}ms",
                added.added,
                started.elapsed().as_secs_f64() * 1000.0
            );
            if added.added > 0 {
                let _ = changed.try_send(Reload::Now);
                indexer.request(&library, &changed);
                // The scanner does nothing while People is off.
                if let Some(scanner) = scanner.upgrade() {
                    scanner.rescan();
                }
            }
            Ok(Some(FoundFiles {
                added: count(added.added),
                in_library: count(scan.in_library + scan.repeated),
                unreadable: count(scan.unreadable + added.unreadable),
                cancelled: added.cancelled,
            }))
        })
    }

    fn keep_organised(&self) -> LocalFuture<Result<bool, String>> {
        self.with_store("read the settings", |store| store.keep_organised())
    }

    fn set_keep_organised(&self, on: bool) -> LocalFuture<Result<(), String>> {
        if !on {
            return self.with_store("change the setting", |store| {
                store.set_keep_organised(false)
            });
        }
        let library = self.library.clone();
        // The disk is probed before anything is stored.
        let set = on_thread("glister-organise", move || {
            organise::check(&library, &organise::files::Disk).map_err(|error| error.to_string())?;
            library
                .run(|opened| opened.store.set_keep_organised(true))
                .recv_blocking()
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot change the setting: {error}"))
        });
        Box::pin(async move {
            set.recv()
                .await
                .map_err(|_| "Cannot change the setting.".to_owned())?
        })
    }

    fn organise(
        &self,
        progress: Box<dyn Fn(OrganiseProgress)>,
        pause: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    ) -> LocalFuture<Result<OrganiseReport, String>> {
        let started = Instant::now();
        let (library, changed) = (self.library.clone(), self.changed.clone());
        // Only the last step matters: a newer one replaces one not shown.
        let (steps, stepped) = async_channel::bounded(1);
        // `steps` goes with the job: the channel closes once it is done.
        let run = on_thread("glister-organise", move || {
            organise::run(&library, &organise::files::Disk, &pause, &stop, &|done| {
                // The timeline reads the files' new paths.
                if done.moved > 0 {
                    let _ = changed.try_send(Reload::Soon);
                }
                let _ = steps.force_send(OrganiseProgress {
                    done: count(done.done),
                    total: count(done.total),
                    moved: count(done.moved),
                });
            })
        });
        let (library, changed, indexer) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
        );
        Box::pin(async move {
            while let Ok(next) = stepped.recv().await {
                progress(next);
            }
            let report = run
                .recv()
                .await
                .map_err(|_| "Cannot organise the library.".to_owned())?
                .map_err(|error| error.to_string())?;
            if report.moved > 0 {
                glister_profiler::profile!(
                    "organise: {} files moved in {:.1}ms",
                    report.moved,
                    started.elapsed().as_secs_f64() * 1000.0
                );
                relinked(&library, &changed, &indexer);
            }
            Ok(organise_report(&report))
        })
    }

    fn scan_folder(
        &self,
        from: ImportFrom,
        step: Box<dyn Fn(FolderScanStep)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<Option<FolderScan>, String>> {
        let started = Instant::now();
        self.folder_scan.replace(None);
        let library = self.library.clone();
        // Only the last step matters: a newer one replaces one not shown.
        let (steps, stepped) = async_channel::bounded(1);
        // `steps` goes with the job: the channel closes once it is done.
        let scan = on_thread("glister-import", move || {
            // Made here: even naming a device's file may ask its daemon.
            let step = |step| {
                let _ = steps.force_send(scan_step(step));
            };
            match from {
                ImportFrom::Folder(folder) => {
                    let folder = gio::File::for_path(folder);
                    folder_import::scan(&library, &folder, false, false, &cancel, &step)
                }
                ImportFrom::Files(files) => {
                    folder_import::scan_files(&library, &files, &cancel, &step)
                }
                ImportFrom::Device { uri, all, .. } => {
                    let device = gio::File::for_uri(&uri);
                    folder_import::scan(&library, &device, true, all, &cancel, &step)
                }
            }
            // Shown as the interface needs it, here: reading the time zone
            // may read the disk.
            .map(|scan| {
                let shown = folder_scan(&scan);
                (scan, shown)
            })
        });
        let kept = Rc::clone(&self.folder_scan);
        self.scanned.take();
        let scanned = Rc::clone(&self.scanned);
        Box::pin(async move {
            while let Ok(next) = stepped.recv().await {
                step(next);
            }
            let (scan, shown) = match scan.recv().await {
                Ok(Ok(read)) => read,
                Ok(Err(ImportError::Cancelled)) => return Ok(None),
                Ok(Err(error)) => return Err(error.to_string()),
                Err(_) => return Err("Cannot read the folder or the device.".to_owned()),
            };
            glister_profiler::profile!(
                "folder import: {} new files found in {:.1}ms",
                scan.new.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            scanned.replace(scan.new.clone());
            kept.replace(Some(scan));
            Ok(Some(shown))
        })
    }

    fn scanned_thumbnail(
        &self,
        index: u32,
        edge: u32,
    ) -> LocalFuture<Result<gdk::Texture, NoThumbnail>> {
        let Some(file) = self.scanned.borrow().get(index as usize).cloned() else {
            return Box::pin(std::future::ready(Err(NoThumbnail::Unavailable)));
        };
        // Square tiles: the short side fills the tile.
        let thumbnail = self
            .scanned_thumbnails
            .get_or_init(ScannedThumbnails::new)
            .request(file.file, file.kind, file.size, edge);
        Box::pin(async move {
            match thumbnail.recv().await {
                Ok(Some(thumbnail)) => Ok(texture(thumbnail)),
                _ => Err(NoThumbnail::Unavailable),
            }
        })
    }

    fn import_folder(
        &self,
        chosen: Vec<u32>,
        delete_from_device: bool,
        progress: Box<dyn Fn(FolderProgress)>,
        in_library: Box<dyn Fn(u32)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<FolderReport, String>> {
        let Some(read) = self.folder_scan.take() else {
            return Box::pin(std::future::ready(Err(
                "Read the folder again before importing it.".to_owned(),
            )));
        };
        // A folder the user chose is only ever read.
        if delete_from_device && !read.device {
            self.folder_scan.replace(Some(read));
            return Box::pin(std::future::ready(Err(
                "Only a device's files can be deleted once imported.".to_owned(),
            )));
        }
        // Only the files chosen; the scan stays whole, for an import that
        // copied nothing to be started again.
        let chosen: HashSet<u32> = chosen.into_iter().collect();
        let is_chosen = |index: usize| chosen.contains(&count(index));
        // Each one's number in the whole scan, by its number in this one.
        let numbers: Vec<u32> = (0..read.new.len())
            .filter(|index| is_chosen(*index))
            .map(count)
            .collect();
        let scan = read.chosen(is_chosen);
        let started = Instant::now();
        let batch = now_unix();
        let library = self.library.clone();
        // Only the last step counts; each file held, every one.
        let (steps, stepped) = async_channel::bounded(1);
        let (holds, held) = async_channel::unbounded();
        let stored = self.changed.clone();
        let import = on_thread("glister-import", move || {
            let report = folder_import::import(
                &library,
                &scan,
                batch,
                &folder_import::Disk,
                delete_from_device,
                &cancel,
                &|done| {
                    if let Some(index) = done.held {
                        let _ = holds.try_send(numbers[index]);
                        // The timeline shows each file as it is stored,
                        // a second's worth at a time.
                        let _ = stored.try_send(Reload::Soon);
                    }
                    let _ = steps.force_send(FolderProgress {
                        files_done: count(done.files_done),
                        files_total: count(done.files_total),
                        bytes_done: done.bytes_done,
                        bytes_total: done.bytes_total,
                    });
                },
            );
            (scan, report)
        });
        let (library, changed, indexer, scanner, kept) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
            Rc::clone(&self.folder_scan),
        );
        Box::pin(async move {
            let mut copied = 0;
            while let Ok(next) = stepped.recv().await {
                copied = next.bytes_done;
                progress(next);
                while let Ok(index) = held.try_recv() {
                    in_library(index);
                }
            }
            while let Ok(index) = held.try_recv() {
                in_library(index);
            }
            let (scan, report) = import
                .recv()
                .await
                .map_err(|_| "Cannot import the folder.".to_owned())?;
            let report = match report {
                Ok(report) => report,
                Err(error) => {
                    // Nothing was copied: the same scan may be imported
                    // once the cause is fixed, room made for instance.
                    kept.replace(Some(read));
                    return Err(error.to_string());
                }
            };
            let elapsed = started.elapsed();
            glister_profiler::profile!(
                "folder import: {} files imported in {:.1}ms, {:.1} MB/s",
                report.imported,
                elapsed.as_secs_f64() * 1000.0,
                copied as f64 / 1e6 / elapsed.as_secs_f64().max(1e-3)
            );
            if report.imported > 0 {
                // The timeline shows the new items, and the indexer reads
                // their files.
                let _ = changed.try_send(Reload::Now);
                indexer.request(&library, &changed);
                // The scanner does nothing while People is off.
                if let Some(scanner) = scanner.upgrade() {
                    scanner.rescan();
                }
            }
            Ok(folder_report(&scan, &report, elapsed))
        })
    }

    fn export_sizes(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ExportSize>, String>> {
        let started = Instant::now();
        let ids = media_items(&items);
        let read = self.library.run(move |opened| opened.store.items(&ids));
        Box::pin(async move {
            let items = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the sizes: {error}"))?;
            glister_profiler::profile!(
                "export: sizes of {} items read in {:.1}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(items
                .into_iter()
                .map(|(_, item)| ExportSize {
                    video: item.kind == MediaKind::Video,
                    bytes: item.file_size,
                    width: item.pixel_size.map_or(0, |size| size.width()),
                    height: item.pixel_size.map_or(0, |size| size.height()),
                })
                .collect())
        })
    }

    fn export(
        &self,
        items: Vec<ItemId>,
        settings: ExportSettings,
        progress: Box<dyn Fn(ExportProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ExportReport, String>> {
        let started = Instant::now();
        let library = self.library.clone();
        let ids = media_items(&items);
        let settings = export::Settings {
            long_edge: settings.long_edge,
            video_short_side: settings.video_height,
            quality: settings.quality,
            metadata: match settings.metadata {
                ExportMetadata::Everything => export::MetadataChoice::KeepLocation,
                ExportMetadata::WithoutLocation => export::MetadataChoice::RemoveLocation,
                ExportMetadata::Nothing => export::MetadataChoice::RemoveAll,
            },
            folder: settings.folder,
        };
        // Only the last step matters: a newer one replaces one not shown.
        let (steps, stepped) = async_channel::bounded(1);
        // `steps` goes with the job: the channel closes once it is done.
        let job = on_thread("glister-export", move || {
            let originals = export::originals(&library, ids)?;
            export::export(
                &originals,
                &settings,
                &folder_import::Disk,
                &cancel,
                &|done| {
                    let _ = steps.force_send(ExportProgress {
                        done: count(done.done),
                        total: count(done.total),
                        part: done.part,
                    });
                },
            )
        });
        Box::pin(async move {
            while let Ok(next) = stepped.recv().await {
                progress(next);
            }
            let report = job
                .recv()
                .await
                .map_err(|_| "Cannot export.".to_owned())?
                .map_err(|error| error.to_string())?;
            let elapsed = started.elapsed();
            glister_profiler::profile!(
                "export: {} copies made in {:.1}ms",
                report.copies.len(),
                elapsed.as_secs_f64() * 1000.0
            );
            Ok(export_report(&report, elapsed))
        })
    }

    fn photo_rescaling(&self) -> LocalFuture<Result<PhotoRescaling, String>> {
        let read = self.library.run(|opened| opened.store.photo_rescaling());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_photo_rescaling(&self, rescaling: PhotoRescaling) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_photo_rescaling(rescaling));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn heavy_pictures(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        let started = Instant::now();
        let read = self.library.run(|opened| {
            let rescaling = opened.store.photo_rescaling()?;
            let heavy = opened.store.heavy_pictures(rescaling)?;
            Ok::<_, glister_library_store::StoreError>(
                heavy
                    .into_iter()
                    .map(|picture| {
                        let (width, height) =
                            (picture.pixel_size.width(), picture.pixel_size.height());
                        let estimate = rescaling.estimated_size(picture.file_size, width, height);
                        HeavyItem {
                            id: item_id(picture.id),
                            size: picture.file_size,
                            saving: picture.file_size - estimate,
                        }
                    })
                    .collect::<Vec<_>>(),
            )
        });
        Box::pin(async move {
            let heavy = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the heavy pictures: {error}"))?;
            glister_profiler::profile!(
                "heavy pictures: {} listed in {:.1}ms",
                heavy.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(heavy)
        })
    }

    fn shrink(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        self.shrink_heavy(
            "heavy pictures",
            items,
            progress,
            cancel,
            Box::new(|library, cache, ids, cancel, progress| {
                heavy::shrink(
                    library,
                    &organise::files::Disk,
                    &folder_import::Disk,
                    cache,
                    ids,
                    &glister_media::shrink::work_dir(),
                    cancel,
                    progress,
                )
            }),
        )
    }

    fn video_rescaling(&self) -> LocalFuture<Result<VideoRescaling, String>> {
        let read = self.library.run(|opened| opened.store.video_rescaling());
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the settings: {error}"))
        })
    }

    fn set_video_rescaling(&self, rescaling: VideoRescaling) -> LocalFuture<Result<(), String>> {
        let write = self
            .library
            .run(move |opened| opened.store.set_video_rescaling(rescaling));
        Box::pin(async move {
            write
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot store the setting: {error}"))
        })
    }

    fn heavy_videos(&self) -> LocalFuture<Result<Vec<HeavyItem>, String>> {
        let started = Instant::now();
        let read = self.library.run(|opened| {
            let rescaling = opened.store.video_rescaling()?;
            let heavy = opened.store.heavy_videos(rescaling)?;
            Ok::<_, glister_library_store::StoreError>(
                heavy
                    .into_iter()
                    .map(|video| HeavyItem {
                        id: item_id(video.id),
                        size: video.file_size,
                        saving: video.estimated_saving(rescaling),
                    })
                    .collect::<Vec<_>>(),
            )
        });
        Box::pin(async move {
            let heavy = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read the heavy videos: {error}"))?;
            glister_profiler::profile!(
                "heavy videos: {} listed in {:.1}ms",
                heavy.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(heavy)
        })
    }

    fn shrink_videos(
        &self,
        items: Vec<ItemId>,
        progress: Box<dyn Fn(ShrinkProgress)>,
        cancel: Arc<AtomicBool>,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        self.shrink_heavy(
            "heavy videos",
            items,
            progress,
            cancel,
            Box::new(|library, cache, ids, cancel, progress| {
                heavy_videos::shrink(
                    library,
                    &organise::files::Disk,
                    &folder_import::Disk,
                    cache,
                    ids,
                    &glister_media::reencode::work_dir(),
                    heavy_videos::Encoding::here(),
                    cancel,
                    progress,
                )
            }),
        )
    }

    fn edit_videos(
        &self,
        ids: Vec<ItemId>,
        edit: VideoEdit,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        let what = match edit {
            VideoEdit::Turn(_) => "videos turned",
            VideoEdit::Trim { .. } => "video trimmed",
        };
        self.shrink_heavy(
            what,
            ids,
            Box::new(|_| {}),
            Arc::new(AtomicBool::new(false)),
            Box::new(move |library, cache, ids, cancel, progress| {
                let (edit, chosen_on) = match edit {
                    VideoEdit::Turn(Turn::Left) => {
                        (Edit::Turn(QuarterTurn::CounterClockwise), None)
                    }
                    VideoEdit::Turn(Turn::Right) => (Edit::Turn(QuarterTurn::Clockwise), None),
                    VideoEdit::Trim { file, kept } => {
                        // A part re-encoded keeps the video's own size.
                        let settings = library
                            .run(|opened| opened.store.video_rescaling())
                            .recv_blocking()
                            .map_err(|_| "The library is not open.".to_owned())?
                            .map_err(|error| format!("Cannot read the settings: {error}"))?;
                        let rescaling = VideoRescaling {
                            max_short_side: None,
                            ..settings
                        };
                        (Edit::Trim { kept, rescaling }, Some(file))
                    }
                };
                video_edits::edit(
                    library,
                    &organise::files::Disk,
                    &folder_import::Disk,
                    cache,
                    ids,
                    &edit,
                    chosen_on.as_deref(),
                    &glister_media::reencode::work_dir(),
                    cancel,
                    progress,
                )
            }),
        )
    }

    fn events(&self) -> LocalFuture<Result<Vec<Event>, String>> {
        self.with_store("read the events", |store| {
            let started = Instant::now();
            let events: Vec<Event> = store
                .events()?
                .into_iter()
                .map(|event| Event {
                    id: event_id(event.id),
                    name: event.name,
                    key: event.key_item.map(item_id),
                    cover: item_id(event.cover),
                    photos: event.item_count - event.videos,
                    videos: event.videos,
                    start: LocalDateTime(event.first.seconds()),
                })
                .collect();
            glister_profiler::profile!(
                "events: {} read in {:.2}ms",
                events.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(events)
        })
    }

    fn event_items(&self, event: EventId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let Some(event) = store_event(event) else {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        };
        self.with_store("read the event", move |store| {
            Ok(store.event_items(event)?.into_iter().map(item_id).collect())
        })
    }

    fn merge_events(&self, events: Vec<EventId>) -> LocalFuture<Result<EventsChanged, String>> {
        let Some(events) = events
            .into_iter()
            .map(store_event)
            .collect::<Option<Vec<_>>>()
        else {
            return event_gone();
        };
        let started = Instant::now();
        let merged = self.with_store("merge the events", move |store| {
            let merged = store.merge_events(&events)?;
            glister_profiler::profile!(
                "events: {} merged in {:.2}ms",
                events.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(merged.map(events_changed))
        });
        Box::pin(async move { merged.await?.ok_or_else(|| "No event to merge.".to_owned()) })
    }

    fn move_to_new_event(&self, items: Vec<ItemId>) -> LocalFuture<Result<EventsChanged, String>> {
        let items = media_items(&items);
        let started = Instant::now();
        self.with_store("move to a new event", move |store| {
            let moved = store.move_to_new_event(&items)?;
            glister_profiler::profile!(
                "events: {} items moved to a new event in {:.2}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(events_changed(moved))
        })
    }

    fn albums(&self) -> LocalFuture<Result<Vec<Album>, String>> {
        self.with_store("read the albums", |store| {
            Ok(store
                .albums()?
                .into_iter()
                .map(|album| Album {
                    id: AlbumId(album.id.get() as u64),
                    name: album.name,
                    query: album.query,
                    folder: album.folder,
                })
                .collect())
        })
    }

    fn album_items(&self, album: AlbumId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let Some(album) = store_album(album) else {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        };
        self.with_store("read the album", move |store| {
            Ok(store.album_items(album)?.into_iter().map(item_id).collect())
        })
    }

    fn create_album(
        &self,
        name: String,
        items: Vec<ItemId>,
    ) -> LocalFuture<Result<AlbumId, String>> {
        let items = media_items(&items);
        self.with_store("create the album", move |store| {
            let album = store.create_album(&glister_domain::Album { name, query: None }, &items)?;
            Ok(AlbumId(album.get() as u64))
        })
    }

    fn create_smart_album(
        &self,
        name: String,
        query: String,
    ) -> LocalFuture<Result<AlbumId, String>> {
        self.with_store("save the search", move |store| {
            let album = glister_domain::Album {
                name,
                query: Some(query),
            };
            Ok(AlbumId(store.create_album(&album, &[])?.get() as u64))
        })
    }

    fn tags(&self) -> LocalFuture<Result<Vec<Tag>, String>> {
        self.with_store("read the tags", |store| {
            Ok(store
                .tags()?
                .into_iter()
                .map(|tag| Tag {
                    id: tag_id(tag.id),
                    parent: tag.parent.map(tag_id),
                    name: tag.name,
                    count: tag.item_count,
                })
                .collect())
        })
    }

    fn tag_items(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let Some(tag) = store_tag(tag) else {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        };
        self.with_store("read the tag", move |store| {
            Ok(store.tag_items(tag)?.into_iter().map(item_id).collect())
        })
    }

    fn tag_suggestions(&self, tag: TagId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let Some(tag) = store_tag(tag) else {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        };
        let read = self.with_store("read the tag", move |store| {
            Ok((store.tag_items(tag)?, themes::described(store)?))
        });
        Box::pin(async move {
            let (members, described) = read.await?;
            on_thread("glister-suggestions", move || {
                themes::suggestions(&members, &described)
                    .into_iter()
                    .map(item_id)
                    .collect()
            })
            .recv()
            .await
            .map_err(|_| "Cannot look for suggestions.".to_owned())
        })
    }

    fn tagged_count(&self, tag: TagId) -> LocalFuture<Result<u32, String>> {
        let Some(tag) = store_tag(tag) else {
            return tag_gone();
        };
        self.with_store("count the tag's items", move |store| {
            store.tagged_count(tag)
        })
    }

    fn create_tag(&self, name: String, items: Vec<ItemId>) -> LocalFuture<Result<TagId, String>> {
        let items = media_items(&items);
        self.change_tags("create the tag", move |store| {
            let tag = glister_domain::Tag { name, parent: None };
            store.create_tag(&tag, &items).map(tag_id)
        })
    }

    fn delete_tag(&self, tag: TagId) -> LocalFuture<Result<Vec<DeletedTag>, String>> {
        let Some(tag) = store_tag(tag) else {
            return tag_gone();
        };
        self.change_tags("delete the tag", move |store| {
            Ok(store
                .delete_tag(tag)?
                .into_iter()
                .map(deleted_tag)
                .collect())
        })
    }

    fn move_tags(
        &self,
        tags: Vec<TagId>,
        parent: Option<TagId>,
        folder: Option<String>,
    ) -> LocalFuture<Result<TagsMoved, String>> {
        let parent = match parent {
            Some(parent) => match store_tag(parent) {
                Some(parent) => Some(parent),
                None => return tag_gone(),
            },
            None => None,
        };
        let Some(tags) = tags.into_iter().map(store_tag).collect::<Option<Vec<_>>>() else {
            return tag_gone();
        };
        self.change_tags("move the tags", move |store| {
            let moved = store.move_tags(&tags, parent, folder.as_deref())?;
            Ok(TagsMoved {
                before: tag_placement(moved.before),
                after: tag_placement(moved.after),
            })
        })
    }

    fn change(&self, change: LibraryChange) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let ids = |changed: Vec<MediaItemId>| changed.into_iter().map(item_id).collect();
        match change {
            LibraryChange::Favourite { items, favourite } => {
                let items = media_items(&items);
                self.with_store("change the favourites", move |store| {
                    store.set_favourite(&items, favourite).map(ids)
                })
            }
            LibraryChange::Hidden { items, hidden } => {
                let items = media_items(&items);
                self.with_store("change the hidden items", move |store| {
                    store.set_hidden(&items, hidden).map(ids)
                })
            }
            LibraryChange::AddToAlbum { album, items } => {
                let (Some(album), items) = (store_album(album), media_items(&items)) else {
                    return album_gone();
                };
                self.with_store("add to the album", move |store| {
                    store.add_to_album(album, &items).map(ids)
                })
            }
            LibraryChange::RemoveFromAlbum { album, items } => {
                let (Some(album), items) = (store_album(album), media_items(&items)) else {
                    return album_gone();
                };
                self.with_store("remove from the album", move |store| {
                    store.remove_from_album(album, &items).map(ids)
                })
            }
            LibraryChange::RenameEvent { event, name } => {
                let Some(event) = store_event(event) else {
                    return event_gone();
                };
                self.with_store("rename the event", move |store| {
                    store
                        .rename_event(event, name.as_deref())
                        .map(|()| Vec::new())
                })
            }
            LibraryChange::SetEventKey { event, item } => {
                let Some(event) = store_event(event) else {
                    return event_gone();
                };
                let item = item.and_then(|item| media_items(&[item]).first().copied());
                self.with_store("change the event's cover", move |store| {
                    store.set_event_key(event, item).map(|()| Vec::new())
                })
            }
            LibraryChange::PlaceInEvents(placement) => {
                let Some(placement) = store_placement(placement) else {
                    return event_gone();
                };
                self.with_store("change the events", move |store| {
                    store.place_in_events(&placement)?;
                    Ok(placement
                        .items
                        .iter()
                        .map(|(item, _)| item_id(*item))
                        .collect())
                })
            }
            LibraryChange::RenameAlbum { album, name } => {
                let Some(album) = store_album(album) else {
                    return album_gone();
                };
                self.with_store("rename the album", move |store| {
                    store.rename_album(album, &name).map(|()| Vec::new())
                })
            }
            LibraryChange::DeleteAlbum(album) => {
                let Some(album) = store_album(album) else {
                    return album_gone();
                };
                self.with_store("delete the album", move |store| {
                    store.delete_album(album).map(ids)
                })
            }
            LibraryChange::RestoreAlbum {
                album,
                name,
                query,
                folder,
                items,
            } => {
                let (Some(album), items) = (store_album(album), media_items(&items)) else {
                    return album_gone();
                };
                self.with_store("restore the album", move |store| {
                    let restored = glister_domain::Album { name, query };
                    store
                        .restore_album(album, &restored, folder.as_deref(), &items)
                        .map(ids)
                })
            }
            LibraryChange::PlaceAlbums(places) => {
                let Some(places) = places
                    .into_iter()
                    .map(|(album, folder)| Some((store_album(album)?, folder)))
                    .collect::<Option<Vec<_>>>()
                else {
                    return album_gone();
                };
                self.with_store("move the albums", move |store| {
                    store.place_albums(&places).map(|()| Vec::new())
                })
            }
            LibraryChange::AddTag { tag, items } => {
                let (Some(tag), items) = (store_tag(tag), media_items(&items)) else {
                    return tag_gone();
                };
                self.change_tags("add the tag", move |store| {
                    store.add_tag(tag, &items).map(ids)
                })
            }
            LibraryChange::RemoveTag { tag, items } => {
                let (Some(tag), items) = (store_tag(tag), media_items(&items)) else {
                    return tag_gone();
                };
                self.change_tags("remove the tag", move |store| {
                    store.remove_tag(tag, &items).map(ids)
                })
            }
            LibraryChange::RenameTag { tag, name } => {
                let Some(tag) = store_tag(tag) else {
                    return tag_gone();
                };
                self.change_tags("rename the tag", move |store| {
                    store.rename_tag(tag, &name).map(|()| Vec::new())
                })
            }
            LibraryChange::DeleteTag(tag) => {
                let Some(tag) = store_tag(tag) else {
                    return tag_gone();
                };
                self.change_tags("delete the tag", move |store| {
                    let deleted = store.delete_tag(tag)?;
                    let mut items: Vec<MediaItemId> =
                        deleted.into_iter().flat_map(|tag| tag.items).collect();
                    items.sort_unstable();
                    items.dedup();
                    Ok(ids(items))
                })
            }
            LibraryChange::RestoreTags(tags) => {
                let Some(tags) = tags
                    .into_iter()
                    .map(store_deleted_tag)
                    .collect::<Option<Vec<_>>>()
                else {
                    return tag_gone();
                };
                self.change_tags("restore the tag", move |store| {
                    store.restore_tags(&tags).map(ids)
                })
            }
            LibraryChange::PlaceTags(placement) => {
                let Some(placement) = store_tag_placement(placement) else {
                    return tag_gone();
                };
                self.change_tags("move the tags", move |store| {
                    store.place_tags(&placement).map(|()| Vec::new())
                })
            }
            LibraryChange::MoveToTrash(items) => {
                let items = media_items(&items);
                self.with_store("move to the Trash", move |store| {
                    store.move_to_trash(&items, now_unix()).map(ids)
                })
            }
            LibraryChange::Restore(items) => {
                let items = media_items(&items);
                self.with_store("restore from the Trash", move |store| {
                    store.restore_from_trash(&items).map(ids)
                })
            }
            LibraryChange::Relink(moves) => self.relink_to(moves),
            LibraryChange::PutBack(files) => self.put_back(files),
        }
    }

    fn replace_file(&self, item: ItemId, file: PathBuf) -> LocalFuture<Result<ItemId, String>> {
        let Some(&wanted) = media_items(&[item]).first() else {
            return Box::pin(std::future::ready(Err(
                "That photo is no longer in the library.".to_owned(),
            )));
        };
        let started = Instant::now();
        let (library, cache) = (self.library.clone(), self.cache.clone());
        // Off the library thread: the step waits on it, and on the disks.
        let replacing = on_thread("glister-replace", move || {
            replace::replace_with(&library, &organise::files::Disk, &cache, wanted, &file)
        });
        let (library, changed, indexer, scanner) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
        );
        Box::pin(async move {
            let original = replacing
                .recv()
                .await
                .map_err(|_| "Cannot replace the photo's file.".to_owned())??;
            replaced(&library, &changed, &indexer, &scanner);
            glister_profiler::profile!(
                "replace: file of item {} replaced in {:.1}ms",
                wanted.get(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(item_id(original))
        })
    }

    fn relink(&self, item: ItemId, file: PathBuf) -> LocalFuture<Result<Relinked, String>> {
        let Some(&wanted) = media_items(&[item]).first() else {
            return Box::pin(std::future::ready(Err(
                "That item is no longer in the library.".to_owned(),
            )));
        };
        let started = Instant::now();
        let relinking = self.library.run(move |opened| {
            let root = opened
                .root
                .clone()
                .ok_or_else(|| "The library has no folder yet.".to_owned())?;
            let moved = missing::relink(&mut opened.store, &root, wanted, &file)?;
            let paths = |path: fn(&missing::Moved) -> &RelativePath| {
                moved
                    .iter()
                    .map(|moved| (item_id(moved.id), path(moved).resolve(&root)))
                    .collect()
            };
            Ok::<_, String>(Relinked {
                before: paths(|moved| &moved.before),
                after: paths(|moved| &moved.after),
            })
        });
        let (library, changed, indexer) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
        );
        Box::pin(async move {
            let relinked = relinking
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??;
            self::relinked(&library, &changed, &indexer);
            glister_profiler::profile!(
                "missing: {} items relinked in {:.1}ms",
                relinked.after.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(relinked)
        })
    }

    fn missing_originals(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let started = Instant::now();
        let listed = self.library.run(|opened| {
            let files = opened
                .store
                .stored_files()
                .map_err(|error| format!("Cannot look for missing files: {error}"))?;
            Ok::<_, String>((opened.root.clone(), files))
        });
        Box::pin(async move {
            let (root, files) = listed
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??;
            // A library without a folder has no item.
            let Some(root) = root else {
                return Ok(Vec::new());
            };
            let count = files.len();
            let missing = on_thread("glister-missing", move || missing::missing(&root, &files))
                .recv()
                .await
                .map_err(|_| "Cannot look for missing files.".to_owned())??;
            glister_profiler::profile!(
                "missing: {} of {count} originals missing, looked for in {:.1}ms",
                missing.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(missing.into_iter().map(item_id).collect())
        })
    }

    fn changed_files(&self) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let started = Instant::now();
        let (library, cache) = (self.library.clone(), self.cache.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let (checking, thread) = on_joinable_thread("glister-changed", move || {
            // Only when nothing else wants the processor or the disk.
            if let Err(error) = glister_faces::priority::make_current_thread_idle() {
                eprintln!("glister: the check for changed files runs at normal priority: {error}");
            }
            changed::check(&library, &cache, &stop)
        });
        if let Some(thread) = thread {
            self.checking.replace(Some((cancel, thread)));
        }
        let (library, changed, indexer, scanner) = (
            self.library.clone(),
            self.changed.clone(),
            self.indexer.clone(),
            self.scanner.borrow().clone(),
        );
        Box::pin(async move {
            let report = checking
                .recv()
                .await
                .map_err(|_| "Cannot look for changed files.".to_owned())??;
            if !report.changed.is_empty() {
                replaced(&library, &changed, &indexer, &scanner);
            }
            glister_profiler::profile!(
                "changed: {} files changed outside Glister{}, looked for in {:.1}ms",
                report.changed.len(),
                if report.cancelled { " (stopped)" } else { "" },
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(report.changed.into_iter().map(item_id).collect())
        })
    }

    fn rebuild_thumbnails(&self, items: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        let (items, cache) = (media_items(&items), self.cache.clone());
        // Off the main loop: removing them waits on the disk.
        let forgetting = on_thread("glister-thumbnails", move || {
            replace::forget_thumbnails(&cache, &items);
        });
        Box::pin(async move {
            forgetting
                .recv()
                .await
                .map_err(|_| "Cannot rebuild the thumbnails.".to_owned())
        })
    }

    fn remove_from_library(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let items = media_items(&items);
        let cache = self.cache.clone();
        let removal = self.library.run(move |opened| {
            // A library without a folder has no item to remove.
            let Some(root) = opened.root.clone() else {
                return Ok(Vec::new());
            };
            missing::remove_missing(&mut opened.store, &root, &cache, &items)
        });
        let files = Rc::clone(&self.files);
        Box::pin(async move {
            let removed: Vec<ItemId> = removal
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??
                .into_iter()
                .map(item_id)
                .collect();
            let mut files = files.borrow_mut();
            for item in &removed {
                files.remove(item);
            }
            eprintln!(
                "glister: {} items whose original was missing removed from the library",
                removed.len()
            );
            Ok(removed)
        })
    }

    fn trash(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        let read = self.library.run(read_trash);
        let files = Rc::clone(&self.files);
        Box::pin(async move {
            let (items, thumbnail_files) = read
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??;
            install(&files, thumbnail_files);
            Ok(items)
        })
    }

    fn trash_size(&self) -> LocalFuture<Result<u64, String>> {
        self.with_store("read the Trash", |store| store.trash_size())
    }

    fn search(&self, query: String) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.with_store("search", move |store| {
            let started = Instant::now();
            let found = store.search(&query)?;
            glister_profiler::profile!(
                "search: {} found in {:.2}ms",
                found.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(found.into_iter().map(item_id).collect())
        })
    }

    fn on_this_day(&self, today: LocalDateTime) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let today = glister_domain::LocalDateTime::from_seconds(today.0);
        self.with_store("read the photos of this day", move |store| {
            let started = Instant::now();
            let found = store.on_this_day(today)?;
            glister_profiler::profile!(
                "on this day: {} found in {:.2}ms",
                found.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(found.into_iter().map(item_id).collect())
        })
    }

    fn nearby(&self, item: ItemId, metres: u32) -> LocalFuture<Result<NearbyItems, String>> {
        let Some(centre) = media_items(&[item]).first().copied() else {
            return Box::pin(std::future::ready(Ok(NearbyItems::default())));
        };
        self.with_store("find the pictures nearby", move |store| {
            let started = Instant::now();
            let found = store.items_near(centre, f64::from(metres) / 1000.0)?;
            glister_profiler::profile!(
                "nearby: {} found within {metres} m in {:.2}ms",
                found.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            let place = store
                .item_labels(&[centre])?
                .into_iter()
                .next()
                .and_then(|labels| labels.place);
            Ok(NearbyItems {
                place,
                items: found.into_iter().map(item_id).collect(),
            })
        })
    }

    fn located(&self) -> LocalFuture<Result<Vec<Located>, String>> {
        self.with_store("read where the pictures were taken", |store| {
            let started = Instant::now();
            let located = store.located_items()?;
            glister_profiler::profile!(
                "map: {} located items read in {:.2}ms",
                located.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            Ok(located
                .into_iter()
                .map(|(item, point)| Located {
                    id: item_id(item),
                    position: Position {
                        latitude: point.latitude,
                        longitude: point.longitude,
                    },
                })
                .collect())
        })
    }

    fn delete_for_good(&self, items: Vec<ItemId>) -> LocalFuture<Result<Vec<ItemId>, String>> {
        let items = media_items(&items);
        let (library, cache) = (self.library.clone(), self.cache.clone());
        // On a thread of its own, to wait for the files lock: no file is
        // deleted while another change (a file put back, a move) is
        // between a file's names. The lock is taken before the library
        // thread is asked, never on it: its holders wait for that thread.
        let deletion = on_thread("glister-trash", move || {
            let _files = library.lock_files();
            let deleting = library.run(move |opened| {
                // A library without a root has no item to delete.
                let Some(root) = opened.root.clone() else {
                    return Ok(trash::Emptied::default());
                };
                let emptied = trash::delete_for_good(&mut opened.store, &root, &cache, &items);
                if let Ok(emptied) = &emptied
                    && (emptied.kept() > 0 || emptied.sidecars_kept > 0)
                {
                    trash::log("Delete permanently", emptied);
                }
                emptied
            });
            deleting
                .recv_blocking()
                .map_err(|_| "The library is not open.".to_owned())?
        });
        let files = Rc::clone(&self.files);
        Box::pin(async move {
            let emptied = deletion
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())??;
            let deleted: Vec<ItemId> = emptied.deleted.into_iter().map(item_id).collect();
            let mut files = files.borrow_mut();
            for item in &deleted {
                files.remove(item);
            }
            Ok(deleted)
        })
    }

    fn duplicates(&self) -> LocalFuture<Result<Vec<DuplicateGroup>, String>> {
        let read = self.library.run(|opened| {
            // A library without a folder has no photo.
            let Some(root) = opened.root.clone() else {
                return Ok(Vec::new());
            };
            duplicates::groups(&opened.store, &root)
                .map_err(|error| format!("Cannot look for duplicates: {error}"))
        });
        Box::pin(async move {
            read.recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
        })
    }

    fn duplicates_changed(&self) -> LocalFuture<()> {
        let signed = self.signed.clone();
        Box::pin(async move {
            if signed.recv().await.is_err() {
                // The signer is gone: nothing more will change.
                std::future::pending::<()>().await;
            }
            // Batches stored meanwhile are one change.
            while signed.try_recv().is_ok() {}
        })
    }

    fn keep_duplicate(&self, group: Vec<ItemId>, keep: ItemId) -> LocalFuture<Result<(), String>> {
        let (group, keep) = (media_items(&group), media_items(&[keep]));
        self.with_store("keep this copy", move |store| match keep.first() {
            Some(&keep) => store.keep_duplicate(&group, keep),
            None => Ok(()),
        })
    }

    fn dismiss_duplicates(&self, group: Vec<ItemId>) -> LocalFuture<Result<(), String>> {
        let group = media_items(&group);
        self.with_store("mark these as not duplicates", move |store| {
            store.dismiss_duplicates(&group)
        })
    }

    fn remove_duplicates(
        &self,
        removals: Vec<DuplicateRemoval>,
    ) -> LocalFuture<Result<RemovedDuplicates, String>> {
        let removed = self.library.run(move |opened| {
            duplicates::remove(
                &mut opened.store,
                opened.root.as_deref(),
                &removals,
                now_unix(),
            )
        });
        let (library, changed, sidecars, files) = (
            self.library.clone(),
            self.changed.clone(),
            self.sidecars.clone(),
            Rc::clone(&self.files),
        );
        Box::pin(async move {
            let (removed, turned) = removed
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot move the copies to the Trash: {error}"))?;
            if !turned.is_empty() {
                // Before the interface asks for their pictures again.
                show_turned(&files, &turned);
                let _ = changed.try_send(Reload::Now);
            }
            // Tags and orientations passed on go to the kept items' sidecars.
            if !removed.tagged.is_empty() || !turned.is_empty() {
                sidecars.request(&library);
            }
            Ok(removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_open_error_reaches_the_timeline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        std::fs::write(&database, b"invalid database").expect("write fixture");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let error = context
                    .block_on(source.timeline())
                    .expect_err("open failed");
                assert!(error.contains("Cannot open the library"), "{error}");
                assert!(error.contains("not a database"), "{error}");
            })
            .expect("thread default context");
    }

    /// 2012-03-12 at noon.
    const NOON: i64 = 1_331_553_600;

    /// `item`, in the Trash since `trashed_at`.
    fn trashed(item: glister_domain::MediaItem, trashed_at: i64) -> glister_domain::MediaItem {
        glister_domain::MediaItem {
            trashed_at_unix: Some(trashed_at),
            ..item
        }
    }

    fn photo(path: &str, captured: i64) -> glister_domain::MediaItem {
        glister_domain::MediaItem {
            kind: MediaKind::Photo,
            path: glister_domain::RelativePath::new(path).expect("path"),
            file_size: 3_400_000,
            mime_type: "image/jpeg".to_owned(),
            captured: Some(glister_domain::CaptureTime {
                local: glister_domain::LocalDateTime::from_seconds(captured),
                utc_offset: None,
            }),
            imported_at_unix: 1_800_000_000,
            import_batch: 1_800_000_000,
            pixel_size: glister_domain::PixelSize::new(4000, 3000),
            orientation: glister_domain::Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: None,
            title: None,
            comment: None,
            event: None,
            facts: glister_domain::CaptureFacts::default(),
        }
    }

    #[test]
    fn a_rotation_turns_the_photo_at_once_and_is_put_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        {
            let mut store = glister_library_store::LibraryStore::open(&database).expect("store");
            store.set_library_root(dir.path()).expect("root");
            let item = glister_domain::MediaItem {
                pixel_size: glister_domain::PixelSize::new(64, 48),
                ..photo("a.jpg", NOON)
            };
            store.insert_items(&[item]).expect("items");
        }
        let bytes = crate::folder_import::tests::photo((2012, 3, 12), 120);
        std::fs::write(dir.path().join("a.jpg"), &bytes).expect("picture");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let first = context.block_on(source.timeline()).expect("timeline");
                let id = first[0].id;
                assert!(first[0].aspect_ratio > 1.0);
                let shown = |source: &StoreSource| {
                    let files = source.files.borrow();
                    files[&id]
                        .edited
                        .as_ref()
                        .map(|edited| edited.orientation())
                };
                assert_eq!(shown(&source), None);

                let rotated = context
                    .block_on(source.rotate(vec![id, ItemId(u64::MAX)], Turn::Right))
                    .expect("rotated");
                // Made turned from now on, before the timeline is read.
                assert_eq!(
                    shown(&source),
                    Some(glister_media::metadata::Orientation::Rotate90)
                );
                assert_eq!(rotated.after.len(), 1);
                assert_eq!((rotated.after[0].id, rotated.after[0].orientation), (id, 6));
                assert_eq!(rotated.before[0].orientation, 1);
                let reloaded = context.block_on(source.timeline()).expect("timeline");
                assert!(reloaded[0].aspect_ratio < 1.0);

                // The sidecar follows; the picture is never written.
                let sidecar = dir.path().join("a.jpg.xmp");
                let written = || {
                    std::fs::read_to_string(&sidecar)
                        .is_ok_and(|text| text.contains("tiff:Orientation=\"6\""))
                };
                let waiting = Instant::now();
                while !written() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(written());

                // Undone: as its file says again, the sidecar gone.
                let restored = context
                    .block_on(source.restore_orientations(rotated.before))
                    .expect("restored");
                assert_eq!(restored, [id]);
                assert_eq!(shown(&source), None);
                let reloaded = context.block_on(source.timeline()).expect("timeline");
                assert!(reloaded[0].aspect_ratio > 1.0);
                let waiting = Instant::now();
                while sidecar.exists() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!sidecar.exists());
                assert_eq!(
                    std::fs::read(dir.path().join("a.jpg")).expect("picture"),
                    bytes
                );
            })
            .expect("thread default context");
    }

    #[test]
    fn an_edit_shows_at_once_and_undoing_it_puts_the_photo_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        {
            let mut store = glister_library_store::LibraryStore::open(&database).expect("store");
            store.set_library_root(dir.path()).expect("root");
            let item = glister_domain::MediaItem {
                pixel_size: glister_domain::PixelSize::new(64, 48),
                ..photo("a.jpg", NOON)
            };
            store.insert_items(&[item]).expect("items");
        }
        let bytes = crate::folder_import::tests::photo((2012, 3, 12), 120);
        std::fs::write(dir.path().join("a.jpg"), &bytes).expect("picture");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let first = context.block_on(source.timeline()).expect("timeline");
                let id = first[0].id;
                let edits = |source: &StoreSource| {
                    let files = source.files.borrow();
                    files[&id]
                        .edited
                        .as_ref()
                        .map(|edited| edited.edits().clone())
                };
                assert_eq!(edits(&source), None);

                let editor = context
                    .block_on(source.edit(id, 32))
                    .expect("the photo opens");
                assert_eq!(editor.colours(), Colours::default());
                // The picture at the size asked, every pixel counted.
                let original = editor.original();
                assert_eq!((original.width(), original.height()), (32, 24));
                assert_eq!(editor.histogram().iter().sum::<u64>(), 32 * 24);
                let brighter = Colours {
                    exposure: 4.0,
                    ..Colours::default()
                };
                let preview = context
                    .block_on(editor.preview(brighter))
                    .expect("a preview");
                assert_eq!((preview.width(), preview.height()), (32, 24));

                let changed = context
                    .block_on(source.set_colours(id, brighter))
                    .expect("stored");
                assert_eq!(changed.before.edits, None);
                assert!(changed.after.edits.is_some());
                // Shown with it from now on, and read by the editor.
                assert_eq!(
                    edits(&source)
                        .and_then(|edits| edits.adjustments)
                        .map(|a| a.exposure),
                    // Half the slider is a stop.
                    Some(4.0 / 50.0)
                );
                assert_eq!(editor.colours(), brighter);

                let reverted = context.block_on(source.revert_edits(id)).expect("reverted");
                assert_eq!(reverted.after.edits.as_deref(), Some(""));
                assert!(edits(&source).is_some_and(|edits| edits.is_empty()));
                assert_eq!(editor.colours(), Colours::default());

                // Undone twice: as its file says again.
                let restored = context
                    .block_on(source.restore_edits(vec![reverted.before]))
                    .expect("restored");
                assert_eq!(restored, [id]);
                assert_eq!(editor.colours(), brighter);
                context
                    .block_on(source.restore_edits(vec![changed.before]))
                    .expect("restored");
                assert_eq!(edits(&source), None);
                assert_eq!(editor.colours(), Colours::default());
                let reloaded = context.block_on(source.timeline()).expect("timeline");
                assert!(reloaded[0].aspect_ratio > 1.0);
                assert_eq!(
                    std::fs::read(dir.path().join("a.jpg")).expect("picture"),
                    bytes
                );
            })
            .expect("thread default context");
    }

    #[test]
    fn a_place_set_by_hand_is_named_at_once_and_goes_to_the_sidecar_and_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        {
            let mut store = glister_library_store::LibraryStore::open(&database).expect("store");
            store.set_library_root(dir.path()).expect("root");
            store
                .insert_items(&[photo("a.jpg", 1_331_553_600), photo("b.jpg", 1_331_467_200)])
                .expect("items");
        }
        let picture = dir.path().join("a.jpg");
        std::fs::write(&picture, b"picture").expect("picture");
        let index = dir.path().join("places.bin");
        let town =
            |latitude, longitude, name: &str, region: &str, country: &str| glister_places::Entry {
                latitude,
                longitude,
                name: name.to_owned(),
                region: Some(region.to_owned()),
                country: country.to_owned(),
                population: 5_000,
            };
        std::fs::write(
            &index,
            glister_places::build_index(&[
                town(48.8566, 2.3522, "Paris", "Île-de-France", "France"),
                town(33.66, -95.55, "Paris", "Texas", "United States"),
                town(45.764, 4.8357, "Lyon", "Auvergne-Rhône-Alpes", "France"),
            ]),
        )
        .expect("index");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let timeline = context.block_on(source.timeline()).expect("timeline");
                let (a, b) = (timeline[0].id, timeline[1].id);
                // Without the index, there is nothing to choose from.
                assert_eq!(
                    context.block_on(source.find_places("par".to_owned())),
                    Err("Place names are not installed.".to_owned())
                );
                source.use_places(index);
                // The index is read on a thread of its own.
                let waiting = Instant::now();
                let mut found = context.block_on(source.find_places("par".to_owned()));
                while found.is_err() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                    found = context.block_on(source.find_places("par".to_owned()));
                }
                let found = found.expect("found");
                let labels: Vec<&str> = found.iter().map(|place| place.label.as_str()).collect();
                assert_eq!(
                    labels,
                    [
                        "Paris, Île-de-France, France",
                        "Paris, Texas, United States"
                    ]
                );
                let places = context
                    .block_on(source.selection_places(vec![a, b]))
                    .expect("read");
                assert_eq!(places.unlocated, [a, b]);
                assert_eq!((places.located, places.places.len()), (0, 0));

                let paris = found[0].position;
                let changed = context
                    .block_on(source.set_place(vec![a], paris))
                    .expect("set");
                assert_eq!(changed.before.len(), 1);
                assert_eq!(
                    (changed.before[0].id, changed.before[0].position),
                    (a, None)
                );
                assert_eq!(changed.after[0].position, Some(paris));
                // Named within the change: whoever looks next sees it.
                let details = context.block_on(source.details(a)).expect("details");
                assert_eq!(
                    details.place_name.as_deref(),
                    Some("Paris, Île-de-France, France")
                );
                let places = context
                    .block_on(source.selection_places(vec![a, b]))
                    .expect("read");
                assert_eq!(places.unlocated, [b]);
                assert_eq!(places.places, [found[0].clone()]);
                // The library uses it now: it comes first whatever its name.
                let again = context
                    .block_on(source.set_place(vec![a], paris))
                    .expect("set");
                assert!(again.before.is_empty() && again.after.is_empty());

                // The sidecar follows, written on its own thread, and
                // states the position as the library reads it back.
                let sidecar = dir.path().join("a.jpg.xmp");
                let stated = || {
                    glister_media::metadata::read_sidecar(&sidecar)
                        .and_then(|sidecar| sidecar.position)
                };
                let waiting = Instant::now();
                while stated().is_none() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let (latitude, longitude) = stated().expect("written");
                assert!((latitude - paris.latitude).abs() < 1e-7, "{latitude}");
                assert!((longitude - paris.longitude).abs() < 1e-7, "{longitude}");
                let text = std::fs::read_to_string(&sidecar).expect("sidecar");
                assert!(text.contains("exif:GPSLatitude=\"48,51."), "{text}");
                assert!(text.contains("exif:GPSLongitude=\"2,21."), "{text}");

                // Undone, the item has no place again, and its sidecar
                // states none.
                let restored = context
                    .block_on(source.restore_places(changed.before))
                    .expect("restored");
                assert_eq!(restored, [a]);
                let details = context.block_on(source.details(a)).expect("details");
                assert_eq!((details.position, details.place_name), (None, None));
                let waiting = Instant::now();
                while stated().is_some() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(stated(), None);
                assert_eq!(std::fs::read(&picture).expect("picture"), b"picture");
            })
            .expect("thread default context");
    }

    #[test]
    fn a_date_change_reaches_the_timeline_at_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        {
            let mut store = glister_library_store::LibraryStore::open(&database).expect("store");
            store.set_library_root(dir.path()).expect("root");
            // 2012-03-12 and 2012-03-11, at noon.
            store
                .insert_items(&[photo("a.jpg", 1_331_553_600), photo("b.jpg", 1_331_467_200)])
                .expect("items");
        }
        // Each file states its date: whenever the indexer first reads it
        // (before the change, while it holds, or once it is undone), that
        // date is the file's own, not an edit to mirror in a sidecar.
        let pictures = [
            (
                dir.path().join("a.jpg"),
                crate::folder_import::tests::photo((2012, 3, 12), 120),
            ),
            (
                dir.path().join("b.jpg"),
                crate::folder_import::tests::photo((2012, 3, 11), 60),
            ),
        ];
        for (picture, bytes) in &pictures {
            std::fs::write(picture, bytes).expect("picture");
        }
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let first = context.block_on(source.timeline()).expect("timeline");
                let newest = first[0].id;
                // Sharing names the originals, in the order asked; an
                // unknown item has none.
                let ids = [first[1].id, ItemId(u64::MAX), newest];
                assert_eq!(
                    source.originals(&ids),
                    [pictures[1].0.clone(), pictures[0].0.clone()]
                );

                let started = Instant::now();
                // A change from the indexer, waiting its delay, does not
                // hold the user's change back.
                source.changed.try_send(Reload::Soon).expect("sent");
                let changed = context
                    .block_on(source.change_dates(vec![newest], DateChange::Year(1990)))
                    .expect("changed");
                let reloaded = context.block_on(source.timeline()).expect("timeline");

                assert!(started.elapsed() < RELOAD_DELAY, "{:?}", started.elapsed());
                // 1990-03-12 at noon, now the oldest.
                assert_eq!(changed.times, [(newest, LocalDateTime(637_243_200))]);
                assert_eq!(reloaded[1].id, newest);
                assert_eq!(reloaded[1].captured_at, LocalDateTime(637_243_200));
                // The same year again changes nothing: nothing to undo.
                let again = context
                    .block_on(source.change_dates(vec![newest], DateChange::Year(1990)))
                    .expect("changed");
                assert!(again.times.is_empty(), "{:?}", again.times);
                assert!(again.before.is_empty() && again.after.is_empty());

                // The sidecar follows, written on its own thread.
                let sidecar = dir.path().join("a.jpg.xmp");
                let written = || {
                    std::fs::read_to_string(&sidecar)
                        .is_ok_and(|text| text.contains("\"1990-03-12T12:00:00\""))
                };
                let waiting = Instant::now();
                while !written() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(written());

                // Undone, the item is back where it was, and the sidecar
                // Glister made for it is gone.
                let restored = context
                    .block_on(source.restore_dates(changed.before))
                    .expect("restored");
                let reloaded = context.block_on(source.timeline()).expect("timeline");
                assert_eq!(restored, [(newest, LocalDateTime(1_331_553_600))]);
                assert_eq!(reloaded[0].id, newest);
                let waiting = Instant::now();
                while sidecar.exists() && waiting.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert!(!sidecar.exists());
                for (picture, bytes) in &pictures {
                    assert_eq!(&std::fs::read(picture).expect("picture"), bytes);
                }
            })
            .expect("thread default context");
    }

    #[test]
    fn the_trash_empties_itself_once_the_library_opens_then_on_demand() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).expect("root");
        for name in ["expired.jpg", "recent.jpg", "kept.jpg"] {
            std::fs::write(root.join(name), b"photo").expect("file");
        }
        let database = dir.path().join("library.db");
        let ids = {
            let mut store = LibraryStore::open(&database).expect("store");
            store.set_library_root(&root).expect("root");
            let expired = now_unix() - glister_domain::TRASH_RETENTION_SECONDS - 60;
            store
                .insert_items(&[
                    trashed(photo("expired.jpg", NOON), expired),
                    trashed(photo("recent.jpg", NOON), now_unix()),
                    photo("kept.jpg", NOON),
                ])
                .expect("insert")
        };
        let [recent, kept] = [ids[1], ids[2]].map(item_id);
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                let timeline = context.block_on(source.timeline()).expect("timeline");
                assert_eq!(
                    timeline.iter().map(|item| item.id).collect::<Vec<_>>(),
                    [kept]
                );
                // Read after the expired item went.
                let trash = context.block_on(source.trash()).expect("trash");
                assert_eq!(
                    trash.iter().map(|item| item.id).collect::<Vec<_>>(),
                    [recent]
                );
                assert!(!root.join("expired.jpg").exists());
                assert!(source.files.borrow().contains_key(&recent));

                context
                    .block_on(source.change(LibraryChange::MoveToTrash(vec![kept])))
                    .expect("moved");
                context
                    .block_on(source.change(LibraryChange::Restore(vec![kept])))
                    .expect("restored");
                // Not in the Trash: never deleted.
                let deleted = context
                    .block_on(source.delete_for_good(vec![recent, kept]))
                    .expect("deleted");
                assert_eq!(deleted, [recent]);
                assert!(!root.join("recent.jpg").exists());
                assert!(root.join("kept.jpg").exists());
                assert!(!source.files.borrow().contains_key(&recent));
            })
            .expect("thread default context");
    }

    #[test]
    fn a_tag_reaches_the_inspector_and_the_sidecar_and_leaves_both_once_undone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let database = dir.path().join("library.db");
        let ids = {
            let mut store = LibraryStore::open(&database).expect("store");
            store.set_library_root(dir.path()).expect("root");
            store.insert_items(&[photo("a.jpg", NOON)]).expect("items")
        };
        let picture = dir.path().join("a.jpg");
        std::fs::write(&picture, b"picture").expect("picture");
        let sidecar = dir.path().join("a.jpg.xmp");
        let wait_for = |done: &dyn Fn() -> bool| {
            let waiting = Instant::now();
            while !done() && waiting.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(done());
        };
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                let source = StoreSource::open(
                    database,
                    ThumbnailCache::new(dir.path().join("cache")),
                    Vec::new(),
                );
                context.block_on(source.timeline()).expect("timeline");
                let item = item_id(ids[0]);

                let tag = context
                    .block_on(source.create_tag("Trip".to_owned(), vec![item]))
                    .expect("created");

                let tags = context.block_on(source.tags()).expect("tags");
                assert_eq!(
                    tags,
                    [Tag {
                        id: tag,
                        parent: None,
                        name: "Trip".to_owned(),
                        count: 1
                    }]
                );
                let details = context.block_on(source.details(item)).expect("details");
                assert_eq!(details.tags, ["Trip"]);
                wait_for(&|| {
                    std::fs::read_to_string(&sidecar)
                        .is_ok_and(|text| text.contains("<rdf:li>Trip</rdf:li>"))
                });

                // Deleted then restored: the same tag, on the same item.
                let deleted = context.block_on(source.delete_tag(tag)).expect("deleted");
                assert_eq!(
                    context
                        .block_on(source.change(LibraryChange::RestoreTags(deleted)))
                        .expect("restored"),
                    [item]
                );
                assert_eq!(
                    context.block_on(source.tag_items(tag)).expect("items"),
                    [item]
                );

                // Moved into a new folder: its path in the sidecar follows,
                // there and back.
                let moved = context
                    .block_on(source.move_tags(vec![tag], None, Some("Travel".to_owned())))
                    .expect("moved");
                wait_for(&|| {
                    std::fs::read_to_string(&sidecar)
                        .is_ok_and(|text| text.contains("<rdf:li>Travel|Trip</rdf:li>"))
                });
                context
                    .block_on(source.change(LibraryChange::PlaceTags(moved.before)))
                    .expect("moved back");
                wait_for(&|| {
                    std::fs::read_to_string(&sidecar).is_ok_and(|text| !text.contains("Travel"))
                });
                assert_eq!(context.block_on(source.tags()).expect("tags").len(), 1);

                // Undone: the tag goes, out of the sidecar too. (The
                // picture has no date of its own: the library's, an edit,
                // stays there.)
                context
                    .block_on(source.change(LibraryChange::DeleteTag(tag)))
                    .expect("deleted");
                wait_for(&|| {
                    std::fs::read_to_string(&sidecar)
                        .is_ok_and(|text| !text.contains("Trip") && !text.contains("subject"))
                });
                assert_eq!(std::fs::read(&picture).expect("picture"), b"picture");
            })
            .expect("thread default context");
    }

    #[test]
    fn the_short_edge_follows_the_aspect_ratio() {
        assert_eq!(short_edge(256, 4.0 / 3.0), 192);
        assert_eq!(short_edge(256, 3.0 / 4.0), 192);
        assert_eq!(short_edge(256, 1.0), 256);
        assert_eq!(short_edge(128, 0.0), 1);
    }
}
