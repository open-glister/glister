// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library database, on its own thread.
//!
//! One thread opens the database and owns its only connection; the user
//! interface and the indexer hand it jobs and receive their results on a
//! channel, which the GTK main loop awaits and the indexer blocks on. So
//! the user interface never touches the disk, and writes never contend
//! with reads for the database.
//!
//! One process at a time opens a library: the thread holds an exclusive
//! lock on `library.db.lock`, beside the database, while it runs. A second
//! launch, which only hands over to the running Glister, cannot take it
//! and leaves the library alone: above all, it never undoes the running
//! one's replacement under way ([`crate::replace`]). The kernel releases
//! the lock when the process ends, however it ends.
//!
//! The [`Indexer`] reads the files the library has not read yet (see
//! [`crate::facts`]) on a thread of its own, newest first, and stores what
//! they say in batches. The [`SidecarWriter`] writes the edited values to
//! the files' sidecars on another (see [`crate::sidecars`]), and the
//! signer the photos' perceptual signatures on a third (see
//! `crate::duplicates`).

use std::{
    fs::{File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    thread,
    time::Instant,
};

use glister_library_store::LibraryStore;
use jiff::tz::TimeZone;

use crate::{
    duplicates::Signer, facts, places::Namer, sidecars::SidecarWriter, source::Reload,
    themes::Describer,
};

/// Files read between two writes.
pub(crate) const INDEX_BATCH: usize = 256;

/// The open library, as jobs see it.
pub struct Opened {
    pub store: LibraryStore,
    /// The absolute path the items' paths are relative to; `None` until
    /// the first import records it, while the library is empty.
    pub root: Option<PathBuf>,
}

type Job = Box<dyn FnOnce(&mut Opened) + Send>;

/// A handle on the library thread.
#[derive(Clone)]
pub struct Library {
    jobs: mpsc::Sender<Job>,
    /// Held by whoever changes the library's files off the library thread
    /// from the paths the library holds: the sidecar writer, organising,
    /// and adding the files found in the library folder. So none works
    /// from paths another is changing.
    files: Arc<Mutex<()>>,
}

impl Library {
    /// Open the library and run its first read on the library thread.
    /// The caller receives the first result or the error that prevented it.
    pub fn open<T: Send + 'static>(
        path: PathBuf,
        first_read: impl FnOnce(&mut Opened) -> Result<T, String> + Send + 'static,
    ) -> (Self, async_channel::Receiver<Result<T, String>>) {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (reply, result) = async_channel::bounded(1);
        thread::Builder::new()
            .name("glister-library".to_owned())
            .spawn(move || {
                // Held until the thread ends.
                let (_owner, mut opened) = match open(path) {
                    Ok(opened) => opened,
                    Err(error) => {
                        let _ =
                            reply.send_blocking(Err(format!("Cannot open the library: {error}")));
                        return;
                    }
                };
                let _ = reply.send_blocking(first_read(&mut opened));
                for job in queue {
                    job(&mut opened);
                }
            })
            .expect("spawn the library thread");
        (
            Self {
                jobs,
                files: Arc::default(),
            },
            result,
        )
    }

    /// Run `job` on the library thread. Its result arrives on the returned
    /// channel, which closes without one if the library could not be
    /// opened.
    pub fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Opened) -> T + Send + 'static,
    ) -> async_channel::Receiver<T> {
        let (reply, result) = async_channel::bounded(1);
        // A library that failed to open has dropped its queue, and with it
        // `reply`: the channel closes.
        let _ = self.jobs.send(Box::new(move |opened: &mut Opened| {
            let _ = reply.send_blocking(job(opened));
        }));
        result
    }

    /// Waits until no one else changes the library's files from the
    /// paths it holds, and keeps them from it until dropped.
    pub(crate) fn lock_files(&self) -> MutexGuard<'_, ()> {
        // A holder that panicked left no state behind the lock to repair.
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why a library is not opened while another process has it open.
pub(crate) const ALREADY_OPEN: &str = "another Glister has this library open";

