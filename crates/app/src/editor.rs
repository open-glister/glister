// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A photo open in the Edit card ([`PhotoEditor`]): its file is decoded
//! once, on a thread of its own, which then renders each change asked for
//! at the size of the screen, never on the GTK thread. The edits are
//! rendered by `glister_shotwell_edits`, as for every other picture.
//!
//! The thread keeps the photo with its red-eye, straightening and crop
//! made, scaled and turned: a change of colours only adjusts a copy of
//! it. Only the newest change asked for is rendered: while one is, the
//! next ones replace each other, and a slider dragged quickly skips the
//! values it went past.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Condvar, Mutex},
};

use glister_media::{EditingPhoto, Thumbnail, ThumbnailError, metadata::Orientation};
use glister_shotwell_edits::{Adjustments, Edits, RgbImage};
use glister_ui_gtk::source::{Colours, LocalFuture, PhotoEditor};
use gtk::{gdk, gio, prelude::*};

use crate::source::texture;

/// The photo being edited, as the Edit card reads it.
pub(crate) struct Editor {
    /// The photo's edits as the library holds them now: the stored ones
    /// a preview changes the colours of.
    edits: Box<dyn Fn() -> Option<Edits>>,
    histogram: [u64; 256],
    auto: Colours,
    original: gdk::Texture,
    session: Session,
}

/// What the editor's thread hands back once the photo is decoded.
struct Opened {
    histogram: [u64; 256],
    auto: Adjustments,
    original: Thumbnail,
}

/// A preview to render.
struct Request {
    edits: Edits,
    reply: async_channel::Sender<RgbImage>,
}

#[derive(Default)]
struct Slot {
    /// The newest preview asked for and not started yet.
    request: Option<Request>,
    /// The editor was dropped: the thread ends.
    closed: bool,
}

#[derive(Default)]
struct Renderer {
    slot: Mutex<Slot>,
    ready: Condvar,
}

impl Renderer {
    /// The next preview to render; `None` once closed.
    fn next(&self) -> Option<Request> {
        let mut slot = self.slot.lock().expect("editor slot");
        loop {
            if slot.closed {
                return None;
            }
            if let Some(request) = slot.request.take() {
                return Some(request);
            }
            slot = self.ready.wait(slot).expect("editor slot");
        }
    }

    fn close(&self) {
        self.slot.lock().expect("editor slot").closed = true;
        self.ready.notify_all();
    }
}

impl Editor {
    /// Opens the photo at `path`, which `edits` gives the edits of as the
    /// library holds them, at most `long_edge` large. It is shown in
    /// `orientation` when given, else as its file says.
    pub(crate) fn open(
        path: PathBuf,
        orientation: Option<Orientation>,
        edits: Box<dyn Fn() -> Option<Edits>>,
        long_edge: u32,
    ) -> LocalFuture<Result<Rc<dyn PhotoEditor>, String>> {
        let Some(first) = edits() else {
            return Box::pin(std::future::ready(Err(
                "The photo is no longer in the library.".to_owned(),
            )));
        };
        let renderer = Arc::new(Renderer::default());
        let (opened, receiver) = async_channel::bounded(1);
        let cancellable = gio::Cancellable::new();
        let thread = {
            let renderer = Arc::clone(&renderer);
            let cancellable = cancellable.clone();
            std::thread::Builder::new()
                .name("glister-editor".to_owned())
                .spawn(move || {
                    let photo = decode(&path, orientation, &cancellable);
                    let photo = match photo {
                        Ok(photo) => photo,
                        Err(error) => {
                            let _ = opened.send_blocking(Err(error));
                            return;
                        }
                    };
                    let mut shown = Shown::new(&photo, first, long_edge);
                    let ready = Opened {
                        histogram: glister_shotwell_edits::intensities(&shown.image),
                        auto: Adjustments::auto_enhance(&shown.image),
                        original: photo.original(long_edge),
                    };
                    if opened.send_blocking(Ok(ready)).is_err() {
                        return;
                    }
                    drop(opened);
                    while let Some(request) = renderer.next() {
                        let preview = shown.render(&photo, request.edits);
                        let _ = request.reply.try_send(preview);
                    }
                })
        };
        // Ends the thread if the opening is dropped, the photo decoded or
        // not, and with the editor otherwise.
        let session = Session {
            renderer,
            cancellable,
        };
        Box::pin(async move {
            thread.map_err(|error| format!("Cannot open the photo: {error}"))?;
            let opened = receiver
                .recv()
                .await
                .map_err(|_| "Cannot open the photo.".to_owned())?;
            let opened = opened.map_err(|error| format!("Cannot open the photo: {error}"))?;
            let editor: Rc<dyn PhotoEditor> = Rc::new(Editor {
                edits,
                histogram: opened.histogram,
                auto: colours(&opened.auto),
                original: texture(opened.original),
                session,
            });
            Ok(editor)
        })
    }
}

impl PhotoEditor for Editor {
    fn colours(&self) -> Colours {
        (self.edits)()
            .and_then(|edits| edits.adjustments)
            .map_or_else(Colours::default, |adjustments| colours(&adjustments))
    }

    fn histogram(&self) -> &[u64; 256] {
        &self.histogram
    }

    fn auto(&self) -> Colours {
        self.auto
    }

    fn original(&self) -> gdk::Texture {
        self.original.clone()
    }

