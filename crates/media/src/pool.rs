// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A bounded thumbnail worker pool that never blocks its caller.
//!
//! [`ThumbnailPool::request`] only appends to an in-memory queue and returns
//! a [`ThumbnailTicket`]; results arrive on the bounded channel returned by
//! [`ThumbnailPool::new`], ready for `recv().await` on the GTK main loop.
//!
//! Two stages, so warm tiles never wait behind cold ones:
//!
//! - readers check the cache (stat of the source, one ~50 KB read, a
//!   sub-millisecond decode) and answer hits;
//! - renderers decode originals (JPEG in process, other photos in glycin,
//!   videos in GStreamer: milliseconds to tens of milliseconds),
//!   store the thumbnail, and answer.
//!
//! Cancellation is by ownership: dropping the ticket (the tile scrolled out
//! of view and was unbound) cancels the request. A queued request is then
//! skipped, a glycin decode or a video poster in progress is aborted, and
//! no result is sent, except by a worker already waiting on a full result
//! channel. So match each result's [`ThumbnailResult::id`] against the live
//! ticket's [`ThumbnailTicket::id`], not just its key: a stale result for
//! the same key (an older size, a since-edited source) must be ignored.
//!
//! Every queue is bounded. When a stage queue is full, cancelled entries are
//! pruned and then the oldest request is dropped without a result: a caller
//! holding more live tickets than the capacity has long scrolled the oldest
//! out of view. The result channel is bounded too: workers wait when the
//! consumer falls behind.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use gio::prelude::CancellableExt;

use crate::cache::{SourceFingerprint, ThumbnailCache};
use crate::edited::Edited;
use crate::thumbnail::{self, PaddedThumbnail, Thumbnail, ThumbnailError};
use crate::video;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
}

#[derive(Clone, Copy, Debug)]
pub struct PoolConfig {
    /// Threads answering from the cache.
    pub readers: usize,
    /// Threads decoding originals.
    pub renderers: usize,
    /// Pending requests per stage.
    pub queue_capacity: usize,
    /// Results not yet received.
    pub result_capacity: usize,
}

impl Default for PoolConfig {
    /// Renderers: half the hardware threads, 2 to 8, leaving the rest to
    /// the UI and the sandboxed loader processes. Queues: a 4K screen of the
    /// smallest tiles is about 1,300 items; 4,096 leaves room for prefetch.
    ///
    /// Measured 2026-12-03 on a 16-core, 32-thread laptop (on AC, balanced),
    /// synthetic library (4 to 10 MP JPEGs, 4 % videos), cold cache: 8
    /// renderers give 343 thumbnails/s, 16 give 481/s, at about 33 ms of
    /// CPU per thumbnail. With every photo through glycin it was 28/s and
    /// 51/s, at 124 ms of CPU (`jpeg` module). Warm reads with 2 readers:
    /// about 4,500 thumbnails/s.
    fn default() -> Self {
        let threads = std::thread::available_parallelism().map_or(4, usize::from);
        Self {
            readers: 2,
            renderers: (threads / 2).clamp(2, 8),
            queue_capacity: 4096,
            result_capacity: 64,
        }
    }
}

/// One finished request.
#[derive(Debug)]
pub struct ThumbnailResult {
    /// The [`ThumbnailTicket::id`] of the request this answers.
    pub id: u64,
    pub key: String,
    pub outcome: Result<PaddedThumbnail, ThumbnailError>,
}

/// Keeps a request alive; dropping it cancels the request.
#[derive(Debug)]
pub struct ThumbnailTicket(Arc<Request>);

impl ThumbnailTicket {
    /// Unique within the pool; carried by the matching result.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn key(&self) -> &str {
        &self.0.key
    }
}

impl Drop for ThumbnailTicket {
    fn drop(&mut self) {
        self.0.cancellable.cancel();
    }
}

#[derive(Debug)]
struct Request {
    id: u64,
    key: String,
    source: PathBuf,
    kind: MediaKind,
    /// Requested short edge in physical pixels.
    size: u32,
    /// Shotwell's edits, rendered over the photo.
    edited: Option<Arc<Edited>>,
    /// Cancelled when the ticket is dropped; also aborts glycin.
    cancellable: gio::Cancellable,
}