/// Opens the library at `database`, as the next start does, once the
/// thread of one this process dropped has ended and released its lock.
#[cfg(test)]
pub(crate) fn open_when_released(database: &Path) -> Library {
    for _ in 0..500 {
        let (library, opened) = Library::open(database.to_owned(), |_| Ok(()));
        match opened.recv_blocking().expect("opened") {
            Ok(()) => return library,
            Err(error) => assert!(error.ends_with(ALREADY_OPEN), "{error}"),
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    unreachable!("the library's lock was never released")
}

/// The lock that makes this process the one with `database` open, taken.
fn owner_lock(database: &Path) -> Result<File, String> {
    let mut name = database.as_os_str().to_owned();
    name.push(".lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&name)
        .map_err(|error| format!("{}: {error}", Path::new(&name).display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(ALREADY_OPEN.to_owned()),
        Err(TryLockError::Error(error)) => Err(format!("{}: {error}", Path::new(&name).display())),
    }
}

fn open(path: PathBuf) -> Result<(File, Opened), String> {
    let started = Instant::now();
    // Before the database: only the process that has it open may touch
    // the library's files.
    let owner = owner_lock(&path)?;
    let mut store = LibraryStore::open(&path).map_err(|error| error.to_string())?;
    let root = store.library_root().map_err(|error| error.to_string())?;
    // Before any job: nothing else reads the library, or its files, yet.
    crate::replace::recover(&mut store, root.as_deref(), &crate::organise::files::Disk);
    glister_profiler::profile!(
        "library: opened in {:.1}ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok((owner, Opened { store, root }))
}

/// Work that runs on a thread of its own, one run at a time: asked while
/// it runs, it runs once more when done, so it sees what changed
/// meanwhile.
#[derive(Clone, Default)]
pub(crate) struct Rerun {
    state: Arc<Mutex<RerunState>>,
}

#[derive(Default)]
struct RerunState {
    running: bool,
    again: bool,
}

impl Rerun {
    /// Run `work` on a thread named `thread`, unless it is running: then
    /// it runs again once done.
    pub(crate) fn request(&self, thread: &str, work: impl Fn() + Send + 'static) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.running {
                state.again = true;
                return;
            }
            state.running = true;
        }
        let state = Arc::clone(&self.state);
        thread::Builder::new()
            .name(thread.to_owned())
            .spawn(move || {
                loop {
                    work();
                    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
                    if !std::mem::take(&mut state.again) {
                        state.running = false;
                        break;
                    }
                }
            })
            .expect("spawn a library worker thread");
    }
}

/// Reads the files the library has not read yet, on a thread of its own,
/// and stores what they say, then has the sidecars written: reading files
/// imported from Shotwell finds the values corrected there; the new
/// photos signed, to find their copies; and the new locations' places
/// named. One runs at a
/// time: asked while it runs, it looks again once done, so the files an
/// import added meanwhile are read too.
#[derive(Clone)]
pub struct Indexer {
    rerun: Rerun,
    sidecars: SidecarWriter,
    signer: Signer,
    namer: Namer,
    describer: Describer,
}

impl Indexer {
    /// `signed` gets a message after each batch of photos signed.
    pub(crate) fn new(
        sidecars: SidecarWriter,
        signed: async_channel::Sender<()>,
        namer: Namer,
        describer: Describer,
    ) -> Self {
        Self {
            rerun: Rerun::default(),
            sidecars,
            signer: Signer::new(signed),
            namer,
            describer,
        }
    }

    /// Read the unread files. `changed` gets a message after each batch
    /// that changed the timeline.
    pub fn request(&self, library: &Library, changed: &async_channel::Sender<Reload>) {
        let (library, changed, sidecars, signer, namer, describer) = (
            library.clone(),
            changed.clone(),
            self.sidecars.clone(),
            self.signer.clone(),
            self.namer.clone(),
            self.describer.clone(),
        );
        self.rerun.request("glister-indexer", move || {
            index_unread(&library, &changed);
            sidecars.request(&library);
            signer.request(&library);
            namer.request(&library);
            describer.request(&library);
        });
    }
}

fn index_unread(library: &Library, changed: &async_channel::Sender<Reload>) {
    let started = Instant::now();
    let unread = library.run(|opened| {
        opened
            .store
            .unread_files()
            .map(|files| (opened.root.clone(), files))
    });
    let (root, files) = match unread.recv_blocking() {
        Ok(Ok((Some(root), files))) => (root, files),
        // A library without a root has nothing to read yet.
        Ok(Ok((None, _))) => return,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the files to read: {error}");
            return;
        }
        // The library did not open.
        Err(_) => return,
    };
    if files.is_empty() {
        return;
    }
    // The zone Shotwell's times were shown in at import: this computer's.
    let zone = TimeZone::system();
    for batch in files.chunks(INDEX_BATCH) {
        let facts = facts::read_files(&root, batch, &zone);
        let zone = zone.clone();
        let recorded = library.run(move |opened| opened.store.record_file_facts(&facts, &zone));
        match recorded.recv_blocking() {
            Ok(Ok(timeline_changed)) => {
                if timeline_changed {
                    let _ = changed.try_send(Reload::Soon);
                }
            }
            Ok(Err(error)) => {
                eprintln!("glister: cannot store what the files say: {error}");
                return;
            }
            Err(_) => return,
        }
    }
    glister_profiler::profile!(
        "indexing: {} files read in {:.0}ms",
        files.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
}
