// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! People for the user interface: [`StorePeople`] implements
//! [`PeopleSource`] over the library store, the face scanner and the face
//! crops.
//!
//! - **Reads** run on the library thread ([`Library`]), whose connection
//!   reads a snapshot and never waits for a writer.
//! - **Changes** run in order on a thread of their own, with a connection
//!   that waits as long as it takes for the write lock, which a face
//!   scanner batch holds while it stores what it found. The window stays
//!   usable, and the change lands once the lock is free. Each change is a
//!   user fact, which no later scan undoes. The application keeps running
//!   until the changes made are stored, even once its last window is
//!   closed.
//! - **The recompute** of the automatic assignments and groups after
//!   changes runs on another thread, one at a time, without the write lock
//!   (issue #56): it takes seconds in a large library, and never holds up
//!   the next change.
//! - **The scanner** runs in the background while the window is open and
//!   scans again when People is turned on, a face is drawn, or a Shotwell
//!   import adds items.
//!
//! Every message about people, the scan and the changes reaches the
//! interface through [`PeopleSource::changed`].
//!
//! Faces are found and stored in the photo as its file shows it: the
//! scanner and the face crops decode the original, upright by its own
//! orientation, never with Shotwell's edits. The viewer shows a photo
//! edited in Shotwell edited, so a photo's faces are moved into the edited
//! picture for it, and a face drawn there back into the original's frame
//! before it is stored ([`glister_media::FaceFrames`]).

use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use glister_domain::MediaItemId;
use glister_face_scanner::{ScanState, Scanner};
use glister_faces::Models;
use glister_faces::geometry::Rect;
use glister_faces::people::{Correction, Status, Thresholds};
use glister_library_store::{FaceDetails, FaceInPhoto, LibraryStore, StoreError};
use glister_media::{Edited, Fractions};
use glister_ui_gtk::people_source::{
    FaceBox, FaceId, FaceInfo, FaceRef, Group, GroupId, PeopleChange, PeopleOverview, PeopleSource,
    Person, PersonId, ScanStatus,
};
use glister_ui_gtk::source::{ItemId, LocalFuture};
use gtk::gio::prelude::ApplicationExtManual;
use gtk::{gdk, gio, glib};

use crate::{
    face_crops::{CropEraser, FaceCrops, Region, face_cache},
    library::Library,
    people,
    source::{ThumbnailFile, texture},
};

/// How long a change waits for the face scanner's write lock before it
/// fails: far longer than a batch holds it.
const CHANGE_BUSY_TIMEOUT: Duration = Duration::from_mins(2);
/// How long quitting waits for the face scanner to store the answers it
/// received and for its worker to exit. Answers not stored by then are
/// scanned again at the next launch.
const SCANNER_STOP_WAIT: Duration = Duration::from_secs(5);

/// What the change thread does.
enum Write {
    Change(PeopleChange),
    Enable(bool),
    DeleteAll,
}

struct WriteJob {
    write: Write,
    /// For a face drawn on a photo shown with Shotwell's edits: those
    /// edits and the photo's file, to store the face in the original's
    /// frame.
    edited: Option<EditedFile>,
    reply: async_channel::Sender<Result<(), String>>,
}

/// A photo shown with Shotwell's edits, and its file.
struct EditedFile {
    edited: Arc<Edited>,
    path: PathBuf,
}

impl EditedFile {
    /// `face`, found or drawn in the frame `from_original` says, in the
    /// other frame; `None` when it cannot be placed there.
    fn moved(&self, face: FaceBox, from_original: bool) -> Option<FaceBox> {
        let frames = self.edited.face_frames(&self.path)?;
        let face = Fractions {
            x: face.x,
            y: face.y,
            width: face.width,
            height: face.height,
        };
        let moved = if from_original {
            frames.to_edited(face)
        } else {
            frames.to_original(face)
        }?;
        Some(FaceBox {
            x: moved.x,
            y: moved.y,
            width: moved.width,
            height: moved.height,
        })
    }
}

pub struct StorePeople {
    library: Library,
    /// The timeline's items and their files, shared with the source.
    files: Rc<RefCell<HashMap<ItemId, ThumbnailFile>>>,
    writes: mpsc::Sender<WriteJob>,
    crops: FaceCrops,
    status: Arc<Mutex<ScanStatus>>,
    events: async_channel::Receiver<()>,
    /// Stopped by [`StorePeople::stop_scanner`] as the application exits.
    scanner: Option<Rc<Scanner>>,
}

