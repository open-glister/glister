// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Pictures at full resolution for the viewer, decoded from the originals
//! (glycin, sandboxed) on threads of their own, never on the GTK thread,
//! with the edits made in Shotwell rendered over them; for a video, its
//! poster frame at the video's own size (GStreamer).
//!
//! The viewer asks for the picture shown first, then its neighbours, and
//! drops the requests for pictures it moved away from. A dropped request
//! still queued is skipped, and one being decoded is cancelled, which
//! aborts glycin: holding an arrow key never queues decodes nobody waits
//! for.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use gtk::gio::{self, prelude::CancellableExt};
use gtk::{gdk, prelude::*};

use glister_media::{Edited, Picture, PictureFormat, ThumbnailError};
use glister_ui_gtk::source::LocalFuture;

/// Decoding threads: the picture shown and one neighbour at once. A full
/// decode takes tens of milliseconds, and glycin scales poorly beyond a
/// few threads.
const THREADS: usize = 2;

/// What a request decodes.
enum Original {
    /// A photo, with the edits made in Shotwell rendered over it, if any.
    Photo(Option<Arc<Edited>>),
    /// A video's poster frame.
    Video,
}

struct Request {
    path: PathBuf,
    original: Original,
    cancellable: gio::Cancellable,
    reply: async_channel::Sender<Option<Picture>>,
}

#[derive(Default)]
struct Queue {
    requests: VecDeque<Request>,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
}

impl Shared {
    /// The next request someone still waits for; `None` once closed.
    fn next(&self) -> Option<Request> {
        let mut queue = self.queue.lock().expect("picture queue");
        loop {
            if queue.closed {
                return None;
            }
            while let Some(request) = queue.requests.pop_front() {
                if !request.cancellable.is_cancelled() {
                    return Some(request);
                }
            }
            queue = self.ready.wait(queue).expect("picture queue");
        }
    }
}

pub struct Pictures {
    shared: Arc<Shared>,
}

impl Pictures {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        for index in 0..THREADS {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name(format!("glister-picture-{index}"))
                .spawn(move || {
                    while let Some(request) = shared.next() {
                        let picture = decode(&request);
                        let _ = request.reply.try_send(picture);
                    }
                })
                .expect("spawn a picture thread");
        }
        Self { shared }
    }

    /// The photo at `path` at full resolution, with Shotwell's `edited`
    /// if any, as a texture. Dropping the future cancels the decode.
    pub fn picture(
        &self,
        path: PathBuf,
        edited: Option<Arc<Edited>>,
    ) -> LocalFuture<Option<gdk::Texture>> {
        self.request(path, Original::Photo(edited))
    }

    /// The poster frame of the video at `path`, at the video's own size,
    /// as a texture. Dropping the future cancels the decode.
    pub fn video_poster(&self, path: PathBuf) -> LocalFuture<Option<gdk::Texture>> {
        self.request(path, Original::Video)
    }

    fn request(&self, path: PathBuf, original: Original) -> LocalFuture<Option<gdk::Texture>> {
        let (reply, receiver) = async_channel::bounded(1);
        let cancellable = gio::Cancellable::new();
        self.shared
            .queue
            .lock()
            .expect("picture queue")
            .requests
            .push_back(Request {
                path,
                original,
                cancellable: cancellable.clone(),
                reply,
            });
        self.shared.ready.notify_one();
        let guard = CancelOnDrop(cancellable);
        Box::pin(async move {
            let picture = receiver.recv().await.ok().flatten();
            drop(guard);
            picture.map(texture)
        })
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let mut queue = self.shared.queue.lock().expect("picture queue");
        queue.closed = true;
        for request in queue.requests.drain(..) {
            request.cancellable.cancel();
        }
        self.shared.ready.notify_all();
    }
}

/// Cancels a request whose future was dropped.
pub(crate) struct CancelOnDrop(pub(crate) gio::Cancellable);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn decode(request: &Request) -> Option<Picture> {
    let started = std::time::Instant::now();
    let decoded = match &request.original {
        Original::Photo(Some(edited)) => edited.decode_picture(&request.path, &request.cancellable),
        Original::Photo(None) => glister_media::decode_picture(&request.path, &request.cancellable),
        Original::Video => glister_media::decode_video_poster(&request.path, &request.cancellable),
    };
    match decoded {
        Ok(picture) => {
            glister_profiler::profile!(
                "viewer: {}x{} {} decoded in {:.1}ms",
                picture.width,
                picture.height,
                match request.original {
                    Original::Photo(Some(_)) => "picture with the edits made in Shotwell",
                    Original::Photo(None) => "picture",
                    Original::Video => "video poster",
                },
                started.elapsed().as_secs_f64() * 1000.0
            );
            Some(picture)
        }
        Err(ThumbnailError::Cancelled) => None,
        Err(error) => {
            eprintln!("glister: cannot show a picture: {error}");
            None
        }
    }
}

/// The picture as a texture over the decoder's own memory.
fn texture(picture: Picture) -> gdk::Texture {
    let format = match picture.format {
        PictureFormat::Rgb8 => gdk::MemoryFormat::R8g8b8,
        PictureFormat::Rgba8Premultiplied => gdk::MemoryFormat::R8g8b8a8Premultiplied,
    };
    gdk::MemoryTexture::new(
        picture.width as i32,
        picture.height as i32,
        format,
        &picture.bytes,
        picture.stride as usize,
    )
    .upcast()
}
