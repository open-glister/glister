// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The user interface's view of the library: the timeline and the hover
//! card's facts from the library thread, thumbnails from the thumbnail
//! pool, full pictures from the viewer's decoders. Everything is awaited
//! on the GTK main loop; nothing here blocks it.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use glister_domain::{MediaItemId, MediaKind};
use glister_media::{
    PaddedThumbnail, PoolConfig, Thumbnail, ThumbnailCache, ThumbnailError, ThumbnailPool,
    ThumbnailTicket,
};
use glister_ui_gtk::source::{ItemDetails, ItemId, LibrarySource, LocalFuture, TimelineItem};
use gtk::{gdk, glib, prelude::*};

use crate::{
    details::{item_details, timeline_item},
    library::{Library, Opened, spawn_indexer},
    people_source::StorePeople,
    pictures::Pictures,
};

/// How long the timeline waits after a change before it is read again, so
/// that a run of changes (the indexer's batches) costs one reload.
const RELOAD_DELAY: Duration = Duration::from_secs(1);

/// What a thumbnail is made from.
pub(crate) struct ThumbnailFile {
    pub(crate) path: PathBuf,
    kind: glister_media::MediaKind,
    aspect_ratio: f32,
}

type Outcome = Result<PaddedThumbnail, ThumbnailError>;

/// Who waits for which thumbnail request, by ticket id.
type Waiting = Rc<RefCell<HashMap<u64, async_channel::Sender<Outcome>>>>;

pub struct StoreSource {
    library: Library,
    pool: ThumbnailPool,
    waiting: Waiting,
    pictures: Pictures,
    files: Rc<RefCell<HashMap<ItemId, ThumbnailFile>>>,
    /// Gets a message when the timeline changed; the indexer holds a
    /// sender once it runs.
    changed: async_channel::Sender<()>,
    changes: async_channel::Receiver<()>,
    /// The first timeline, read from the moment the library opens, until
    /// the interface asks for it.
    first_timeline: RefCell<Option<async_channel::Receiver<TimelineRead>>>,
}

/// The timeline, with what each item's thumbnail is made from.
type TimelineRead = Result<(Vec<TimelineItem>, HashMap<ItemId, ThumbnailFile>), String>;

impl StoreSource {
    /// The library whose database is at `database`, opened on its own
    /// thread, with thumbnails from `cache`. Must be called on the GTK
    /// main thread.
    pub fn open(database: PathBuf, cache: ThumbnailCache) -> Self {
        let (pool, results) = ThumbnailPool::new(cache, PoolConfig::default());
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
        let (changed, changes) = async_channel::bounded(1);
        let (library, first_timeline) = Library::open(database, read_timeline);
        Self {
            library,
            pool,
            waiting,
            pictures: Pictures::new(),
            files: Rc::default(),
            changed,
            changes,
            first_timeline: RefCell::new(Some(first_timeline)),
        }
    }

    /// The library's people, read through the same library thread and
    /// showing the timeline's files; the face scanner uses the models in
    /// `models`.
    pub fn people(&self, database: &std::path::Path, models: Option<PathBuf>) -> StorePeople {
        StorePeople::new(
            self.library.clone(),
            Rc::clone(&self.files),
            database,
            models,
        )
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

fn read_timeline(opened: &mut Opened) -> TimelineRead {
    let started = std::time::Instant::now();
    let entries = opened
        .store
        .timeline()
        .map_err(|error| format!("Cannot read the timeline: {error}"))?;
    let queried_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut files = HashMap::with_capacity(entries.len());
    let items = entries
        .iter()
        .map(|entry| {
            let item = timeline_item(entry);
            files.insert(
                item.id,
                ThumbnailFile {
                    path: entry.path.resolve(&opened.root),
                    kind: match entry.kind {
                        MediaKind::Photo => glister_media::MediaKind::Photo,
                        MediaKind::Video => glister_media::MediaKind::Video,
                    },
                    aspect_ratio: entry.aspect_ratio,
                },
            );
            item
        })
        .collect();
    glister_profiler::profile!(
        "library: timeline read in {:.1}ms, {queried_ms:.1}ms of it querying",
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok((items, files))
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

impl LibrarySource for StoreSource {
    fn timeline(&self) -> LocalFuture<Result<Vec<TimelineItem>, String>> {
        let first_timeline = self.first_timeline.take();
        let first = first_timeline.is_some();
        let library = self.library.clone();
        let changes = self.changes.clone();
        let changed = first.then(|| self.changed.clone());
        let files = Rc::clone(&self.files);
        Box::pin(async move {
            let reading = match first_timeline {
                Some(reading) => reading,
                None => {
                    // The source holds a sender: this waits for a change.
                    let _ = changes.recv().await;
                    glib::timeout_future(RELOAD_DELAY).await;
                    while changes.try_recv().is_ok() {}
                    library.run(read_timeline)
                }
            };
            let (items, thumbnail_files) = reading.recv().await.map_err(|_| {
                "The library thread stopped before the timeline was ready.".to_owned()
            })??;
            *files.borrow_mut() = thumbnail_files;
            // Files are read once the timeline is up, not before.
            if let Some(changed) = changed {
                spawn_indexer(library, changed);
            }
            Ok(items)
        })
    }

    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>> {
        let details = self.library.run(move |opened| {
            let id = MediaItemId::new(i64::try_from(id.0).ok()?)?;
            opened
                .store
                .item(id)
                .ok()
                .flatten()
                .map(|item| item_details(&item))
        });
        Box::pin(async move { details.recv().await.ok().flatten() })
    }

    fn thumbnail(&self, id: ItemId, edge: u32) -> LocalFuture<Option<gdk::Texture>> {
        let files = self.files.borrow();
        let Some(file) = files.get(&id) else {
            return Box::pin(std::future::ready(None));
        };
        let ticket = self.pool.request(
            id.0.to_string(),
            file.path.clone(),
            file.kind,
            short_edge(edge, file.aspect_ratio),
        );
        let (sender, outcome) = async_channel::bounded(1);
        self.waiting.borrow_mut().insert(ticket.id(), sender);
        let pending = Pending {
            ticket,
            waiting: Rc::clone(&self.waiting),
        };
        Box::pin(async move {
            let outcome = outcome.recv().await;
            drop(pending);
            outcome.ok()?.ok().map(padded_texture)
        })
    }

    fn picture(&self, id: ItemId) -> LocalFuture<Option<gdk::Texture>> {
        match self.files.borrow().get(&id) {
            Some(file) if file.kind == glister_media::MediaKind::Photo => {
                self.pictures.picture(file.path.clone())
            }
            _ => Box::pin(std::future::ready(None)),
        }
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
                let source =
                    StoreSource::open(database, ThumbnailCache::new(dir.path().join("cache")));
                let error = context
                    .block_on(source.timeline())
                    .expect_err("open failed");
                assert!(error.contains("Cannot open the library"), "{error}");
                assert!(error.contains("not a database"), "{error}");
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
