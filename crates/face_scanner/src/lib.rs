// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The face scanner: finds the faces in the library's photos for People,
//! in the background (`docs/research/faces.md` §4.1).
//!
//! It runs only when the user turned People on. It starts a
//! `glister-faces-worker` process, which analyses photos at idle CPU and
//! I/O priority, feeds it the photos the active embedder has not scanned,
//! newest first, and stores the results in batches: each batch is one
//! transaction that also recomputes assignments and clusters
//! ([`LibraryStore::record_face_scans`]), on the scanner's own thread and
//! its own database connection, never the window's.
//!
//! - **Battery**: on battery ([`power`]) the worker is paused between
//!   photos, and resumed on mains power. The database is never locked
//!   while paused or while the worker analyses: a transaction only stores
//!   results already received.
//! - **Crash**: a worker that dies is started once more, and the photos it
//!   held are sent again; a second death stops the scan with an error.
//!   Photos that could not be read are counted and left for the next scan.
//! - **Stop**: [`Scanner`] stops when dropped, as the application exits:
//!   results already received are stored, the worker's input is closed, and
//!   it exits after the photos in progress.

#![forbid(unsafe_code)]

pub mod power;
mod worker;

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glister_domain::MediaItemId;
use glister_faces::Face;
use glister_faces::people::Thresholds;
use glister_faces::protocol::{Request, Response};
use glister_library_store::{LibraryStore, StoreError, UnscannedPhoto};

use crate::worker::{Event, Worker};

/// The worker executable, installed beside `glister`.
pub const WORKER_NAME: &str = "glister-faces-worker";
/// Photos stored per transaction, each followed by a recompute: about ten
/// seconds of work for four worker threads.
const BATCH: usize = 64;
/// How often the power source, and whether People is still on, are
/// checked.
const POWER_POLL: Duration = Duration::from_secs(5);

/// Where the scanner finds the library, the worker and the models.
#[derive(Clone, Debug)]
pub struct ScanConfig {
    /// The library database.
    pub database: PathBuf,
    /// The `glister-faces-worker` executable.
    pub worker: PathBuf,
    /// The folder holding the face models (`docs/models.md`).
    pub models: PathBuf,
    /// Worker threads; `None` lets the worker choose (one per eight
    /// logical CPUs).
    pub threads: Option<usize>,
    /// Whether to pause now: [`power::on_battery`], or a fixed answer in
    /// tests.
    pub on_battery: fn() -> bool,
}

/// Counts only: the scanner never reports a file name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Photos to scan when the scan started.
    pub total: usize,
    /// Photos analysed.
    pub scanned: usize,
    /// Faces found in them.
    pub faces: usize,
    /// Photos that could not be analysed, left for the next scan.
    pub failed: usize,
    /// Paused on battery.
    pub paused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// People is off: nothing ran.
    Off,
    /// Every photo was scanned.
    Finished,
    /// Asked to stop.
    Stopped,
    /// People was turned off, and its data deleted, during the scan.
    TurnedOff,
}

#[derive(Clone, Copy, Debug)]
pub struct ScanReport {
    pub outcome: Outcome,
    pub progress: Progress,
    pub elapsed: Duration,
}

#[derive(Debug)]
pub enum ScanError {
    Store(StoreError),
    NoLibraryRoot,
    /// The worker could not be started.
    Spawn(std::io::Error),
    /// The worker exited before it was ready, e.g. without its models.
    WorkerFailedToStart(Option<ExitStatus>),
    /// The worker died twice.
    WorkerCrashed(Option<ExitStatus>),
    /// The worker's embedder has no thresholds in this build.
    UnknownEmbedder(String),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let status = |status: &Option<ExitStatus>| {
            status.map_or_else(|| "unknown status".to_owned(), |status| status.to_string())
        };
        match self {
            Self::Store(error) => error.fmt(f),
            Self::NoLibraryRoot => f.write_str("the library has no root yet"),
            Self::Spawn(error) => write!(f, "cannot start {WORKER_NAME}: {error}"),
            Self::WorkerFailedToStart(exit) => {
                write!(f, "{WORKER_NAME} did not start ({})", status(exit))
            }
            Self::WorkerCrashed(exit) => {
                write!(f, "{WORKER_NAME} stopped twice ({})", status(exit))
            }
            Self::UnknownEmbedder(embedder) => {
                write!(f, "no thresholds for the embedder {embedder}")
            }
        }
    }
}

impl std::error::Error for ScanError {}

