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

use glister_media::{
    EditingPhoto, Thumbnail, ThumbnailError, metadata::Orientation, to_stored, to_upright,
};
use glister_shotwell_edits::{Adjustments, CropBox, Edits, RedEye, RgbImage};
use glister_ui_gtk::source::{Colours, Crop, CropFrame, FractionRect, LocalFuture, PhotoEditor};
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
    /// The photo's stored size, and the orientation it is shown in.
    stored: (u32, u32),
    orientation: Orientation,
    session: Session,
}

/// What the editor's thread hands back once the photo is decoded.
struct Opened {
    histogram: [u64; 256],
    auto: Adjustments,
    original: Thumbnail,
    stored: (u32, u32),
    orientation: Orientation,
}

/// What a preview shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    /// The photo with every edit.
    Edited,
    /// The photo straightened, uncropped, with its red-eye and colours.
    Straightened,
}

/// A preview to render.
struct Request {
    edits: Edits,
    picture: Picture,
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
                        stored: photo.stored_size(),
                        orientation: photo.orientation(),
                    };
                    if opened.send_blocking(Ok(ready)).is_err() {
                        return;
                    }
                    drop(opened);
                    let mut scaled = Scaled::default();
                    while let Some(request) = renderer.next() {
                        let preview = match request.picture {
                            Picture::Edited => shown.render(&photo, request.edits),
                            Picture::Straightened => {
                                scaled.render(&photo, &request.edits, long_edge)
                            }
                        };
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
                stored: opened.stored,
                orientation: opened.orientation,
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
        match (self.edits)() {
            Some(edits) => self.render(with_colours(edits, colours), Picture::Edited),
            None => Box::pin(std::future::ready(None)),
        }
    }

    fn crop(&self) -> Crop {
        crop_of(
            &(self.edits)().unwrap_or_default(),
            self.stored,
            self.orientation,
        )
    }

    fn crop_frame(&self, degrees: f64) -> CropFrame {
        crop_frame(self.stored, self.orientation, degrees)
    }

    fn straightened(&self, degrees: f64) -> LocalFuture<Option<gdk::Texture>> {
        match (self.edits)() {
            Some(mut edits) => {
                edits.straighten_degrees = Some(degrees);
                edits.crop = None;
                self.render(edits, Picture::Straightened)
            }
            None => Box::pin(std::future::ready(None)),
        }
    }
}