impl Request {
    fn is_cancelled(&self) -> bool {
        self.cancellable.is_cancelled()
    }

    /// What the thumbnail is made from: the source file, and the edits.
    fn fingerprint(&self) -> std::io::Result<SourceFingerprint> {
        Ok(SourceFingerprint {
            edits: self.edited.as_deref().map(Edited::digest),
            ..SourceFingerprint::of(&self.source)?
        })
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Read,
    Render,
}

#[derive(Default)]
struct Queues {
    read: VecDeque<Arc<Request>>,
    render: VecDeque<Arc<Request>>,
    shutdown: bool,
}

struct Shared {
    queues: Mutex<Queues>,
    read_ready: Condvar,
    render_ready: Condvar,
    queue_capacity: usize,
    next_id: AtomicU64,
    cache: ThumbnailCache,
    results: async_channel::Sender<ThumbnailResult>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queues> {
        // A worker never panics while holding the lock; recover anyway.
        self.queues
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn enqueue(&self, stage: Stage, request: Arc<Request>) {
        let mut queues = self.lock();
        let queue = match stage {
            Stage::Read => &mut queues.read,
            Stage::Render => &mut queues.render,
        };
        if queue.len() >= self.queue_capacity {
            queue.retain(|request| !request.is_cancelled());
        }
        if queue.len() >= self.queue_capacity {
            queue.pop_front();
        }
        queue.push_back(request);
        drop(queues);
        match stage {
            Stage::Read => self.read_ready.notify_one(),
            Stage::Render => self.render_ready.notify_one(),
        }
    }

    /// The next live request of `stage`, or `None` at shutdown.
    fn next(&self, stage: Stage) -> Option<Arc<Request>> {
        let mut queues = self.lock();
        loop {
            if queues.shutdown {
                return None;
            }
            let (queue, ready) = match stage {
                Stage::Read => (&mut queues.read, &self.read_ready),
                Stage::Render => (&mut queues.render, &self.render_ready),
            };
            while let Some(request) = queue.pop_front() {
                if !request.is_cancelled() {
                    return Some(request);
                }
            }
            queues = ready
                .wait(queues)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Sends a result unless the ticket is gone. `false` once the channel
    /// is closed (the pool is shutting down).
    fn deliver(&self, request: &Request, outcome: Result<Thumbnail, ThumbnailError>) -> bool {
        if request.is_cancelled() {
            return true;
        }
        let outcome = outcome.map(|image| {
            let (width, height) = thumbnail::fit(image.width, image.height, request.size);
            let image = if (width, height) == (image.width, image.height) {
                image
            } else {
                thumbnail::downscale(&image, width, height)
            };
            PaddedThumbnail::from(image)
        });
        self.results
            .send_blocking(ThumbnailResult {
                id: request.id,
                key: request.key.clone(),
                outcome,
            })
            .is_ok()
    }

    fn read(&self, request: Arc<Request>) -> bool {
        let fingerprint = match request.fingerprint() {
            Ok(fingerprint) => fingerprint,
            Err(error) => return self.deliver(&request, Err(error.into())),
        };
        match self.cache.load(&request.key, fingerprint) {
            Some(image) => self.deliver(&request, Ok(image)),
            None => {
                self.enqueue(Stage::Render, request);
                true
            }
        }
    }

    fn render(&self, request: Arc<Request>) -> bool {
        let fingerprint = match request.fingerprint() {
            Ok(fingerprint) => fingerprint,
            Err(error) => return self.deliver(&request, Err(error.into())),
        };
        // A duplicate request may have rendered it since the cache miss.
        if let Some(image) = self.cache.load(&request.key, fingerprint) {
            return self.deliver(&request, Ok(image));
        }
        let rendered = match (request.kind, &request.edited) {
            (MediaKind::Photo, Some(edited)) => edited.render(
                &request.source,
                &request.cancellable,
                Some(thumbnail::Fit::ShortEdge(thumbnail::THUMBNAIL_SHORT_EDGE)),
            ),
            (MediaKind::Photo, None) => {
                thumbnail::render_photo(&request.source, &request.cancellable)
            }
            (MediaKind::Video, _) => video::render_poster(&request.source, &request.cancellable),
        };
        match rendered {
            Ok(image) => {
                // A failed store (disk full, read-only cache) still shows
                // the thumbnail; it is rendered again next time.
                let _ = self.cache.store(&request.key, fingerprint, &image);
                self.deliver(&request, Ok(image))
            }
            Err(ThumbnailError::Cancelled) => true,
            Err(error) => self.deliver(&request, Err(error)),
        }
    }
}

pub struct ThumbnailPool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl ThumbnailPool {
    /// Starts the workers. Results arrive on the returned receiver.
    pub fn new(
        cache: ThumbnailCache,
        config: PoolConfig,
    ) -> (Self, async_channel::Receiver<ThumbnailResult>) {
        let (sender, receiver) = async_channel::bounded(config.result_capacity.max(1));
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            read_ready: Condvar::new(),
            render_ready: Condvar::new(),
            queue_capacity: config.queue_capacity.max(1),
            next_id: AtomicU64::new(0),
            cache,
            results: sender,
        });
        let spawn = |stage: Stage, index: usize| {
            let shared = Arc::clone(&shared);
            let name = match stage {
                Stage::Read => format!("thumb-read-{index}"),
                Stage::Render => format!("thumb-render-{index}"),
            };
            std::thread::Builder::new()
                .name(name)
                .spawn(move || {
                    while let Some(request) = shared.next(stage) {
                        let open = match stage {
                            Stage::Read => shared.read(request),
                            Stage::Render => shared.render(request),
                        };
                        if !open {
                            break;
                        }
                    }
                })
                .expect("spawn thumbnail worker")
        };
        let workers = (0..config.readers.max(1))
            .map(|index| spawn(Stage::Read, index))
            .chain((0..config.renderers.max(1)).map(|index| spawn(Stage::Render, index)))
            .collect();
        (Self { shared, workers }, receiver)
    }

    /// Asks for the thumbnail of `key`, made from `source`, with its short
    /// edge at most `size` physical pixels (capped at the cached size).
    /// Returns at once; keep the ticket while the result is wanted.
    pub fn request(
        &self,
        key: impl Into<String>,
        source: impl Into<PathBuf>,
        kind: MediaKind,
        size: u32,
    ) -> ThumbnailTicket {
        self.enqueue(key.into(), source.into(), kind, size, None)
    }

    /// [`Self::request`] for a photo shown with Shotwell's `edited`: its
    /// cached thumbnail is made again when they change.
    pub fn request_edited(
        &self,
        key: impl Into<String>,
        source: impl Into<PathBuf>,
        edited: Arc<Edited>,
        size: u32,
    ) -> ThumbnailTicket {
        self.enqueue(
            key.into(),
            source.into(),
            MediaKind::Photo,
            size,
            Some(edited),
        )
    }

    fn enqueue(
        &self,
        key: String,
        source: PathBuf,
        kind: MediaKind,
        size: u32,
        edited: Option<Arc<Edited>>,
    ) -> ThumbnailTicket {
        let request = Arc::new(Request {
            id: self.shared.next_id.fetch_add(1, Ordering::Relaxed),
            key,
            source,
            kind,
            size: size.max(1),
            edited,
            cancellable: gio::Cancellable::new(),
        });
        self.shared.enqueue(Stage::Read, Arc::clone(&request));
        ThumbnailTicket(request)
    }
}

impl Drop for ThumbnailPool {
    /// Stops the workers after their current item. Closing the channel
    /// releases any worker waiting on a full one.
    fn drop(&mut self) {
        let mut queues = self.shared.lock();
        queues.shutdown = true;
        let Queues { read, render, .. } = &mut *queues;
        for request in read.drain(..).chain(render.drain(..)) {
            request.cancellable.cancel();
        }
        drop(queues);
        self.shared.read_ready.notify_all();
        self.shared.render_ready.notify_all();
        self.shared.results.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
