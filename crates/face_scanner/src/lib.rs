// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The face scanner: finds the faces in the library's photos for People,
//! in the background (`docs/research/faces.md` §4.1).
//!
//! It runs only when the user turned People on. It starts a
//! `glister-faces-worker` process, which analyses photos at idle CPU and
//! I/O priority, feeds it the photos the active embedder has not scanned,
//! newest first, then the faces the user vouched for that it has not
//! embedded (boxes the user drew, faces a new model missed), and stores
//! the results in batches: each batch is one transaction, followed by a
//! recompute of assignments and clusters that holds the write lock only to
//! write its result ([`LibraryStore::record_face_scans`],
//! [`LibraryStore::record_face_embeddings`]), on the scanner's own thread
//! and its own database connection, never the window's.
//!
//! - **Battery**: on battery ([`power`]) the worker is paused between
//!   photos, and resumed on mains power. The database is never locked
//!   while paused or while the worker analyses: a transaction only stores
//!   results already received.
//! - **Crash**: a worker that dies is started again, and the photos it held
//!   are sent again one at a time. A photo alone in the worker when it dies
//!   a second time is to blame. Once the worker has analysed a photo in
//!   this scan, proving it sound, that photo is recorded as failed and
//!   skipped by later scans ([`LibraryStore::record_failed_face_scan`]).
//!   Three deaths with nothing analysed in between stop the scan with an
//!   error: the worker itself is broken. Photos the worker reports it
//!   could not read are counted and left for the next scan.
//! - **Again**: [`Scanner::rescan`] asks a running scanner to look for work
//!   again, e.g. after the user drew a box or turned People on.
//! - **Stop**: [`Scanner::stop`], as the application exits, or dropping the
//!   [`Scanner`]: results already received are stored, the worker's input
//!   is closed, and it exits after the photos in progress.

#![forbid(unsafe_code)]

pub mod power;
mod worker;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use glister_domain::MediaItemId;
use glister_faces::people::{FaceId, Thresholds};
use glister_faces::protocol::{Request, Response};
use glister_faces::{Face, Models};
use glister_library_store::{FaceToEmbed, LibraryStore, StoreError, UnscannedPhoto};

use crate::worker::{Event, Worker};

/// The worker executable, installed beside `glister`.
pub const WORKER_NAME: &str = "glister-faces-worker";
/// Photos stored per transaction, each followed by a recompute: about ten
/// seconds of work for four worker threads.
const BATCH: usize = 64;
/// How often the power source, and whether People is still on, are
/// checked.
const POWER_POLL: Duration = Duration::from_secs(5);
/// Worker deaths with nothing analysed in between that mean the worker,
/// not a photo, is broken. One bad photo costs two.
const DEATHS_WITHOUT_PROGRESS: u32 = 3;

/// Where the scanner finds the library, the worker and the models.
#[derive(Clone, Debug)]
pub struct ScanConfig {
    /// The library database.
    pub database: PathBuf,
    /// The `glister-faces-worker` executable.
    pub worker: PathBuf,
    /// The folder holding the face models (`docs/models.md`).
    pub models: PathBuf,
    /// Worker threads; `None` follows "Settings → Background work", read
    /// from the library at each start of the worker and while it scans.
    pub threads: Option<usize>,
    /// Whether to pause now: [`power::on_battery`], or a fixed answer in
    /// tests.
    pub on_battery: fn() -> bool,
}

/// Counts only: the scanner never reports a file name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Photos to scan.
    pub total: usize,
    /// Photos analysed.
    pub scanned: usize,
    /// Faces found in them.
    pub faces: usize,
    /// Photos that could not be analysed, left for the next scan.
    pub failed: usize,
    /// Photos that made the worker crash twice: recorded, and skipped by
    /// later scans.
    pub skipped: usize,
    /// Faces embedded from their box.
    pub embedded: usize,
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

/// What a background [`Scanner`] is doing, for the user interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanState {
    /// Scanning, or paused on battery.
    Scanning(Progress),
    /// Nothing to do, or People is off.
    Idle,
    /// The scan stopped on this error; [`Scanner::rescan`] tries again.
    Failed(String),
}