impl From<StoreError> for ScanError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Scans the library to completion on the calling thread, if People is on.
/// `progress` is called after each stored batch and on pause or resume.
pub fn scan(
    config: &ScanConfig,
    mut progress: impl FnMut(&Progress),
) -> Result<ScanReport, ScanError> {
    let (sender, events) = mpsc::channel();
    run(config, &sender, &events, &mut progress)
}

/// A scan in the background, stopped when dropped.
pub struct Scanner {
    events: Sender<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Scanner {
    /// Starts scanning on a thread of its own. If People is off, the
    /// thread returns at once and no worker starts. Errors are logged.
    pub fn start(config: ScanConfig, mut progress: impl FnMut(&Progress) + Send + 'static) -> Self {
        let (sender, events) = mpsc::channel();
        let own = sender.clone();
        let thread = thread::Builder::new()
            .name("glister-faces".to_owned())
            .spawn(move || {
                if let Err(error) = run(&config, &own, &events, &mut progress) {
                    eprintln!("glister: the face scanner stopped: {error}");
                }
            })
            .expect("spawn the face scanner thread");
        Self {
            events: sender,
            thread: Some(thread),
        }
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    config: &ScanConfig,
    sender: &Sender<Event>,
    events: &Receiver<Event>,
    progress: &mut dyn FnMut(&Progress),
) -> Result<ScanReport, ScanError> {
    let started = Instant::now();
    let mut store = LibraryStore::open(&config.database)?;
    let mut session = Session {
        config,
        sender,
        events,
        worker: None,
        generation: 0,
        restarted: false,
        next_request: 1,
        in_flight: BTreeMap::new(),
        results: Vec::new(),
        progress: Progress::default(),
    };
    let outcome = if store.people_enabled()? {
        let root = store.library_root()?.ok_or(ScanError::NoLibraryRoot)?;
        session.scan(&mut store, &root, progress)
    } else {
        Ok(Outcome::Off)
    };
    // However the scan ended, the worker exits.
    if let Some(worker) = session.worker.take() {
        let _ = worker.stop();
    }
    Ok(ScanReport {
        outcome: outcome?,
        progress: session.progress,
        elapsed: started.elapsed(),
    })
}

struct Session<'a> {
    config: &'a ScanConfig,
    sender: &'a Sender<Event>,
    events: &'a Receiver<Event>,
    worker: Option<Worker>,
    generation: u32,
    /// The worker was started a second time already.
    restarted: bool,
    next_request: u64,
    /// Photos sent to the worker and not answered yet, by request id.
    in_flight: BTreeMap<u64, UnscannedPhoto>,
    /// Answers not stored yet.
    results: Vec<(MediaItemId, Vec<Face>)>,
    progress: Progress,
}

/// What the worker said once ready.
struct Ready {
    embedder: String,
    threads: usize,
}

impl Session<'_> {
    fn scan(
        &mut self,
        store: &mut LibraryStore,
        root: &std::path::Path,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<Outcome, ScanError> {
        let Some(ready) = self.start_worker()? else {
            return Ok(Outcome::Stopped);
        };
        let thresholds = Thresholds::of_embedder(&ready.embedder)
            .ok_or_else(|| ScanError::UnknownEmbedder(ready.embedder.clone()))?;
        let embedder = ready.embedder;
        // Enough requests to keep every worker thread busy.
        let window = 2 * ready.threads.max(1);
        let mut queue: VecDeque<UnscannedPhoto> = store.unscanned_photos(&embedder)?.into();
        self.progress.total = queue.len();
        self.set_paused((self.config.on_battery)());
        let mut power_checked = Instant::now();
        progress(&self.progress);

        while !queue.is_empty() || !self.in_flight.is_empty() {
            while !self.progress.paused && self.in_flight.len() < window {
                let Some(photo) = queue.pop_front() else {
                    break;
                };
                let id = self.next_request;
                self.next_request += 1;
                self.send_analyze(id, &photo, root);
                self.in_flight.insert(id, photo);
            }
            match self.events.recv_timeout(POWER_POLL) {
                Ok(Event::Response { worker, response }) if worker == self.generation => {
                    self.receive(response);
                }
                Ok(Event::WorkerGone { worker }) if worker == self.generation => {
                    // What was received stays received.
                    if !self.store(store, &embedder, &thresholds)? {
                        return Ok(Outcome::TurnedOff);
                    }
                    if !self.restart_worker(root)? {
                        return Ok(Outcome::Stopped);
                    }
                }
                // A replaced worker's late events.
                Ok(Event::Response { .. } | Event::WorkerGone { .. })
                | Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.store(store, &embedder, &thresholds)?;
                    return Ok(Outcome::Stopped);
                }
            }
            if power_checked.elapsed() >= POWER_POLL {
                power_checked = Instant::now();
                // Turned off (and its data deleted) meanwhile: stop now
                // rather than at the next batch, or when power returns.
                if !store.people_enabled()? {
                    return Ok(Outcome::TurnedOff);
                }
                let on_battery = (self.config.on_battery)();
                if on_battery != self.progress.paused {
                    // Nothing waits to be stored while paused.
                    if on_battery && !self.store(store, &embedder, &thresholds)? {
                        return Ok(Outcome::TurnedOff);
                    }
                    self.set_paused(on_battery);
                    progress(&self.progress);
                }
            }
            if self.results.len() >= BATCH {
                if !self.store(store, &embedder, &thresholds)? {
                    return Ok(Outcome::TurnedOff);
                }
                progress(&self.progress);
            }
        }
        if !self.store(store, &embedder, &thresholds)? {
            return Ok(Outcome::TurnedOff);
        }
        progress(&self.progress);
        Ok(Outcome::Finished)
    }