impl StorePeople {
    /// People of the library at `database`, read through `library`. Starts
    /// the face scanner with the models in `models`.
    pub(crate) fn new(
        library: Library,
        files: Rc<RefCell<HashMap<ItemId, ThumbnailFile>>>,
        database: &Path,
        models: Option<PathBuf>,
    ) -> Self {
        // Coalesced: one pending message stands for any number of changes.
        let (notify, events) = async_channel::bounded(1);
        let status = Arc::new(Mutex::new(ScanStatus::Off));
        let scanner = match people::scan_config(database, models) {
            Ok(config) => {
                let (status, notify) = (Arc::clone(&status), notify.clone());
                Some(Rc::new(Scanner::start(config, move |state| {
                    report_scan(&state);
                    *status.lock().expect("scan status") = match state {
                        ScanState::Scanning(progress) => ScanStatus::Scanning {
                            scanned: progress.scanned + progress.failed + progress.skipped,
                            total: progress.total,
                            paused: progress.paused,
                        },
                        ScanState::Idle => ScanStatus::Done,
                        ScanState::Failed(error) => ScanStatus::Failed(error),
                    };
                    let _ = notify.try_send(());
                })))
            }
            Err(error) => {
                eprintln!("glister: the face scanner cannot start: {error}");
                *status.lock().expect("scan status") = ScanStatus::Failed(error);
                None
            }
        };
        let crops = FaceCrops::new(face_cache());
        Self {
            library,
            files,
            writes: spawn_writer(database.to_owned(), crops.eraser(), notify),
            crops,
            status,
            events,
            scanner,
        }
    }

    /// Stops the face scanner for good, as the application exits, waiting
    /// a few seconds at most for it to store what it found.
    pub fn stop_scanner(&self) {
        if let Some(scanner) = &self.scanner
            && !scanner.stop(SCANNER_STOP_WAIT)
        {
            eprintln!(
                "glister: the face scanner did not stop within {} s; its last answers will be \
                 scanned again",
                SCANNER_STOP_WAIT.as_secs()
            );
        }
    }

    /// The face scanner, if it started, without keeping it running.
    pub(crate) fn scanner(&self) -> Weak<Scanner> {
        self.scanner.as_ref().map_or_else(Weak::new, Rc::downgrade)
    }

    fn path(&self, item: ItemId) -> Option<PathBuf> {
        self.files.borrow().get(&item).map(|file| file.path.clone())
    }

    /// `item`'s Shotwell edits and file, if it is shown edited.
    fn edited(&self, item: ItemId) -> Option<EditedFile> {
        let files = self.files.borrow();
        let file = files.get(&item)?;
        Some(EditedFile {
            edited: Arc::clone(file.edited.as_ref()?),
            path: file.path.clone(),
        })
    }

    fn read<T: Send + 'static>(
        &self,
        what: &'static str,
        read: impl FnOnce(&LibraryStore) -> Result<T, StoreError> + Send + 'static,
    ) -> LocalFuture<Result<T, String>> {
        let started = std::time::Instant::now();
        let result = self.library.run(move |opened| read(&opened.store));
        Box::pin(async move {
            let result = result
                .recv()
                .await
                .map_err(|_| "The library is not open.".to_owned())?
                .map_err(|error| format!("Cannot read People: {error}"));
            glister_profiler::profile!(
                "people: {what} read in {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
            result
        })
    }

    fn write(&self, write: Write) -> async_channel::Receiver<Result<(), String>> {
        let edited = match &write {
            Write::Change(PeopleChange::Draw { item, .. }) => self.edited(*item),
            _ => None,
        };
        let (reply, stored) = async_channel::bounded(1);
        let _ = self.writes.send(WriteJob {
            write,
            edited,
            reply,
        });
        until_stored(stored)
    }
}

/// The answer to a change, `stored`, passed on by the GTK thread, which
/// holds the application until it comes: closing the last window while a
/// change waits for the write lock does not lose the change.
fn until_stored(
    stored: async_channel::Receiver<Result<(), String>>,
) -> async_channel::Receiver<Result<(), String>> {
    let (forward, result) = async_channel::bounded(1);
    let hold = gio::Application::default().map(|application| application.hold());
    glib::spawn_future_local(async move {
        let _ = forward.try_send(stored.recv().await.unwrap_or(Err(stopped())));
        drop(hold);
    });
    result
}

fn report_scan(state: &ScanState) {
    match state {
        ScanState::Scanning(progress) => glister_profiler::profile!(
            "people: {} of {} photos scanned, {} faces, {} failed, {} skipped{}",
            progress.scanned,
            progress.total,
            progress.faces,
            progress.failed,
            progress.skipped,
            if progress.paused {
                ", paused on battery"
            } else {
                ""
            }
        ),
        ScanState::Idle => glister_profiler::profile!("people: scanner idle"),
        ScanState::Failed(_) => {}
    }
}