#[derive(Debug)]
pub enum ScanError {
    Store(StoreError),
    NoLibraryRoot,
    /// The worker could not be started.
    Spawn(std::io::Error),
    /// The worker exited before it was ready, e.g. without its models.
    WorkerFailedToStart(Option<ExitStatus>),
    /// The worker died three times with nothing analysed in between.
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
            Self::WorkerCrashed(exit) => write!(
                f,
                "{WORKER_NAME} stopped {DEATHS_WITHOUT_PROGRESS} times without analysing a \
                 photo ({})",
                status(exit)
            ),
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

/// Scans in the background, again on request, until stopped or dropped.
pub struct Scanner {
    events: Sender<Event>,
    /// Disconnected once the scanner's thread has ended.
    ended: Receiver<()>,
}

impl Scanner {
    /// Starts scanning on a thread of its own, then waits there for
    /// [`Scanner::rescan`]. If People is off, no worker starts. `state` is
    /// told what the scanner is doing.
    pub fn start(config: ScanConfig, mut state: impl FnMut(ScanState) + Send + 'static) -> Self {
        let (sender, events) = mpsc::channel();
        let own = sender.clone();
        let (ending, ended) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("glister-faces".to_owned())
            .spawn(move || {
                // Dropped as the thread ends, however it ends.
                let _ending = ending;
                loop {
                    let mut progress = |progress: &Progress| state(ScanState::Scanning(*progress));
                    match run(&config, &own, &events, &mut progress) {
                        Ok(report) if report.outcome == Outcome::Stopped => return,
                        Ok(_) => state(ScanState::Idle),
                        Err(error) => {
                            eprintln!("glister: the face scanner stopped: {error}");
                            state(ScanState::Failed(error.to_string()));
                        }
                    }
                    // A replaced worker's last events may still arrive.
                    loop {
                        match events.recv() {
                            Ok(Event::Rescan) => break,
                            Ok(Event::Stop) | Err(_) => return,
                            Ok(_) => {}
                        }
                    }
                }
            })
            .expect("spawn the face scanner thread");
        Self {
            events: sender,
            ended,
        }
    }

    /// Looks for work again: now if idle, else once the current scan has
    /// done what it found. Returns at once.
    pub fn rescan(&self) {
        let _ = self.events.send(Event::Rescan);
    }