impl Editor {
    /// Asks the thread for `picture` with `edits`, in place of any picture
    /// it has not started yet.
    fn render(&self, edits: Edits, picture: Picture) -> LocalFuture<Option<gdk::Texture>> {
        let (reply, receiver) = async_channel::bounded(1);
        self.session
            .renderer
            .slot
            .lock()
            .expect("editor slot")
            .request = Some(Request {
            edits,
            picture,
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

/// The photo scaled with its red-eye made, which the crop mode turns by
/// each angle it is set to.
#[derive(Default)]
struct Scaled {
    made: Option<(Vec<RedEye>, RgbImage)>,
}

impl Scaled {
    /// The photo straightened by `edits`, uncropped, with their red-eye
    /// and colours.
    fn render(&mut self, photo: &EditingPhoto, edits: &Edits, long_edge: u32) -> RgbImage {
        if self
            .made
            .as_ref()
            .is_none_or(|(red_eyes, _)| *red_eyes != edits.red_eyes)
        {
            self.made = Some((edits.red_eyes.clone(), photo.scaled(edits, long_edge)));
        }
        let (_, scaled) = self.made.as_ref().expect("made just above");
        let mut image = photo.straightened(scaled, edits.straighten_degrees.unwrap_or(0.0));
        edits.apply_adjustments(&mut image);
        image
    }
}

/// The picture `degrees` straightens a photo stored `stored` large into,
/// in the stored pixels' frame.
fn canvas(stored: (u32, u32), degrees: f64) -> (u32, u32) {
    Edits {
        straighten_degrees: Some(degrees),
        ..Edits::default()
    }
    .geometry_size(stored.0, stored.1)
}

/// `size`, in the stored pixels' frame, as `orientation` shows it.
fn shown_size(orientation: Orientation, (width, height): (u32, u32)) -> (f64, f64) {
    let (width, height) = (f64::from(width), f64::from(height));
    if orientation.swaps_dimensions() {
        (height, width)
    } else {
        (width, height)
    }
}

/// The straightening and crop of `edits`, for a photo stored `stored`
/// large and shown in `orientation`.
pub(crate) fn crop_of(edits: &Edits, stored: (u32, u32), orientation: Orientation) -> Crop {
    let degrees = edits.straighten_degrees.unwrap_or(0.0);
    let canvas = canvas(stored, degrees);
    let (shown_width, shown_height) = shown_size(orientation, canvas);
    let rect = edits
        .crop
        .and_then(|crop| crop.region(canvas.0, canvas.1))
        .map(|(left, top, width, height)| {
            let corners = [
                (f64::from(left), f64::from(top)),
                (f64::from(left + width), f64::from(top + height)),
            ]
            .map(|point| to_upright(orientation, canvas.0, canvas.1, point));
            let (x0, x1) = min_max(corners[0].0, corners[1].0);
            let (y0, y1) = min_max(corners[0].1, corners[1].1);
            FractionRect {
                x: x0 / shown_width,
                y: y0 / shown_height,
                width: (x1 - x0) / shown_width,
                height: (y1 - y0) / shown_height,
            }
        });
    Crop {
        degrees,
        rect,
        stored,
    }
}

/// `crop`, for a photo shown in `orientation`, as Shotwell stores it: the
/// straightening, and the crop box in the straightened stored pixels.
pub(crate) fn crop_box(crop: &Crop, orientation: Orientation) -> (Option<f64>, Option<CropBox>) {
    let degrees = if crop.degrees.is_finite() {
        crop.degrees.clamp(-MAX_STRAIGHTEN, MAX_STRAIGHTEN)
    } else {
        0.0
    };
    let canvas = canvas(crop.stored, degrees);
    let (shown_width, shown_height) = shown_size(orientation, canvas);
    let whole = |rect: &FractionRect| {
        rect.x <= 0.0 && rect.y <= 0.0 && rect.x + rect.width >= 1.0 && rect.y + rect.height >= 1.0
    };
    let box_of = |rect: FractionRect| {
        let corners = [
            (rect.x * shown_width, rect.y * shown_height),
            (
                (rect.x + rect.width) * shown_width,
                (rect.y + rect.height) * shown_height,
            ),
        ]
        .map(|point| to_stored(orientation, canvas.0, canvas.1, point));
        let (x0, x1) = min_max(corners[0].0, corners[1].0);
        let (y0, y1) = min_max(corners[0].1, corners[1].1);
        let side = |value: f64, extent: u32| value.round().clamp(0.0, f64::from(extent)) as i32;
        // The right and bottom are the last pixels kept.
        CropBox::new(
            side(x0, canvas.0),
            side(y0, canvas.1),
            side(x1, canvas.0) - 1,
            side(y1, canvas.1) - 1,
        )
    };
    let crop_box = crop
        .rect
        .filter(|rect| degrees != 0.0 || !whole(rect))
        .map(box_of);
    ((degrees != 0.0).then_some(degrees), crop_box)
}

/// The photo stored `stored` large, shown in `orientation`, straightened
/// by `degrees`.
pub(crate) fn crop_frame(stored: (u32, u32), orientation: Orientation, degrees: f64) -> CropFrame {
    let canvas = canvas(stored, degrees);
    let (shown_width, shown_height) = shown_size(orientation, canvas);
    let straighten = Edits {
        straighten_degrees: Some(degrees),
        ..Edits::default()
    };
    let (width, height) = (f64::from(stored.0), f64::from(stored.1));
    let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)].map(|point| {
        let (x, y) = to_upright(
            orientation,
            canvas.0,
            canvas.1,
            straighten.point_to_geometry(stored.0, stored.1, point),
        );
        (x / shown_width, y / shown_height)
    });
    let (original_width, original_height) = shown_size(orientation, stored);
    CropFrame {
        aspect: shown_width / shown_height.max(1.0),
        corners,
        original_aspect: original_width / original_height.max(1.0),
        pixel_height: shown_height,
    }
}

fn min_max(a: f64, b: f64) -> (f64, f64) {
    (a.min(b), a.max(b))
}

/// Shotwell's straightening range, in degrees either way.
const MAX_STRAIGHTEN: f64 = 15.0;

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
    fn a_crop_goes_to_shotwell_and_back_in_every_orientation() {
        let rect = FractionRect {
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.6,
        };
        for orientation in [
            Orientation::Normal,
            Orientation::Rotate90,
            Orientation::Rotate180,
            Orientation::Rotate270,
            Orientation::FlipHorizontal,
            Orientation::Transpose,
        ] {
            for degrees in [0.0, 7.5, -12.0] {
                let crop = Crop {
                    degrees,
                    rect: Some(rect),
                    stored: (4000, 3000),
                };
                let (straighten, crop_box) = crop_box(&crop, orientation);
                let edits = Edits {
                    straighten_degrees: straighten,
                    crop: crop_box,
                    ..Edits::default()
                };
                let back = crop_of(&edits, (4000, 3000), orientation);
                assert_eq!(back.degrees, degrees);
                let shown = back.rect.expect("cropped");
                // A pixel at most, either way.
                for (got, wanted) in [
                    (shown.x, rect.x),
                    (shown.y, rect.y),
                    (shown.width, rect.width),
                    (shown.height, rect.height),
                ] {
                    assert!(
                        (got - wanted).abs() < 1.0 / 2500.0,
                        "{orientation:?} {degrees}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_whole_photo_unturned_is_no_crop() {
        let crop = Crop {
            degrees: 0.0,
            rect: Some(FractionRect::WHOLE),
            stored: (640, 480),
        };
        assert_eq!(crop_box(&crop, Orientation::Rotate90), (None, None));
    }

    #[test]
    fn a_straightened_photo_fits_its_frame_by_its_corners() {
        let frame = crop_frame((4000, 3000), Orientation::Rotate90, 10.0);
        // Shown upright: taller than wide, before and after turning.
        assert!((frame.original_aspect - 0.75).abs() < 1e-9);
        assert!(frame.aspect < 1.0);
        // Each corner touches one side of the frame.
        for (x, y) in frame.corners {
            let on_side = [x, y, 1.0 - x, 1.0 - y]
                .iter()
                .any(|distance| distance.abs() < 1e-3);
            assert!(on_side, "{x} {y}");
        }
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