fn item_id(item: MediaItemId) -> ItemId {
    ItemId(item.get() as u64)
}

fn media_item(item: ItemId) -> Option<MediaItemId> {
    MediaItemId::new(i64::try_from(item.0).ok()?)
}

fn face_box(rect: Rect) -> FaceBox {
    FaceBox {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

fn face_ref(face: &FaceInPhoto) -> FaceRef {
    FaceRef {
        id: FaceId(face.face),
        item: item_id(face.item),
        bounds: face_box(face.bounds),
    }
}

fn face_info(details: &FaceDetails) -> FaceInfo {
    FaceInfo {
        face: face_ref(&details.face),
        ignored: details.status == Status::Ignored,
        person: details
            .person
            .map(|(person, confirmed)| (PersonId(person), confirmed)),
    }
}

fn face_infos(faces: Vec<FaceDetails>) -> Vec<FaceInfo> {
    faces.iter().map(face_info).collect()
}

impl PeopleSource for StorePeople {
    fn enabled(&self) -> LocalFuture<Result<bool, String>> {
        self.read("setting", LibraryStore::people_enabled)
    }

    fn set_enabled(&self, enabled: bool) -> LocalFuture<Result<(), String>> {
        let result = self.write(Write::Enable(enabled));
        let scanner = self.scanner.clone();
        Box::pin(async move {
            let result = result.recv().await.unwrap_or(Err(stopped()));
            if result.is_ok()
                && enabled
                && let Some(scanner) = scanner
            {
                scanner.rescan();
            }
            result
        })
    }

    fn delete_all(&self) -> LocalFuture<Result<(), String>> {
        let result = self.write(Write::DeleteAll);
        Box::pin(async move { result.recv().await.unwrap_or(Err(stopped())) })
    }

    fn changed(&self) -> LocalFuture<()> {
        let events = self.events.clone();
        Box::pin(async move {
            if events.recv().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
    }

    fn scan_status(&self) -> ScanStatus {
        self.status.lock().expect("scan status").clone()
    }

    fn overview(&self) -> LocalFuture<Result<PeopleOverview, String>> {
        self.read("overview", |store| {
            let people = store
                .people()?
                .into_iter()
                .map(|person| Person {
                    id: PersonId(person.id),
                    name: person.name,
                    hidden: person.hidden,
                    photos: person.photos,
                    cover: person.cover.as_ref().map(face_ref),
                    cover_chosen: person.cover_chosen,
                })
                .collect();
            let groups = store
                .unnamed_groups()?
                .into_iter()
                .map(|group| Group {
                    id: GroupId(group.cluster),
                    faces: group.faces,
                    cover: face_ref(&group.cover),
                    suggestion: group.suggestion.map(PersonId),
                })
                .collect();
            Ok(PeopleOverview { people, groups })
        })
    }

    fn person_items(&self, person: PersonId) -> LocalFuture<Result<Vec<ItemId>, String>> {
        self.read("person's photos", move |store| {
            Ok(store
                .person_items(person.0)?
                .into_iter()
                .map(item_id)
                .collect())
        })
    }

    fn person_faces(&self, person: PersonId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        self.read("person's faces", move |store| {
            Ok(face_infos(store.person_faces(person.0)?))
        })
    }

    fn group_faces(&self, group: GroupId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        self.read("group's faces", move |store| {
            Ok(face_infos(store.group_faces(group.0)?))
        })
    }

    fn item_faces(&self, item: ItemId) -> LocalFuture<Result<Vec<FaceInfo>, String>> {
        let edited = self.edited(item);
        let Some(item) = media_item(item) else {
            return Box::pin(std::future::ready(Ok(Vec::new())));
        };
        self.read("photo's faces", move |store| {
            let faces = face_infos(store.item_faces(item)?);
            let Some(edited) = edited else {
                return Ok(faces);
            };
            // Shown edited: each face where the edits moved it, those the
            // crop left out not at all.
            Ok(faces
                .into_iter()
                .filter_map(|mut face| {
                    face.face.bounds = edited.moved(face.face.bounds, true)?;
                    Some(face)
                })
                .collect())
        })
    }

    fn face_image(&self, face: FaceRef) -> LocalFuture<Option<gdk::Texture>> {
        let Some(path) = self.path(face.item) else {
            return Box::pin(std::future::ready(None));
        };
        let bounds = Region {
            x: face.bounds.x,
            y: face.bounds.y,
            width: face.bounds.width,
            height: face.bounds.height,
        };
        // Shown rotated or edited: cut from the picture as shown.
        let edited = self.edited(face.item).map(|file| file.edited);
        let crop = self.crops.face(path, face.id.0, bounds, edited);
        Box::pin(async move { crop.recv().await.ok().flatten().map(texture) })
    }

    fn change(&self, change: PeopleChange) -> LocalFuture<Result<(), String>> {
        let drawn = matches!(change, PeopleChange::Draw { .. });
        let result = self.write(Write::Change(change));
        let scanner = self.scanner.clone();
        Box::pin(async move {
            let result = result.recv().await.unwrap_or(Err(stopped()));
            // A drawn box is embedded by the scanner.
            if result.is_ok()
                && drawn
                && let Some(scanner) = scanner
            {
                scanner.rescan();
            }
            result
        })
    }
}

fn stopped() -> String {
    "The library stopped before the change was stored.".to_owned()
}

/// The change thread: its own connection, changes in order, each stored
/// as it comes; the recompute they call for runs on a thread of its own
/// ([`spawn_recompute`]), so it never holds up the next change.
fn spawn_writer(
    database: PathBuf,
    crops: CropEraser,
    notify: async_channel::Sender<()>,
) -> mpsc::Sender<WriteJob> {
    let recompute = spawn_recompute(database.clone(), notify.clone());
    let (jobs, queue) = mpsc::channel::<WriteJob>();
    std::thread::Builder::new()
        .name("glister-people-changes".to_owned())
        .spawn(move || {
            let mut store = match open_for_changes(&database) {
                Ok(store) => store,
                Err(error) => {
                    let message = format!("Cannot open the library for changes: {error}");
                    for job in queue {
                        let _ = job.reply.send_blocking(Err(message.clone()));
                    }
                    return;
                }
            };
            // Once at start, and when People is turned on: this build's
            // rules may assign differently from the build that stored
            // the last recompute. Not while People is off: nothing shows
            // its data, kept or not.
            if store.people_enabled() == Ok(true) {
                let _ = recompute.send(());
            }
            for job in queue {
                let started = std::time::Instant::now();
                let result = in_original_frame(job.write, job.edited.as_ref())
                    .and_then(|write| apply(&mut store, &crops, write));
                glister_profiler::profile!(
                    "people: change stored in {:.1}ms",
                    started.elapsed().as_secs_f64() * 1000.0
                );
                // A recompute thread that died (a panic, a bug) says so; the
                // corrections are still stored.
                if result == Ok(true) && recompute.send(()).is_err() {
                    eprintln!(
                        "glister: the People recompute thread stopped: automatic \
                         assignments and groups are no longer updated"
                    );
                }
                let _ = job.reply.send_blocking(result.map(|_| ()));
                let _ = notify.try_send(());
            }
        })
        .expect("spawn the People change thread");
    jobs
}

/// The recompute thread: its own connection, running [`recompute_loop`].
fn spawn_recompute(database: PathBuf, notify: async_channel::Sender<()>) -> mpsc::Sender<()> {
    let (requests, queue) = mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("glister-people-recompute".to_owned())
        .spawn(move || {
            let mut store = match open_for_changes(&database) {
                Ok(store) => store,
                Err(error) => {
                    eprintln!("glister: cannot open the library to recompute People: {error}");
                    return;
                }
            };
            recompute_loop(&queue, &notify, || {
                store.recompute_faces(Models::EMBEDDER_ID, &Thresholds::SFACE)
            });
        })
        .expect("spawn the People recompute thread");
    requests
}

/// One recompute of the automatic assignments and groups at a time, until
/// `requests` closes; the requests made during one make a single next one.
/// A recompute that a change overtook writes nothing
/// ([`LibraryStore::recompute_faces`]) and runs again at once: not every
/// change asks for one (a Trash emptied, a face drawn).
fn recompute_loop(
    requests: &mpsc::Receiver<()>,
    notify: &async_channel::Sender<()>,
    mut recompute: impl FnMut() -> Result<bool, StoreError>,
) {
    while requests.recv().is_ok() {
        loop {
            while requests.try_recv().is_ok() {}
            let started = std::time::Instant::now();
            let result = recompute();
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            match result {
                Ok(true) => {
                    glister_profiler::profile!(
                        "people: recomputed after changes in {elapsed:.1}ms"
                    );
                    let _ = notify.try_send(());
                    break;
                }
                Ok(false) => glister_profiler::profile!(
                    "people: recompute of {elapsed:.1}ms dropped, the faces changed meanwhile; again"
                ),
                Err(error) => {
                    eprintln!("glister: cannot recompute People: {error}");
                    break;
                }
            }
        }
    }
}

/// A connection that waits as long as it takes for the face scanner's
/// write lock.
fn open_for_changes(database: &Path) -> Result<LibraryStore, StoreError> {
    let store = LibraryStore::open(database)?;
    store.set_busy_timeout(CHANGE_BUSY_TIMEOUT)?;
    Ok(store)
}

/// `write`, a face drawn on the photo `edited` shows edited moved into the
/// original's frame, where faces are stored.
fn in_original_frame(write: Write, edited: Option<&EditedFile>) -> Result<Write, String> {
    match (write, edited) {
        (Write::Change(PeopleChange::Draw { item, bounds }), Some(edited)) => {
            let bounds = edited.moved(bounds, false).ok_or_else(|| {
                "The face cannot be placed on the original photo; nothing was changed.".to_owned()
            })?;
            Ok(Write::Change(PeopleChange::Draw { item, bounds }))
        }
        (write, _) => Ok(write),
    }
}

/// Stores one write; whether automatic assignments and groups need a
/// recompute.
fn apply(store: &mut LibraryStore, crops: &CropEraser, write: Write) -> Result<bool, String> {
    let corrections = |faces: &[FaceId], correction: fn(u64) -> Correction| {
        faces
            .iter()
            .map(|face| correction(face.0))
            .collect::<Vec<_>>()
    };
    let result = match write {
        Write::Enable(enabled) => store.set_people_enabled(enabled).map(|()| enabled),
        Write::DeleteAll => {
            let emptied = store.delete_all_face_data();
            // The crops go too, whatever the database said.
            let erased = crops.erase();
            return match (emptied, erased) {
                (Ok(true), Ok(())) => Ok(false),
                // The rows are gone, zeroed, but the log could not be
                // emptied while another connection read the library.
                (Ok(false), Ok(())) => Err(
                    "The face data was deleted from the library and People is off, but the \
                     library was being read: its write-ahead log keeps older pages on the disk \
                     until later changes replace them."
                        .to_owned(),
                ),
                (Ok(_), Err(crops)) => Err(format!(
                    "The face data was deleted from the library and People is off, but {crops}."
                )),
                (Err(error), Ok(())) => Err(format!(
                    "The face crops were deleted, but not the face data in the library: {error}"
                )),
                (Err(error), Err(crops)) => Err(format!(
                    "The face data in the library could not be deleted ({error}), and {crops}."
                )),
            };
        }
        Write::Change(change) => match change {
            PeopleChange::Name { faces, name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err("A name cannot be empty.".to_owned());
                }
                let faces: Vec<u64> = faces.iter().map(|face| face.0).collect();
                store.name_faces(name, &faces).map(|_| true)
            }
            PeopleChange::Assign { faces, person } => store
                .apply_face_corrections(
                    &faces
                        .iter()
                        .map(|face| Correction::Assign {
                            face: face.0,
                            person: person.0,
                        })
                        .collect::<Vec<_>>(),
                )
                .map(|()| true),
            PeopleChange::Reject { faces, person } => store
                .apply_face_corrections(
                    &faces
                        .iter()
                        .map(|face| Correction::Reject {
                            face: face.0,
                            person: person.0,
                        })
                        .collect::<Vec<_>>(),
                )
                .map(|()| true),
            PeopleChange::NotAFace(faces) => store
                .apply_face_corrections(&corrections(&faces, |face| Correction::NotAFace { face }))
                .map(|()| true),
            PeopleChange::Ignore(faces) => store
                .apply_face_corrections(&corrections(&faces, |face| Correction::Ignore { face }))
                .map(|()| true),
            PeopleChange::Restore(faces) => store
                .apply_face_corrections(&corrections(&faces, |face| Correction::Restore { face }))
                .map(|()| true),
            PeopleChange::Merge { from, into } => store
                .apply_face_corrections(&[Correction::Merge {
                    from: from.0,
                    into: into.0,
                }])
                .map(|()| true),
            PeopleChange::Rename { person, name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err("A name cannot be empty.".to_owned());
                }
                store.rename_person(person.0, name).map(|()| false)
            }
            PeopleChange::Hide { person, hidden } => {
                store.set_person_hidden(person.0, hidden).map(|()| false)
            }
            // Choosing a face may confirm it, which moves the others.
            PeopleChange::MainFace { person, face } => store
                .set_main_face(person.0, face.map(|face| face.0))
                .map(|()| face.is_some()),
            PeopleChange::Draw { item, bounds } => {
                let Some(item) = media_item(item) else {
                    return Err("That photo is not in the library.".to_owned());
                };
                let rect = Rect {
                    x: bounds.x,
                    y: bounds.y,
                    width: bounds.width,
                    height: bounds.height,
                };
                store.draw_face(item, rect).map(|_| false)
            }
        },
    };
    result.map_err(|error| match error {
        StoreError::UnknownFace(_) => {
            "Some of these faces changed meanwhile; nothing was changed.".to_owned()
        }
        StoreError::UnknownPerson(_) => {
            "That person no longer exists; nothing was changed.".to_owned()
        }
        StoreError::PeopleOff => "People is off; nothing was changed.".to_owned(),
        StoreError::FaceChanged(_) => {
            "That face changed meanwhile; nothing was changed.".to_owned()
        }
        error => format!("Cannot store the change: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use glister_media::ThumbnailCache;
    use gtk::gio::prelude::ApplicationExt;

    use super::*;

    #[test]
    fn the_application_runs_until_a_change_is_stored() {
        let application = gio::Application::new(None, gio::ApplicationFlags::NON_UNIQUE);
        let result = Rc::new(RefCell::new(None));
        let kept = Rc::clone(&result);
        // No window holds the application: it would stop after activate.
        application.connect_activate(move |_| {
            let (reply, stored) = async_channel::bounded(1);
            *kept.borrow_mut() = Some(until_stored(stored));
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                let _ = reply.send_blocking(Ok(()));
            });
        });

        application.run_with_args::<&str>(&[]);

        let result = result.borrow_mut().take().expect("activated");
        assert_eq!(result.try_recv(), Ok(Ok(())));
    }

    #[test]
    fn deleting_all_says_which_part_failed_and_nothing_is_stored_after() {
        let folder = tempfile::tempdir().expect("folder");
        let mut store = LibraryStore::open(folder.path().join("library.db")).expect("store");
        store.set_people_enabled(true).expect("on");
        // A file where the crops' folder should be cannot be deleted as one.
        let root = folder.path().join("faces");
        std::fs::write(&root, b"").expect("write");
        let eraser = FaceCrops::new(ThumbnailCache::new(root)).eraser();

        let error = apply(&mut store, &eraser, Write::DeleteAll).expect_err("reported");

        assert!(
            error.starts_with(
                "The face data was deleted from the library and People is off, but the face \
                 crops in "
            ),
            "{error}"
        );
        assert_eq!(store.people_enabled(), Ok(false));
        // A face drawn while the deletion waited is dropped.
        let drawn = PeopleChange::Draw {
            item: ItemId(1),
            bounds: FaceBox {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
            },
        };
        assert_eq!(
            apply(&mut store, &eraser, Write::Change(drawn)),
            Err("People is off; nothing was changed.".to_owned())
        );
    }

    /// A library at `database` of `count` photos, with People on.
    fn photo_library(database: &Path, count: u64) -> (LibraryStore, Vec<MediaItemId>) {
        use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize};

        let mut store = LibraryStore::open(database).expect("store");
        let items: Vec<MediaItem> = (0..count)
            .map(|index| MediaItem {
                kind: MediaKind::Photo,
                path: glister_domain::RelativePath::new(format!("{index}.jpg")).expect("path"),
                file_size: 1,
                mime_type: "image/jpeg".to_owned(),
                captured: None,
                imported_at_unix: index as i64,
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
            })
            .collect();
        let ids = store.insert_items(&items).expect("items");
        store.set_people_enabled(true).expect("on");
        (store, ids)
    }

    /// Sends `write` to the change thread `writes`; its answer comes on
    /// the receiver.
    fn send(
        writes: &mpsc::Sender<WriteJob>,
        write: Write,
    ) -> async_channel::Receiver<Result<(), String>> {
        let (reply, stored) = async_channel::bounded(1);
        writes
            .send(WriteJob {
                write,
                edited: None,
                reply,
            })
            .expect("the change thread");
        stored
    }

    /// Changes sent in a quick row, each while the recompute the previous
    /// one called for may be running: every one is stored, in order, and
    /// they stand once the recompute has run.
    #[test]
    fn quick_corrections_in_a_row_are_all_kept_in_order() {
        use glister_faces::synthetic::{detection, rect};
        use glister_faces::{Embedding, Models};

        let folder = tempfile::tempdir().expect("folder");
        let database = folder.path().join("library.db");
        let (mut store, photos) = photo_library(&database, 5);
        // The same face on each photo.
        let face = || {
            let vector = (0..128).map(|i| (i as f32 * 0.37).sin()).collect();
            detection(rect(0), Embedding::normalized(vector).expect("non-zero"))
        };
        let scans: Vec<_> = photos.iter().map(|&photo| (photo, vec![face()])).collect();
        store
            .record_face_scans(Models::EMBEDDER_ID, &Thresholds::SFACE, &scans)
            .expect("scans");
        let on = |store: &LibraryStore, photo: usize| -> FaceDetails {
            store.item_faces(photos[photo]).expect("faces")[0].clone()
        };
        let ids: Vec<u64> = (0..5).map(|photo| on(&store, photo).face.face).collect();
        let ada = store.name_faces("Ada", &ids[..2]).expect("Ada");
        let bob = store.create_person("Bob").expect("Bob");
        store
            .recompute_faces(Models::EMBEDDER_ID, &Thresholds::SFACE)
            .expect("recompute");
        assert_eq!(
            on(&store, 4).person,
            Some((ada, false)),
            "the machine's guess"
        );

        let crops = FaceCrops::new(ThumbnailCache::new(folder.path().join("crops")));
        let (notify, _events) = async_channel::bounded(1);
        let writes = spawn_writer(database.clone(), crops.eraser(), notify);
        let [third, fourth] = [FaceId(ids[2]), FaceId(ids[3])];
        let changes = [
            PeopleChange::Assign {
                faces: vec![third],
                person: PersonId(ada),
            },
            PeopleChange::Assign {
                faces: vec![third],
                person: PersonId(bob),
            },
            PeopleChange::Ignore(vec![fourth]),
            PeopleChange::Restore(vec![fourth]),
            PeopleChange::NotAFace(vec![fourth]),
        ];
        let replies: Vec<_> = changes
            .into_iter()
            .map(|change| send(&writes, Write::Change(change)))
            .collect();
        for reply in replies {
            assert_eq!(reply.recv_blocking(), Ok(Ok(())));
        }

        // The third face is Bob's, and not Ada's: the second change came
        // last. The fourth is not a face: the last of its three changes.
        let stored = |store: &LibraryStore| {
            let set = store.face_set().expect("faces");
            let third = set.face(ids[2]).expect("third").clone();
            let fourth = set.face(ids[3]).expect("fourth").status;
            (
                third.person(),
                third.assignment.map(|a| a.by),
                fourth,
                set.rejections().clone(),
            )
        };
        let expected = (
            Some(bob),
            Some(glister_faces::people::AssignedBy::User),
            Status::NotAFace,
            std::collections::BTreeSet::from([(ids[2], ada)]),
        );
        assert_eq!(stored(&store), expected);
        // The recompute after them: the last face now looks as much like
        // Bob as like Ada, so the machine no longer guesses.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while on(&store, 4).person.is_some() {
            assert!(std::time::Instant::now() < deadline, "recomputed");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(stored(&store), expected, "the recompute kept them");
    }

    /// A recompute that a change overtook runs again at once, without a
    /// new request: the change may not ask for one.
    #[test]
    fn a_refused_recompute_runs_again_without_a_new_request() {
        let (requests, queue) = mpsc::channel();
        let (notify, notified) = async_channel::unbounded();
        let answers = std::cell::RefCell::new(vec![Ok(true), Ok(false), Ok(false)]);
        requests.send(()).expect("a request");
        drop(requests);

        recompute_loop(&queue, &notify, || {
            answers.borrow_mut().pop().expect("an answer")
        });

        assert!(
            answers.borrow().is_empty(),
            "ran three times for one request"
        );
        assert_eq!(notified.len(), 1, "said once, when written");
    }

    /// A library at `database` of `photos` synthetic photos showing 1 to 4
    /// of `identities` people each, 128-float embeddings, scanned in one
    /// machine pass; then the first `named` of them, on a third of the
    /// faces, named from 10 faces each, and a recompute. Returns the named
    /// people.
    fn synthetic_people(
        database: &Path,
        photos: u64,
        identities: usize,
        named: usize,
    ) -> Vec<glister_faces::people::PersonId> {
        use glister_faces::synthetic::{Random, detection, rect};
        use glister_faces::{Embedding, Models};

        let mut random = Random(56);
        let centres: Vec<Vec<f32>> = (0..identities)
            .map(|_| {
                let centre = (0..128).map(|_| random.signed()).collect();
                Embedding::normalized(centre)
                    .expect("non-zero")
                    .as_slice()
                    .to_vec()
            })
            .collect();
        let (mut store, ids) = photo_library(database, photos);
        // Who is on each photo, to name people from their faces after.
        let mut seen: Vec<Vec<(MediaItemId, usize)>> = vec![Vec::new(); identities];
        let scans: Vec<(MediaItemId, Vec<glister_faces::Face>)> = ids
            .iter()
            .map(|&item| {
                let mut on_photo: Vec<usize> = Vec::new();
                while on_photo.len() < 1 + random.below(4) as usize {
                    // The people named are on a third of the faces.
                    let identity = if random.below(3) == 0 {
                        random.below(named as u64)
                    } else {
                        random.below(identities as u64)
                    } as usize;
                    if !on_photo.contains(&identity) {
                        on_photo.push(identity);
                    }
                }
                let faces = on_photo
                    .iter()
                    .enumerate()
                    .map(|(slot, &identity)| {
                        seen[identity].push((item, slot));
                        // About 0.87 similar to another sample of the same
                        // person: above the link threshold, mostly.
                        let noisy = centres[identity]
                            .iter()
                            .map(|value| value + 0.06 * random.signed())
                            .collect();
                        detection(
                            rect(slot as u64),
                            Embedding::normalized(noisy).expect("non-zero"),
                        )
                    })
                    .collect();
                (item, faces)
            })
            .collect();
        store
            .record_face_scans(Models::EMBEDDER_ID, &Thresholds::SFACE, &scans)
            .expect("scans");
        // Face ids by (photo, left edge): the slots are left to right.
        let mut faces_at = HashMap::new();
        for &item in &ids {
            for (slot, face) in store.item_faces(item).expect("faces").iter().enumerate() {
                faces_at.insert((item, slot), face.face.face);
            }
        }
        let people = (0..named)
            .map(|identity| {
                let faces: Vec<u64> = seen[identity]
                    .iter()
                    .take(10)
                    .map(|place| faces_at[place])
                    .collect();
                store
                    .name_faces(&format!("Person {identity}"), &faces)
                    .expect("named")
            })
            .collect();
        store
            .recompute_faces(Models::EMBEDDER_ID, &Thresholds::SFACE)
            .expect("recompute");
        people
    }

    /// Correction latency on a large synthetic library: each round confirms
    /// ten of a person's automatic faces through the change thread, as the
    /// person page's Confirm does, one second after the previous one was
    /// stored. Run with:
    ///
    /// ```sh
    /// tools/isolated cargo test --release -p glister-app -- --ignored --nocapture \
    ///     correction_latency
    /// ```
    #[test]
    #[ignore = "a measurement, minutes long"]
    fn correction_latency_at_scale() {
        glister_profiler::enable();
        let folder = tempfile::tempdir().expect("folder");
        let database = folder.path().join("library.db");
        let started = std::time::Instant::now();
        let people = synthetic_people(&database, 12_000, 3_000, 40);
        let store = LibraryStore::open(&database).expect("store");
        let stats = store.face_stats(Models::EMBEDDER_ID).expect("stats");
        println!(
            "library: {} faces, {} people, {} groups, built in {:.1} s",
            stats.faces,
            stats.people,
            stats.unnamed_clusters,
            started.elapsed().as_secs_f64()
        );
        // The named person with the most automatic faces.
        let (person, mut automatic) = people
            .iter()
            .map(|&person| {
                let automatic: Vec<FaceId> = store
                    .person_faces(person)
                    .expect("faces")
                    .iter()
                    .filter(|face| face.person == Some((person, false)))
                    .map(|face| FaceId(face.face.face))
                    .collect();
                (person, automatic)
            })
            .max_by_key(|(_, automatic)| automatic.len())
            .expect("a person");
        println!("person {person}: {} automatic faces", automatic.len());

        let crops = FaceCrops::new(ThumbnailCache::new(folder.path().join("crops")));
        let (notify, _events) = async_channel::bounded(1);
        let writes = spawn_writer(database.clone(), crops.eraser(), notify);
        let mut latencies = Vec::new();
        for _ in 0..6 {
            let faces: Vec<FaceId> = automatic.drain(..10.min(automatic.len())).collect();
            let person = PersonId(person);
            let asked = std::time::Instant::now();
            let stored = send(
                &writes,
                Write::Change(PeopleChange::Assign { faces, person }),
            );
            stored.recv_blocking().expect("a reply").expect("stored");
            latencies.push(asked.elapsed().as_secs_f64() * 1000.0);
            // The user selects the next faces.
            std::thread::sleep(Duration::from_secs(1));
        }
        let shown: Vec<String> = latencies.iter().map(|ms| format!("{ms:.0}")).collect();
        println!("confirm stored after (ms): {}", shown.join(", "));
    }
}