    /// Stops scanning for good, storing the answers received, and waits up
    /// to `within` for the worker to finish the photos in progress and
    /// exit. Returns whether the scanner has stopped; if not, it goes on
    /// stopping on its own thread.
    pub fn stop(&self, within: Duration) -> bool {
        let _ = self.events.send(Event::Stop);
        matches!(
            self.ended.recv_timeout(within),
            Err(RecvTimeoutError::Disconnected)
        )
    }
}

impl Drop for Scanner {
    /// Stops, waiting as long as stopping takes.
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        let _ = self.ended.recv();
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
    let threads = match config.threads {
        Some(threads) => threads,
        None => store.background_usage()?.threads_here(),
    };
    let mut session = Session {
        config,
        sender,
        events,
        worker: None,
        threads,
        resize_to: None,
        generation: 0,
        next_request: 1,
        in_flight: BTreeMap::new(),
        suspects: BTreeSet::new(),
        blamed: Vec::new(),
        analysed_once: false,
        deaths_without_progress: 0,
        again: false,
        scans: Vec::new(),
        embeddings: Vec::new(),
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

/// Work for the worker.
enum Job {
    Analyze(UnscannedPhoto),
    Embed(FaceToEmbed),
}

impl Job {
    /// The photo the job reads.
    fn item(&self) -> MediaItemId {
        match self {
            Job::Analyze(photo) => photo.id,
            Job::Embed(face) => face.item,
        }
    }

    fn request(&self, id: u64, root: &Path) -> Request {
        match self {
            Job::Analyze(photo) => Request::Analyze {
                id,
                path: photo.path.resolve(root),
            },
            Job::Embed(face) => Request::Embed {
                id,
                path: face.path.resolve(root),
                bounds: face.bounds,
            },
        }
    }
}

struct Session<'a> {
    config: &'a ScanConfig,
    sender: &'a Sender<Event>,
    events: &'a Receiver<Event>,
    worker: Option<Worker>,
    /// The threads the worker was started with.
    threads: usize,
    /// "Settings → Background work" asks for this many threads: no job is
    /// sent until the worker's are answered, then it is started again.
    resize_to: Option<usize>,
    generation: u32,
    next_request: u64,
    /// Jobs sent to the worker and not answered yet, by request id.
    in_flight: BTreeMap<u64, Job>,
    /// Photos the worker held when it died: sent again one at a time, so
    /// that a second death names the photo to blame.
    suspects: BTreeSet<MediaItemId>,
    /// Photos to blame, recorded once the worker has analysed a photo.
    blamed: Vec<MediaItemId>,
    analysed_once: bool,
    deaths_without_progress: u32,
    /// [`Scanner::rescan`] was asked during this scan.
    again: bool,
    /// Answers not stored yet.
    scans: Vec<(MediaItemId, Vec<Face>)>,
    embeddings: Vec<(FaceId, Face)>,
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
        root: &Path,
        progress: &mut dyn FnMut(&Progress),
    ) -> Result<Outcome, ScanError> {
        // Nothing to analyse, as at most starts: no worker, whose models
        // take time and memory to load. The worker is this build's, and
        // so is its embedder.
        if store.unscanned_photos(Models::EMBEDDER_ID)?.is_empty()
            && store.unembedded_faces(Models::EMBEDDER_ID)?.is_empty()
        {
            progress(&self.progress);
            return Ok(Outcome::Finished);
        }
        let Some(ready) = self.start_worker()? else {
            return Ok(Outcome::Stopped);
        };
        let thresholds = Thresholds::of_embedder(&ready.embedder)
            .ok_or_else(|| ScanError::UnknownEmbedder(ready.embedder.clone()))?;
        let embedder = ready.embedder;
        // Enough requests to keep every worker thread busy.
        let mut window = 2 * ready.threads.max(1);
        let mut queue: VecDeque<Job> = store
            .unscanned_photos(&embedder)?
            .into_iter()
            .map(Job::Analyze)
            .collect();
        self.progress.total = queue.len();
        // The faces to embed are listed once the photos are scanned: a
        // photo's scan may describe them.
        let mut embeds_listed = false;
        self.set_paused((self.config.on_battery)());
        let mut power_checked = Instant::now();
        progress(&self.progress);

        loop {
            if queue.is_empty() && self.in_flight.is_empty() {
                if !self.store(store, &embedder, &thresholds)? {
                    return Ok(Outcome::TurnedOff);
                }
                if std::mem::take(&mut self.again) {
                    let photos = store.unscanned_photos(&embedder)?;
                    self.progress.total += photos.len();
                    queue.extend(photos.into_iter().map(Job::Analyze));
                    embeds_listed = false;
                } else if !embeds_listed {
                    embeds_listed = true;
                    let faces = store.unembedded_faces(&embedder)?;
                    queue.extend(faces.into_iter().map(Job::Embed));
                }
                if queue.is_empty() {
                    break;
                }
            }
            if let Some(threads) = self.resize_to
                && self.in_flight.is_empty()
            {
                if !self.store(store, &embedder, &thresholds)? {
                    return Ok(Outcome::TurnedOff);
                }
                let Some(ready) = self.restart_worker(threads)? else {
                    return Ok(Outcome::Stopped);
                };
                window = 2 * ready.threads.max(1);
            }
            // Suspects go one at a time.
            let window = if self.suspects.is_empty() { window } else { 1 };
            while !self.progress.paused && self.resize_to.is_none() && self.in_flight.len() < window
            {
                let Some(job) = queue.pop_front() else {
                    break;
                };
                let id = self.next_request;
                self.next_request += 1;
                if let Some(worker) = &mut self.worker {
                    worker.send(&job.request(id, root));
                }
                self.in_flight.insert(id, job);
            }
            match self.events.recv_timeout(POWER_POLL) {
                Ok(Event::Response { worker, response }) if worker == self.generation => {
                    if !self.receive(response, store, &embedder)? {
                        return Ok(Outcome::TurnedOff);
                    }
                }
                Ok(Event::WorkerGone { worker }) if worker == self.generation => {
                    // What was received stays received.
                    if !self.store(store, &embedder, &thresholds)? {
                        return Ok(Outcome::TurnedOff);
                    }
                    let Some(held) = self.replace_worker()? else {
                        return Ok(Outcome::Stopped);
                    };
                    if !self.record_blamed(store, &embedder)? {
                        return Ok(Outcome::TurnedOff);
                    }
                    for job in held.into_iter().rev() {
                        queue.push_front(job);
                    }
                }
                Ok(Event::Rescan) => self.again = true,
                // A replaced worker's late events.
                Ok(Event::Response { .. } | Event::WorkerGone { .. })
                | Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    // Stopping is final, or the scanner's owner would wait
                    // for it forever: answers that cannot be stored are
                    // analysed again next time.
                    if let Err(error) = self.store(store, &embedder, &thresholds) {
                        eprintln!(
                            "glister: the face scanner could not store its last answers: {error}"
                        );
                    }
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
                if self.config.threads.is_none() {
                    let threads = store.background_usage()?.threads_here();
                    self.resize_to = (threads != self.threads).then_some(threads);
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
            if self.scans.len() + self.embeddings.len() >= BATCH {
                if !self.store(store, &embedder, &thresholds)? {
                    return Ok(Outcome::TurnedOff);
                }
                progress(&self.progress);
            }
        }
        progress(&self.progress);
        Ok(Outcome::Finished)
    }

    /// Takes in one answer; `false` if People was turned off meanwhile.
    fn receive(
        &mut self,
        response: Response,
        store: &mut LibraryStore,
        embedder: &str,
    ) -> Result<bool, ScanError> {
        let (Response::Faces { id, .. }
        | Response::Embedded { id, .. }
        | Response::Failed { id, .. }) = response
        else {
            return Ok(true);
        };
        let Some(job) = self.in_flight.remove(&id) else {
            return Ok(true);
        };
        // Whatever the answer, this photo did not crash the worker.
        self.suspects.remove(&job.item());
        match (job, response) {
            (Job::Analyze(photo), Response::Faces { faces, .. }) => {
                self.progress.scanned += 1;
                self.progress.faces += faces.len();
                self.scans.push((photo.id, faces));
            }
            (Job::Embed(face), Response::Embedded { face: analysis, .. }) => {
                self.progress.embedded += 1;
                self.embeddings.push((face.face, analysis));
            }
            (Job::Analyze(_), _) => {
                self.progress.failed += 1;
                return Ok(true);
            }
            // A box that cannot be embedded is tried again next scan.
            (Job::Embed(_), _) => return Ok(true),
        }
        self.analysed_once = true;
        self.deaths_without_progress = 0;
        self.record_blamed(store, embedder)
    }

    /// Records the photos to blame once the worker has proven sound;
    /// `false` if People was turned off meanwhile.
    fn record_blamed(
        &mut self,
        store: &mut LibraryStore,
        embedder: &str,
    ) -> Result<bool, ScanError> {
        if !self.analysed_once {
            return Ok(true);
        }
        for item in std::mem::take(&mut self.blamed) {
            if !store.record_failed_face_scan(item, embedder)? {
                return Ok(false);
            }
            self.progress.skipped += 1;
        }
        Ok(true)
    }

    /// Stores the answers received so far; `false` if People was turned
    /// off meanwhile.
    fn store(
        &mut self,
        store: &mut LibraryStore,
        embedder: &str,
        thresholds: &Thresholds,
    ) -> Result<bool, ScanError> {
        if !self.scans.is_empty() {
            let stored = store.record_face_scans(embedder, thresholds, &self.scans)?;
            self.scans.clear();
            if !stored {
                return Ok(false);
            }
        }
        if !self.embeddings.is_empty() {
            let stored = store.record_face_embeddings(embedder, thresholds, &self.embeddings)?;
            self.embeddings.clear();
            if !stored {
                return Ok(false);
            }
        }
        Ok(true)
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
        let worker = Worker::spawn(
            self.config,
            self.threads,
            self.generation,
            self.sender.clone(),
        )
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
                Ok(Event::Rescan) => self.again = true,
                Ok(Event::Stop) | Err(_) => return Ok(None),
                Ok(_) => {}
            }
        }
    }

