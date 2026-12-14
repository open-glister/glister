// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A photo open in the Edit card ([`PhotoEditor`]): its file is decoded
//! once, on a thread of its own, which then renders each change asked for
//! at the size of the screen, never on the GTK thread. The edits are
//! rendered by `glister_edits`, as for every other picture.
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

use glister_edits::{Adjustments, CropBox, Edits, Framing, MAX_STRAIGHTEN, RedEye, RgbImage};
use glister_media::{
    EditingPhoto, Thumbnail, ThumbnailError, metadata::Orientation, to_stored, to_upright,
};
use glister_ui_gtk::source::{
    Colours, Crop, CropFrame, FractionRect, LocalFuture, PhotoEditor, ShownEye, StoredEye,
};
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
    /// The crop mode's Auto was asked for: where its proposal goes.
    proposal: Option<async_channel::Sender<Option<Crop>>>,
    /// The editor was dropped: the thread ends.
    closed: bool,
}

#[derive(Default)]
struct Renderer {
    slot: Mutex<Slot>,
    ready: Condvar,
}

/// What the editor's thread does next.
enum Work {
    Render(Request),
    Propose(async_channel::Sender<Option<Crop>>),
}

impl Renderer {
    /// The next thing to do; `None` once closed.
    fn next(&self) -> Option<Work> {
        let mut slot = self.slot.lock().expect("editor slot");
        loop {
            if slot.closed {
                return None;
            }
            if let Some(reply) = slot.proposal.take() {
                return Some(Work::Propose(reply));
            }
            if let Some(request) = slot.request.take() {
                return Some(Work::Render(request));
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
                        histogram: glister_edits::intensities(&shown.image),
                        auto: Adjustments::auto_enhance(&shown.image),
                        original: shown.original.clone(),
                        stored: photo.stored_size(),
                        orientation: photo.orientation(),
                    };
                    if opened.send_blocking(Ok(ready)).is_err() {
                        return;
                    }
                    drop(opened);
                    let mut scaled = Scaled::default();
                    while let Some(work) = renderer.next() {
                        match work {
                            Work::Render(request) => {
                                let preview = match request.picture {
                                    Picture::Edited => shown.render(&photo, request.edits),
                                    Picture::Straightened => {
                                        scaled.render(&photo, &request.edits, long_edge)
                                    }
                                };
                                let _ = request.reply.try_send(preview);
                            }
                            Work::Propose(reply) => {
                                let _ = reply.try_send(proposed_crop(&photo));
                            }
                        }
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

    fn auto_crop(&self) -> LocalFuture<Option<Crop>> {
        let (reply, receiver) = async_channel::bounded(1);
        self.session
            .renderer
            .slot
            .lock()
            .expect("editor slot")
            .proposal = Some(reply);
        self.session.renderer.ready.notify_one();
        Box::pin(async move { receiver.recv().await.ok().flatten() })
    }

    fn red_eyes(&self) -> Vec<StoredEye> {
        (self.edits)()
            .map(|edits| edits.red_eyes.iter().map(stored_eye).collect())
            .unwrap_or_default()
    }

    fn stored_eye(&self, eye: ShownEye) -> StoredEye {
        to_stored_eye(
            &(self.edits)().unwrap_or_default(),
            self.stored,
            self.orientation,
            eye,
        )
    }

    fn shown_eye(&self, eye: StoredEye) -> ShownEye {
        to_shown_eye(
            &(self.edits)().unwrap_or_default(),
            self.stored,
            self.orientation,
            eye,
        )
    }

    fn with_red_eyes(&self, eyes: Vec<StoredEye>) -> LocalFuture<Option<gdk::Texture>> {
        match (self.edits)() {
            Some(mut edits) => {
                edits.red_eyes = eyes.iter().map(red_eye).collect();
                self.render(edits, Picture::Edited)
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
    /// The photo without any edit, scaled and turned: what it is with no
    /// geometry too, so scaled once for both.
    original: Thumbnail,
    geometry: Edits,
    image: RgbImage,
    long_edge: u32,
}

impl Shown {
    fn new(photo: &EditingPhoto, edits: Edits, long_edge: u32) -> Self {
        let original = photo.original(long_edge);
        let geometry = without_colours(edits);
        Self {
            image: with_geometry(photo, &original, &geometry, long_edge),
            original,
            geometry,
            long_edge,
        }
    }

    /// The photo with `edits`; made again first if their geometry is
    /// another.
    fn render(&mut self, photo: &EditingPhoto, edits: Edits) -> RgbImage {
        let geometry = without_colours(edits.clone());
        if geometry != self.geometry {
            self.image = with_geometry(photo, &self.original, &geometry, self.long_edge);
            self.geometry = geometry;
        }
        let mut image = self.image.clone();
        edits.apply_adjustments(&mut image);
        image
    }
}

/// `photo` with `geometry`, edits without colours, scaled and turned:
/// `original`, the photo scaled and turned without any edit, when they
/// are none.
fn with_geometry(
    photo: &EditingPhoto,
    original: &Thumbnail,
    geometry: &Edits,
    long_edge: u32,
) -> RgbImage {
    if geometry.is_empty() {
        RgbImage {
            width: original.width,
            height: original.height,
            pixels: original.pixels.clone(),
        }
    } else {
        photo.geometry(geometry, long_edge)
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

/// The long edge Auto reads a photo at: its rules were measured there.
const FRAMING_LONG_EDGE: u32 = 640;

/// What the crop mode's Auto proposes for `photo`, from its stored pixels
/// with no edit, small.
fn proposed_crop(photo: &EditingPhoto) -> Option<Crop> {
    let started = std::time::Instant::now();
    let small = photo.scaled(&Edits::default(), FRAMING_LONG_EDGE);
    let framing = glister_edits::auto_framing(&small);
    glister_profiler::profile!(
        "crop auto: {} in {:.1} ms",
        match framing {
            Some(Framing { print: Some(_), .. }) => "a print",
            Some(_) => "an angle",
            None => "nothing",
        },
        started.elapsed().as_secs_f64() * 1000.0
    );
    Some(crop_of_framing(
        &framing?,
        (small.width, small.height),
        photo.stored_size(),
        photo.orientation(),
    ))
}

/// `framing`, found in the photo `read` large, as a crop of the photo
/// stored `stored` large and shown in `orientation`.
fn crop_of_framing(
    framing: &Framing,
    read: (u32, u32),
    stored: (u32, u32),
    orientation: Orientation,
) -> Crop {
    // A tenth of a degree, as the crop mode's slider sets.
    let degrees = (framing.degrees * 10.0).round() / 10.0 + 0.0;
    let mut edits = Edits {
        straighten_degrees: (degrees != 0.0).then_some(degrees),
        ..Edits::default()
    };
    if let Some(corners) = framing.print {
        let scale = (
            f64::from(stored.0) / f64::from(read.0.max(1)),
            f64::from(stored.1) / f64::from(read.1.max(1)),
        );
        // Levelled, the picture's corners pair up along each side.
        let mut xs = [0.0; 4];
        let mut ys = [0.0; 4];
        for (index, (x, y)) in corners.into_iter().enumerate() {
            (xs[index], ys[index]) =
                edits.point_to_geometry(stored.0, stored.1, (x * scale.0, y * scale.1));
        }
        xs.sort_by(f64::total_cmp);
        ys.sort_by(f64::total_cmp);
        let side = |low: f64, high: f64| ((low + high) / 2.0).round() as i32;
        // The right and bottom are the last pixels kept.
        edits.crop = Some(CropBox::new(
            side(xs[0], xs[1]),
            side(ys[0], ys[1]),
            side(xs[2], xs[3]) - 1,
            side(ys[2], ys[3]) - 1,
        ));
    }
    crop_of(&edits, stored, orientation)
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

/// `crop`, for a photo shown in `orientation`, as its edits hold it: the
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

/// The disc `eye` of a photo stored `stored` large, shown in
/// `orientation` with `edits`, in its stored pixels.
pub(crate) fn to_stored_eye(
    edits: &Edits,
    stored: (u32, u32),
    orientation: Orientation,
    eye: ShownEye,
) -> StoredEye {
    let geometry = edits.geometry_size(stored.0, stored.1);
    let (shown_width, shown_height) = shown_size(orientation, geometry);
    let upright = (eye.x * shown_width, eye.y * shown_height);
    let (x, y) = edits.point_from_geometry(
        stored.0,
        stored.1,
        to_stored(orientation, geometry.0, geometry.1, upright),
    );
    let whole = |value: f64| {
        if value.is_finite() {
            value
                .round()
                .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        } else {
            0
        }
    };
    StoredEye {
        x: whole(x),
        y: whole(y),
        radius: whole(eye.radius * shown_height).max(1),
    }
}

/// Where the fix `eye` shows on a photo stored `stored` large, shown in
/// `orientation` with `edits`.
pub(crate) fn to_shown_eye(
    edits: &Edits,
    stored: (u32, u32),
    orientation: Orientation,
    eye: StoredEye,
) -> ShownEye {
    let geometry = edits.geometry_size(stored.0, stored.1);
    let (shown_width, shown_height) = shown_size(orientation, geometry);
    let point = edits.point_to_geometry(stored.0, stored.1, (f64::from(eye.x), f64::from(eye.y)));
    let (x, y) = to_upright(orientation, geometry.0, geometry.1, point);
    ShownEye {
        x: x / shown_width.max(1.0),
        y: y / shown_height.max(1.0),
        radius: f64::from(eye.radius) / shown_height.max(1.0),
    }
}

pub(crate) fn red_eye(eye: &StoredEye) -> RedEye {
    RedEye {
        center_x: eye.x,
        center_y: eye.y,
        radius: eye.radius.max(1),
    }
}

fn stored_eye(eye: &RedEye) -> StoredEye {
    StoredEye {
        x: eye.center_x,
        y: eye.center_y,
        radius: eye.radius,
    }
}

fn min_max(a: f64, b: f64) -> (f64, f64) {
    (a.min(b), a.max(b))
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

/// What a full slider of the Edit card is for the edits: the card's
/// sliders run from -100 to 100, the edits' from -1 to 1, and the
/// exposure's to [`Adjustments::MAX_EXPOSURE`] stops.
const SLIDER: f32 = 100.0;
const EXPOSURE_SLIDER: f32 = SLIDER / Adjustments::MAX_EXPOSURE;

/// `colours` as the edits hold them, each kept in its range.
fn adjustments(colours: Colours) -> Adjustments {
    let (black, white) = if colours.black < colours.white {
        (colours.black, colours.white)
    } else {
        (0, 255)
    };
    Adjustments {
        black_point: i32::from(black),
        white_point: i32::from(white),
        exposure: colours.exposure / EXPOSURE_SLIDER,
        contrast: colours.contrast / SLIDER,
        highlights: colours.highlights / SLIDER,
        shadows: colours.shadows / SLIDER,
        temperature: colours.temperature / SLIDER,
        tint: colours.tint / SLIDER,
        saturation: colours.saturation / SLIDER,
    }
    .normalised()
}

/// The edits' adjustments as the Edit card's sliders show them: whole
/// steps.
fn colours(adjustments: &Adjustments) -> Colours {
    let steps = |value: f32, slider: f32| (value * slider).round();
    Colours {
        black: adjustments.black_point.clamp(0, 255) as u8,
        white: adjustments.white_point.clamp(0, 255) as u8,
        exposure: steps(adjustments.exposure, EXPOSURE_SLIDER),
        contrast: steps(adjustments.contrast, SLIDER),
        highlights: steps(adjustments.highlights, SLIDER),
        shadows: steps(adjustments.shadows, SLIDER),
        temperature: steps(adjustments.temperature, SLIDER),
        tint: steps(adjustments.tint, SLIDER),
        saturation: steps(adjustments.saturation, SLIDER),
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
    fn colours_go_to_the_edits_and_back_the_same() {
        let colours = Colours {
            black: 12,
            white: 240,
            exposure: 37.0,
            contrast: -20.0,
            highlights: -81.0,
            shadows: 53.0,
            temperature: 15.0,
            tint: -1.0,
            saturation: 100.0,
        };
        let edits = with_colours(Edits::default(), colours);
        let adjustments = edits.adjustments.expect("adjustments");
        assert_eq!(super::colours(&adjustments), colours);
        // Half the exposure slider is a stop.
        assert!((adjustments.exposure - 0.74).abs() < 1e-6);
        assert!((adjustments.shadows - 0.53).abs() < 1e-6);
    }

    #[test]
    fn a_crop_goes_to_the_edits_and_back_in_every_orientation() {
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

    /// A 400 × 280 print, darker than the bed of the 640 × 480 scan it
    /// lies on, off its centre, turned by `degrees` clockwise.
    fn scan(degrees: f64) -> RgbImage {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut pixels = Vec::new();
        for y in 0..480 {
            for x in 0..640 {
                let (dx, dy) = (f64::from(x) - 330.0, f64::from(y) - 250.0);
                let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
                let value = if u.abs() > 200.0 || v.abs() > 140.0 {
                    238.0
                } else {
                    90.0 + 40.0 * (0.05 * u).sin() * (0.07 * v).cos()
                };
                pixels.extend([value as u8; 3]);
            }
        }
        RgbImage {
            width: 640,
            height: 480,
            pixels,
        }
    }

    #[test]
    fn auto_crops_a_scanned_print_to_its_paper_in_every_orientation() {
        for degrees in [-9.0, 4.0] {
            let scan = scan(degrees);
            let framing = glister_edits::auto_framing(&scan).expect("a print");
            let edits_shown_in = |orientation| {
                // Found in the photo read at half its stored size.
                let crop = crop_of_framing(&framing, (640, 480), (1280, 960), orientation);
                assert!(crop.rect.is_some(), "{orientation:?}");
                crop_box(&crop, orientation)
            };
            let (straighten, crop) = edits_shown_in(Orientation::Normal);
            assert_eq!(straighten, Some(-degrees));
            let crop = crop.expect("cropped");
            // The same stored pixels are kept however the photo is shown.
            for orientation in [
                Orientation::Rotate90,
                Orientation::Rotate180,
                Orientation::Rotate270,
                Orientation::FlipHorizontal,
                Orientation::Transpose,
            ] {
                let (turned_straighten, turned) = edits_shown_in(orientation);
                assert_eq!(turned_straighten, straighten, "{orientation:?}");
                let turned = turned.expect("cropped");
                for (got, wanted) in [
                    (turned.left, crop.left),
                    (turned.top, crop.top),
                    (turned.right, crop.right),
                    (turned.bottom, crop.bottom),
                ] {
                    assert!((got - wanted).abs() <= 1, "{orientation:?} {degrees}");
                }
            }
            // On the scan itself, the crop keeps the print, but a sliver
            // along its sides, and nothing of the bed.
            let half = CropBox::new(
                (crop.left + 1) / 2,
                (crop.top + 1) / 2,
                crop.right / 2,
                crop.bottom / 2,
            );
            let kept = Edits {
                straighten_degrees: straighten,
                crop: Some(half),
                ..Edits::default()
            }
            .apply_geometry(scan);
            assert!(
                (394..=400).contains(&kept.width),
                "{degrees}: {}",
                kept.width
            );
            assert!(
                (274..=280).contains(&kept.height),
                "{degrees}: {}",
                kept.height
            );
            let bed = kept
                .pixels
                .chunks_exact(3)
                .filter(|pixel| pixel[0] > 200 || pixel[0] < 20)
                .count();
            assert_eq!(bed, 0, "{degrees}");
        }
    }

    fn straightened_and_cropped() -> Edits {
        Edits {
            straighten_degrees: Some(6.0),
            crop: Some(CropBox::new(300, 200, 3299, 2599)),
            ..Edits::default()
        }
    }

    #[test]
    fn an_eye_goes_to_the_stored_pixels_and_back_in_every_orientation() {
        let edits = straightened_and_cropped();
        let eye = ShownEye {
            x: 0.3,
            y: 0.6,
            radius: 0.01,
        };
        for orientation in [
            Orientation::Normal,
            Orientation::Rotate90,
            Orientation::Rotate180,
            Orientation::Rotate270,
            Orientation::FlipHorizontal,
            Orientation::Transpose,
        ] {
            let stored = to_stored_eye(&edits, (4000, 3000), orientation, eye);
            let back = to_shown_eye(&edits, (4000, 3000), orientation, stored);
            // Half a pixel at most, from rounding.
            for (got, wanted) in [(back.x, eye.x), (back.y, eye.y)] {
                assert!((got - wanted).abs() < 1.0 / 2000.0, "{orientation:?}");
            }
            // A hundredth of the height shown: the crop's, or its width
            // turned.
            let wanted = if orientation.swaps_dimensions() {
                30
            } else {
                24
            };
            assert_eq!(stored.radius, wanted, "{orientation:?}");
        }
    }

    #[test]
    fn an_eye_clicked_on_a_straightened_and_cropped_photo_fixes_that_spot() {
        let edits = straightened_and_cropped();
        let (width, height) = (400, 300);
        let scaled = Edits {
            straighten_degrees: edits.straighten_degrees,
            crop: Some(CropBox::new(30, 20, 329, 259)),
            ..Edits::default()
        };
        let eye = ShownEye {
            x: 0.7,
            y: 0.25,
            radius: 0.02,
        };
        let mut fixed = scaled.clone();
        fixed.red_eyes = vec![red_eye(&to_stored_eye(
            &scaled,
            (width, height),
            Orientation::Normal,
            eye,
        ))];
        let red = RgbImage {
            width,
            height,
            pixels: [200, 20, 20].repeat((width * height) as usize),
        };
        let shown = fixed.apply_geometry(red);
        let at = |x: f64, y: f64| {
            let (x, y) = (
                (x * f64::from(shown.width)) as usize,
                (y * f64::from(shown.height)) as usize,
            );
            shown.pixels[(y * shown.width as usize + x) * 3]
        };
        assert_eq!(at(eye.x, eye.y), 20, "fixed where clicked");
        assert_eq!(at(eye.x - 0.1, eye.y), 200, "red elsewhere");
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
    fn a_photo_without_geometry_is_shown_as_its_original() {
        use glister_media::metadata::{CaptureModes, ImageFormat, PhotoMetadata};

        // Stored 320 × 200, shown turned, with something in every corner.
        let metadata = PhotoMetadata {
            format: ImageFormat::Jpeg,
            width: 320,
            height: 200,
            orientation: Orientation::Rotate90,
            captured: None,
            camera_make: None,
            camera_model: None,
            lens: None,
            f_number: None,
            exposure_time: None,
            iso: None,
            focal_length_mm: None,
            focal_length_35mm: None,
            gps: None,
            title: None,
            comment: None,
            image_description: None,
            capture_modes: CaptureModes::default(),
        };
        let pixels: Vec<u8> = (0..320u32 * 200)
            .flat_map(|index| [(index % 320 / 2) as u8, (index / 320) as u8, 90])
            .collect();
        let jpeg =
            glister_media::synthetic::jpeg(&pixels, 320, 200, &metadata, None).expect("jpeg");
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, jpeg).expect("write the photo");
        let photo = decode(&path, None, &gio::Cancellable::new()).expect("decoded");

        // Scaled to less than its size: with colours only, the original
        // itself, which is what the photo's edits render.
        let long_edge = 160;
        let colours = with_colours(
            Edits::default(),
            Colours {
                exposure: 20.0,
                ..Colours::default()
            },
        );
        let mut shown = Shown::new(&photo, colours.clone(), long_edge);
        let original = photo.original(long_edge);
        assert_eq!((original.width, original.height), (100, 160));
        assert_eq!(shown.original, original);
        assert_eq!(shown.image, photo.geometry(&Edits::default(), long_edge));

        // Cropped, then not again.
        let cropped = Edits {
            crop: Some(CropBox::new(40, 20, 239, 179)),
            ..colours.clone()
        };
        let mut wanted = photo.geometry(&without_colours(cropped.clone()), long_edge);
        assert_ne!(wanted.width, original.width);
        cropped.apply_adjustments(&mut wanted);
        assert_eq!(shown.render(&photo, cropped), wanted);
        let mut wanted = photo.geometry(&Edits::default(), long_edge);
        colours.apply_adjustments(&mut wanted);
        assert_eq!(shown.render(&photo, colours), wanted);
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
                exposure: 400.0,
                shadows: -300.0,
                highlights: f32::NAN,
                ..Colours::default()
            },
        );
        let adjustments = edits.adjustments.expect("adjustments");
        assert_eq!((adjustments.black_point, adjustments.white_point), (0, 255));
        assert_eq!(adjustments.exposure, Adjustments::MAX_EXPOSURE);
        assert_eq!(adjustments.shadows, -1.0);
        assert_eq!(adjustments.highlights, 0.0);
    }
}