    fn preview(&self, colours: Colours) -> LocalFuture<Option<gdk::Texture>> {
        let Some(edits) = (self.edits)() else {
            return Box::pin(std::future::ready(None));
        };
        let (reply, receiver) = async_channel::bounded(1);
        self.session
            .renderer
            .slot
            .lock()
            .expect("editor slot")
            .request = Some(Request {
            edits: with_colours(edits, colours),
            reply,
        });
        self.session.renderer.ready.notify_one();
        Box::pin(async move {
            let image = receiver.recv().await.ok()?;
            Some(texture(Thumbnail {
                width: image.width,
                height: image.height,
                pixels: image.pixels,
            }))
        })
    }
}

/// The photo at `path`, decoded for editing, shown in `orientation`, else
/// as its file says.
fn decode(
    path: &Path,
    orientation: Option<Orientation>,
    cancellable: &gio::Cancellable,
) -> Result<EditingPhoto, ThumbnailError> {
    let orientation = match orientation {
        Some(orientation) => orientation,
        None => glister_media::metadata::read_photo_metadata(path)
            .map(|metadata| metadata.orientation)
            .unwrap_or(Orientation::Normal),
    };
    EditingPhoto::open(path, orientation, cancellable)
}

/// The photo with the red-eye, straightening and crop of `geometry`,
/// scaled and turned, which a change of colours adjusts a copy of.
struct Shown {
    geometry: Edits,
    image: RgbImage,
    long_edge: u32,
}

impl Shown {
    fn new(photo: &EditingPhoto, edits: Edits, long_edge: u32) -> Self {
        let geometry = without_colours(edits);
        Self {
            image: photo.geometry(&geometry, long_edge),
            geometry,
            long_edge,
        }
    }

    /// The photo with `edits`; made again first if their geometry is
    /// another.
    fn render(&mut self, photo: &EditingPhoto, edits: Edits) -> RgbImage {
        let geometry = without_colours(edits.clone());
        if geometry != self.geometry {
            *self = Self::new(photo, geometry, self.long_edge);
        }
        let mut image = self.image.clone();
        edits.apply_adjustments(&mut image);
        image
    }
}

fn without_colours(mut edits: Edits) -> Edits {
    edits.adjustments = None;
    edits
}

/// `edits` with `colours` in place of their colour adjustments.
pub(crate) fn with_colours(mut edits: Edits, colours: Colours) -> Edits {
    edits.adjustments = Some(adjustments(colours)).filter(|adjustments| !adjustments.is_identity());
    edits
}

/// `colours` as Shotwell's sliders hold them, each kept in its range.
fn adjustments(colours: Colours) -> Adjustments {
    let within = |value: f32, low: f32, high: f32| {
        if value.is_finite() {
            value.clamp(low, high)
        } else {
            0.0
        }
    };
    let (black, white) = if colours.black < colours.white {
        (colours.black, colours.white)
    } else {
        (0, 255)
    };
    Adjustments {
        black_point: i32::from(black),
        white_point: i32::from(white),
        shadows: within(colours.shadows, 0.0, 32.0),
        highlights: within(colours.highlights, -32.0, 0.0),
        temperature: within(colours.temperature, -16.0, 16.0),
        tint: within(colours.tint, -16.0, 16.0),
        saturation: within(colours.saturation, -16.0, 16.0),
        exposure: within(colours.exposure, -16.0, 16.0),
        contrast: within(colours.contrast, -16.0, 16.0),
    }
}

/// Shotwell's slider values as the Edit card shows them.
fn colours(adjustments: &Adjustments) -> Colours {
    Colours {
        black: adjustments.black_point.clamp(0, 255) as u8,
        white: adjustments.white_point.clamp(0, 255) as u8,
        exposure: adjustments.exposure,
        contrast: adjustments.contrast,
        highlights: adjustments.highlights,
        shadows: adjustments.shadows,
        temperature: adjustments.temperature,
        tint: adjustments.tint,
        saturation: adjustments.saturation,
    }
}

/// The editor's thread: dropped, it cancels the decode under way and
/// ends the thread, which then frees the photo.
struct Session {
    renderer: Arc<Renderer>,
    cancellable: gio::Cancellable,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancellable.cancel();
        self.renderer.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_to_shotwell_and_back_the_same() {
        let colours = Colours {
            black: 12,
            white: 240,
            exposure: 3.0,
            contrast: -2.0,
            highlights: -8.0,
            shadows: 5.0,
            temperature: 1.5,
            tint: -1.0,
            saturation: 4.0,
        };
        let edits = with_colours(Edits::default(), colours);
        assert_eq!(
            super::colours(&edits.adjustments.expect("adjustments")),
            colours
        );
    }

    #[test]
    fn colours_at_rest_leave_no_adjustment() {
        let edits = with_colours(Edits::default(), Colours::default());
        assert_eq!(edits.adjustments, None);
        assert!(edits.is_empty());
    }

    #[test]
    fn colours_out_of_range_are_brought_back_in() {
        let edits = with_colours(
            Edits::default(),
            Colours {
                black: 200,
                white: 100,
                exposure: 40.0,
                shadows: -3.0,
                highlights: f32::NAN,
                ..Colours::default()
            },
        );
        let adjustments = edits.adjustments.expect("adjustments");
        assert_eq!((adjustments.black_point, adjustments.white_point), (0, 255));
        assert_eq!(adjustments.exposure, 16.0);
        assert_eq!(adjustments.shadows, 0.0);
        assert_eq!(adjustments.highlights, 0.0);
    }
}