    /// Stops the worker, idle, and starts one with `threads` threads;
    /// `None` if asked to stop meanwhile.
    fn restart_worker(&mut self, threads: usize) -> Result<Option<Ready>, ScanError> {
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop();
        }
        self.resize_to = None;
        self.threads = threads;
        self.generation += 1;
        let Some(ready) = self.start_worker()? else {
            return Ok(None);
        };
        self.set_paused(self.progress.paused);
        Ok(Some(ready))
    }

    /// Replaces a worker that died and returns the jobs it held, to send
    /// again; a photo it died on alone a second time is blamed instead.
    /// `None` if asked to stop meanwhile.
    fn replace_worker(&mut self) -> Result<Option<Vec<Job>>, ScanError> {
        let status = self.worker.take().and_then(|worker| worker.reap().ok());
        self.deaths_without_progress += 1;
        if self.deaths_without_progress >= DEATHS_WITHOUT_PROGRESS {
            return Err(ScanError::WorkerCrashed(status));
        }
        let mut held: Vec<Job> = std::mem::take(&mut self.in_flight).into_values().collect();
        if let [job] = held.as_slice()
            && self.suspects.remove(&job.item())
        {
            self.blamed.push(job.item());
            held.clear();
        } else {
            self.suspects.extend(held.iter().map(Job::item));
        }
        eprintln!(
            "glister: {WORKER_NAME} stopped ({}); starting it again",
            status.map_or_else(|| "unknown status".to_owned(), |status| status.to_string())
        );
        self.generation += 1;
        if self.start_worker()?.is_none() {
            return Ok(None);
        }
        self.set_paused(self.progress.paused);
        Ok(Some(held))
    }
}
