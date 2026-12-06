// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Thumbnails of the files a folder or a device holds, shown before they
//! are imported.
//!
//! One thread reads them, one at a time: a phone answers one request at a
//! time over USB anyway. A photo's thumbnail is the one its EXIF block
//! holds, in its first 64 KiB, which a phone reads in milliseconds; a
//! photo without one is read whole, then decoded in a glycin sandbox, as
//! any original. A video's is its poster frame, which GStreamer reads
//! where the video is, seeking to its index and to the frame: a few
//! megabytes, not the whole file. A request whose answer is no longer
//! awaited (its tile scrolled away) is skipped.

use std::{
    io::{self, Read},
    thread,
};

use glister_domain::MediaKind;
use glister_media::{
    Thumbnail, decode_exif_thumbnail, decode_photo_reduced, decode_video_thumbnail,
};
use gtk::{gio, prelude::*};

/// How much of a photo is read for the thumbnail its EXIF block holds:
/// a JPEG's EXIF segment is at most 64 KiB.
const HEAD: usize = 64 * 1024;

/// A photo larger than this is not read whole for its thumbnail.
const MAX_WHOLE: u64 = 64 << 20;

/// A thumbnail to read.
struct Request {
    file: gio::File,
    kind: MediaKind,
    size: u64,
    short_edge: u32,
    reply: async_channel::Sender<Option<Thumbnail>>,
}

/// The thread that reads the thumbnails.
pub(crate) struct ScannedThumbnails {
    requests: async_channel::Sender<Request>,
}

impl ScannedThumbnails {
    /// Starts the thread, which ends once this is dropped.
    pub(crate) fn new() -> Self {
        let (requests, received) = async_channel::unbounded::<Request>();
        let spawned = thread::Builder::new()
            .name("glister-scanned-thumbnails".to_owned())
            .spawn(move || {
                while let Ok(request) = received.recv_blocking() {
                    if request.reply.is_closed() {
                        continue;
                    }
                    let thumbnail = thumbnail(
                        &request.file,
                        request.kind,
                        request.size,
                        request.short_edge,
                    );
                    let _ = request.reply.send_blocking(thumbnail);
                }
            });
        if let Err(error) = spawned {
            eprintln!("glister: cannot start the thread of import thumbnails: {error}");
        }
        Self { requests }
    }

    /// The thumbnail of `file`, `size` bytes, about `short_edge` pixels on
    /// its short side, once read; `None` if it has none.
    pub(crate) fn request(
        &self,
        file: gio::File,
        kind: MediaKind,
        size: u64,
        short_edge: u32,
    ) -> async_channel::Receiver<Option<Thumbnail>> {
        let (reply, thumbnail) = async_channel::bounded(1);
        // A thread that did not start answers nothing: the receiver closes.
        let _ = self.requests.send_blocking(Request {
            file,
            kind,
            size,
            short_edge,
            reply,
        });
        thumbnail
    }
}

/// The thumbnail of `file`, read as the module's documentation says.
fn thumbnail(file: &gio::File, kind: MediaKind, size: u64, short_edge: u32) -> Option<Thumbnail> {
    if kind != MediaKind::Photo {
        return decode_video_thumbnail(&file.uri(), &gio::Cancellable::new(), short_edge).ok();
    }
    let mut stream = file.read(gio::Cancellable::NONE).ok()?.into_read();
    let mut head = Vec::with_capacity(HEAD);
    (&mut stream)
        .take(HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    if let Some(thumbnail) = decode_exif_thumbnail(&head, short_edge) {
        return Some(thumbnail);
    }
    if size > MAX_WHOLE {
        return None;
    }
    // The rest of it, after its head, into a file for the sandbox to read.
    let mut whole = tempfile::NamedTempFile::new().ok()?;
    io::Write::write_all(&mut whole, &head).ok()?;
    // No more than it was listed with: a file still being written stops
    // there, and does not decode.
    io::copy(&mut stream.take(MAX_WHOLE - head.len() as u64), &mut whole).ok()?;
    decode_photo_reduced(whole.path(), &gio::Cancellable::new(), short_edge).ok()
}