    fn receive(&mut self, response: Response) {
        match response {
            Response::Faces { id, faces } => {
                if let Some(photo) = self.in_flight.remove(&id) {
                    self.progress.scanned += 1;
                    self.progress.faces += faces.len();
                    self.results.push((photo.id, faces));
                }
            }
            Response::Failed { id, .. } => {
                if self.in_flight.remove(&id).is_some() {
                    self.progress.failed += 1;
                }
            }
            Response::Ready { .. } | Response::Embedded { .. } => {}
        }
    }

    /// Stores the results received so far; `false` if People was turned
    /// off meanwhile.
    fn store(
        &mut self,
        store: &mut LibraryStore,
        embedder: &str,
        thresholds: &Thresholds,
    ) -> Result<bool, ScanError> {
        if self.results.is_empty() {
            return Ok(true);
        }
        let stored = store.record_face_scans(embedder, thresholds, &self.results)?;
        self.results.clear();
        Ok(stored)
    }

    fn send_analyze(&mut self, id: u64, photo: &UnscannedPhoto, root: &std::path::Path) {
        let request = Request::Analyze {
            id,
            path: photo.path.resolve(root),
        };
        if let Some(worker) = &mut self.worker {
            worker.send(&request);
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.progress.paused = paused;
        if let Some(worker) = &mut self.worker {
            worker.send(if paused {
                &Request::Pause
            } else {
                &Request::Resume
            });
        }
    }

    /// Starts a worker and waits until it is ready; `None` if asked to
    /// stop meanwhile.
    fn start_worker(&mut self) -> Result<Option<Ready>, ScanError> {
        let worker = Worker::spawn(self.config, self.generation, self.sender.clone())
            .map_err(ScanError::Spawn)?;
        self.worker = Some(worker);
        loop {
            match self.events.recv() {
                Ok(Event::Response {
                    worker,
                    response:
                        Response::Ready {
                            embedder, threads, ..
                        },
                }) if worker == self.generation => {
                    return Ok(Some(Ready { embedder, threads }));
                }
                Ok(Event::WorkerGone { worker }) if worker == self.generation => {
                    let status = self.worker.take().and_then(|worker| worker.reap().ok());
                    return Err(ScanError::WorkerFailedToStart(status));
                }
                Ok(Event::Stop) | Err(_) => return Ok(None),
                Ok(_) => {}
            }
        }
    }

    /// Replaces a worker that died, once, and sends it the photos the dead
    /// one held; `false` if asked to stop meanwhile.
    fn restart_worker(&mut self, root: &std::path::Path) -> Result<bool, ScanError> {
        let status = self.worker.take().and_then(|worker| worker.reap().ok());
        if self.restarted {
            return Err(ScanError::WorkerCrashed(status));
        }
        self.restarted = true;
        eprintln!(
            "glister: {WORKER_NAME} stopped ({}); starting it again",
            status.map_or_else(|| "unknown status".to_owned(), |status| status.to_string())
        );
        self.generation += 1;
        if self.start_worker()?.is_none() {
            return Ok(false);
        }
        self.set_paused(self.progress.paused);
        let held: Vec<(u64, UnscannedPhoto)> =
            std::mem::take(&mut self.in_flight).into_iter().collect();
        for (id, photo) in held {
            self.send_analyze(id, &photo, root);
            self.in_flight.insert(id, photo);
        }
        Ok(true)
    }
}
