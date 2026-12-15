// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's picture: one item over a dark backdrop, fitted to the
//! whole view, or zoomed around a point, and the marks laid over it (the
//! faces mode's boxes and names).
//!
//! - A double click toggles between fitted and 100 % (one pixel of the
//!   picture per pixel of the screen) around the pointer; Ctrl and the
//!   wheel, or a pinch, zoom around the pointer. Zoomed, a drag or the
//!   wheel moves the picture.
//! - Two fingers turning ask for quarter turns
//!   ([`PictureView::connect_turn`]). Two fingers do one or the other, as
//!   [`Pinch`] decides: turned first, they stop zooming.
//! - While drawing ([`PictureView::set_drawing`]), a drag draws a box over
//!   the picture instead, handed to [`PictureView::connect_box_drawn`].
//! - Fitted, a drag from the picture takes it out of the window, as
//!   [`PictureView::set_drag_content`] offers it: a copy, never a move.
//! - It opens by growing from where the item's thumbnail was, the backdrop
//!   fading in, and closes by shrinking back to it.
//!
//! - Around the picture, unless turned off ([`PictureView::set_blurred`]),
//!   the same picture fills the view, blurred and dimmed, so its colours
//!   continue past its edges. The blur is made once per picture, from a
//!   thumbnail, into a small texture the view then stretches.
//! - A slideshow cross-fades from one picture, with its fill, to the next
//!   ([`PictureView::cross_fade_to`]).
//! - Without animations (`gtk-enable-animations` off, as GNOME's "Reduce
//!   Animation" sets it), opening and closing, the cross-fade and the
//!   fill's fade happen at once.
//! - A video playing is drawn in place of its poster, from the frames of
//!   its paintable ([`PictureView::set_video`]), until the next item.
//!   A Motion Photo's clip is drawn over the photo, within its place,
//!   which keeps its shape ([`PictureView::set_clip`]).
//!
//! The texture is drawn by the GPU, with mipmaps when it is shown smaller
//! than it is, so a full-resolution picture stays smooth when fitted. A
//! picture larger than the screen comes with a copy no larger than it
//! ([`crate::screen_copy`]), drawn in its place while the picture shows no
//! larger than the copy: the GPU uploads the full picture only once zoomed
//! past it, and keeps it only while the item is shown.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::{
    glass::{BLUR_RADIUS, BLUR_REACH, mirrors},
    people_source::FaceBox,
};

/// Called with each box drawn.
type BoxDrawn = Box<dyn Fn(FaceBox)>;

/// Called with the quarter turns two fingers ask for, to the right when
/// positive; says whether the picture turns.
type Turned = Box<dyn Fn(i32) -> bool>;

/// How far two fingers turn before the picture does, in radians: 30°.
/// Fingers that pinch to zoom turn by less.
const TURN_AT: f64 = std::f64::consts::FRAC_PI_6;

/// How much two fingers spread, or close, before they are zooming for
/// good. Fingers that turn spread by less.
const ZOOM_AT: f64 = 1.25;

/// What two fingers on the picture are doing: zooming or turning it,
/// whichever they did first. Until then the picture zooms with them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Pinch {
    #[default]
    Undecided,
    Zoom,
    /// The quarter turns asked for so far, to the right when positive.
    Turn(i32),
}

impl Pinch {
    /// The gesture once its fingers are `scale` times as far apart as
    /// they started.
    pub(crate) fn scaled(self, scale: f64) -> Self {
        if self == Pinch::Undecided && !(1.0 / ZOOM_AT..ZOOM_AT).contains(&scale) {
            Pinch::Zoom
        } else {
            self
        }
    }

    /// The gesture once its fingers have turned by `angle` radians from
    /// where they started, clockwise when positive: a quarter turn at
    /// [`TURN_AT`], then one more for each further 90°, never one back.
    /// GTK gives the angle within one turn, so half a turn is the most a
    /// gesture can tell: two quarter turns.
    pub(crate) fn turned(self, angle: f64) -> Self {
        use std::f64::consts::{FRAC_PI_2, PI, TAU};
        let made = match self {
            Pinch::Undecided => 0,
            Pinch::Zoom => return self,
            Pinch::Turn(made) => made,
        };
        // The shorter way round.
        let angle = (angle + PI).rem_euclid(TAU) - PI;
        if angle.abs() < TURN_AT {
            return self;
        }
        let due = 1 + ((angle.abs() - TURN_AT) / FRAC_PI_2) as i32;
        let due = if angle < 0.0 { -due } else { due };
        if made == 0 || (due.signum() == made.signum() && due.abs() > made.abs()) {
            Pinch::Turn(due)
        } else {
            self
        }
    }
}

/// What a drag of the picture out of the view offers, if anything.
type DragContent = Box<dyn Fn() -> Option<gdk::ContentProvider>>;

/// The backdrop: near black, as in the mockup, in both themes, so the
/// picture's colours read the same.
const BACKDROP: gdk::RGBA = gdk::RGBA::new(0.043, 0.043, 0.047, 1.0);

/// The longer edge of the blurred fill's texture, in pixels: the glass
/// blur over it spreads each colour across about a tenth of the view.
const FILL_EDGE: f32 = 192.0;

/// How bright the blurred fill is: dimmed, so the picture stands out.
const FILL_BRIGHTNESS: f32 = 0.7;

/// How long a blurred fill made after the picture showed takes to fade
/// in.
const FILL_FADE: Duration = Duration::from_millis(150);

/// How long the picture takes to grow from its thumbnail, and to shrink
/// back to it.
const OPEN_DURATION: Duration = Duration::from_millis(200);
const CLOSE_DURATION: Duration = Duration::from_millis(160);

/// How long a picture takes to cross-fade into the next.
const CROSS_FADE: Duration = Duration::from_millis(600);

/// How far zooming goes past 100 %.
const MAX_ZOOM: f32 = 4.0;

/// How much one wheel notch zooms.
const WHEEL_ZOOM: f64 = 1.25;

/// How far one wheel notch moves a zoomed picture, in pixels.
const WHEEL_STEP: f64 = 64.0;

/// A scroller that counts in whole wheel notches, for what takes a step
/// a notch: its `scroll` handler asks [`wheel_notches`] of what it is
/// given. A touchpad's scrolling adds up in `pending`, which starts
/// afresh with each of its gestures.
pub(crate) fn notch_scroller(pending: &std::rc::Rc<Cell<f64>>) -> gtk::EventControllerScroll {
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let pending = std::rc::Rc::clone(pending);
    scroll.connect_scroll_end(move |_| pending.set(0.0));
    scroll
}

/// How many wheel notches `scroll` moved by `dy`: a touchpad scrolls
/// [`WHEEL_STEP`] pixels for one.
pub(crate) fn wheel_notches(scroll: &gtk::EventControllerScroll, dy: f64) -> f64 {
    match scroll.unit() {
        gdk::ScrollUnit::Surface => dy / WHEEL_STEP,
        _ => dy,
    }
}

/// The whole notches scrolled once `notches` join those `pending`, which
/// keeps the fraction left for the next scroll.
pub(crate) fn whole_notches(pending: &Cell<f64>, notches: f64) -> f64 {
    let total = pending.get() + notches;
    let whole = total.trunc();
    pending.set(total - whole);
    whole
}

/// A drawn box smaller than this, in pixels, is a slip.
const SMALLEST_BOX: f32 = 16.0;

/// Between a mark's box and its name.
const TAG_GAP: f32 = 4.0;

/// A box over the picture, and the name under it.
pub struct Mark {
    /// Where, as fractions of the picture.
    pub bounds: FaceBox,
    pub frame: gtk::Widget,
    pub tag: gtk::Widget,
}

/// The rectangle a picture of `aspect` takes when fitted, centred, in a
/// `width` by `height` area.
pub fn fitted(width: f32, height: f32, aspect: f32) -> graphene::Rect {
    if width / height > aspect {
        let shown = height * aspect;
        graphene::Rect::new((width - shown) / 2.0, 0.0, shown, height)
    } else {
        let shown = width / aspect;
        graphene::Rect::new(0.0, (height - shown) / 2.0, width, shown)
    }
}

/// The box from (`x0`, `y0`) to (`x1`, `y1`) in the view, as fractions of
/// `picture`, cut to it.
pub fn face_box(picture: &graphene::Rect, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> FaceBox {
    let fraction = |value: f32, start: f32, size: f32| ((value - start) / size).clamp(0.0, 1.0);
    let (left, right) = (
        fraction(x0.min(x1), picture.x(), picture.width()),
        fraction(x0.max(x1), picture.x(), picture.width()),
    );
    let (top, bottom) = (
        fraction(y0.min(y1), picture.y(), picture.height()),
        fraction(y0.max(y1), picture.y(), picture.height()),
    );
    FaceBox {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// `rect` grown or shrunk by `factor` around (`x`, `y`).
fn scaled_around(rect: &graphene::Rect, factor: f32, x: f32, y: f32) -> graphene::Rect {
    graphene::Rect::new(
        x - (x - rect.x()) * factor,
        y - (y - rect.y()) * factor,
        rect.width() * factor,
        rect.height() * factor,
    )
}

/// `rect` moved to cover as much of a `width` by `height` view as it can:
/// centred along an axis where it is smaller than the view, else with no
/// gap at either edge.
fn kept_in_view(rect: &graphene::Rect, width: f32, height: f32) -> graphene::Rect {
    let place = |start: f32, size: f32, room: f32| {
        if size <= room {
            (room - size) / 2.0
        } else {
            start.clamp(room - size, 0.0)
        }
    };
    graphene::Rect::new(
        place(rect.x(), rect.width(), width),
        place(rect.y(), rect.height(), height),
        rect.width(),
        rect.height(),
    )
}

fn lerp_rect(from: &graphene::Rect, to: &graphene::Rect, t: f32) -> graphene::Rect {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    graphene::Rect::new(
        lerp(from.x(), to.x()),
        lerp(from.y(), to.y()),
        lerp(from.width(), to.width()),
        lerp(from.height(), to.height()),
    )
}

/// The rectangle a picture of `aspect` takes when it covers, centred, a
/// `width` by `height` area.
fn covering(width: f32, height: f32, aspect: f32) -> graphene::Rect {
    let (shown_width, shown_height) = if width / height > aspect {
        (width, width / aspect)
    } else {
        (height * aspect, height)
    };
    graphene::Rect::new(
        (width - shown_width) / 2.0,
        (height - shown_height) / 2.0,
        shown_width,
        shown_height,
    )
}

/// `source` blurred and dimmed into a small texture, its edges mirrored
/// as the glass does, so they do not darken.
fn blurred_fill(renderer: &gsk::Renderer, source: &gdk::Texture) -> gdk::Texture {
    let aspect = source.width() as f32 / source.height().max(1) as f32;
    let (width, height) = if aspect >= 1.0 {
        (FILL_EDGE, (FILL_EDGE / aspect).round().max(1.0))
    } else {
        ((FILL_EDGE * aspect).round().max(1.0), FILL_EDGE)
    };
    let extent = graphene::Rect::new(0.0, 0.0, width, height);
    let snapshot = gtk::Snapshot::new();
    let dim = FILL_BRIGHTNESS;
    snapshot.push_color_matrix(
        &graphene::Matrix::from_float([
            dim, 0.0, 0.0, 0.0, 0.0, dim, 0.0, 0.0, 0.0, 0.0, dim, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]),
        &graphene::Vec4::zero(),
    );
    snapshot.push_blur(BLUR_RADIUS);
    for mirror in mirrors(&extent, &extent.inset_r(-BLUR_REACH, -BLUR_REACH)) {
        snapshot.push_clip(&mirror.region);
        snapshot.save();
        snapshot.translate(&graphene::Point::new(mirror.offset.0, mirror.offset.1));
        snapshot.scale(mirror.scale.0, mirror.scale.1);
        snapshot.append_scaled_texture(source, gsk::ScalingFilter::Trilinear, &extent);
        snapshot.restore();
        snapshot.pop();
    }
    snapshot.pop();
    snapshot.pop();
    let node = snapshot.to_node().expect("a blurred texture");
    renderer.render_texture(&node, Some(&extent))
}

/// Whether a screen copy `copy_width` pixels wide draws the picture
/// `device_width` device pixels wide as sharp as the full picture does.
fn copy_suffices(copy_width: i32, device_width: f32) -> bool {
    // Half a pixel short is rounding, not a blur.
    device_width <= copy_width as f32 + 0.5
}

/// `texture` again, over the same pixels, which a memory texture shares
/// without copying: a texture of its own, whose GPU copy goes with it.
fn rewrapped(texture: &gdk::Texture) -> gdk::Texture {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(texture.format());
    downloader.set_color_state(&texture.color_state());
    let (bytes, stride) = downloader.download_bytes();
    gdk::MemoryTextureBuilder::new()
        .set_width(texture.width())
        .set_height(texture.height())
        .set_format(texture.format())
        .set_color_state(&texture.color_state())
        .set_bytes(Some(&bytes))
        .set_stride(stride)
        .build()
}

/// Width over height of `texture`, which is oriented.
fn aspect_of(texture: &gdk::Texture) -> f32 {
    texture.width() as f32 / texture.height().max(1) as f32
}

/// Ease out, cubic.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// The picture a cross-fade leaves, fitted, with its fill.
struct Outgoing {
    texture: gdk::Texture,
    aspect: f32,
    fill: Option<gdk::Texture>,
    fill_opacity: f32,
}

/// A transition under way: the picture moving from `from` to `to`
/// (`None`: where it is shown), the backdrop fading in when opening, out
/// when closing.
struct Transition {
    from: Option<graphene::Rect>,
    to: Option<graphene::Rect>,
    closing: bool,
    /// Frame-clock time it started at, in microseconds; set on its first
    /// frame.
    started: Option<i64>,
    duration: Duration,
    /// Called once it ends.
    done: Option<Box<dyn FnOnce()>>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PictureView {
        pub(super) texture: RefCell<Option<gdk::Texture>>,
        /// A copy of the texture no larger than the screen, drawn in its
        /// place while the picture shows no larger.
        pub(super) screen: RefCell<Option<gdk::Texture>>,
        /// The texture as drawn past its screen copy, made then: its GPU
        /// copy goes once another item is shown.
        pub(super) full: RefCell<Option<gdk::Texture>>,
        pub(super) aspect: Cell<f32>,
        /// The picture's rectangle when zoomed; `None` when fitted.
        pub(super) zoomed: Cell<Option<graphene::Rect>>,
        pub(super) marks: RefCell<Vec<Mark>>,
        pub(super) transition: RefCell<Option<Transition>>,
        pub(super) progress: Cell<f32>,
        pub(super) tick: RefCell<Option<gtk::TickCallbackId>>,
        /// Whether a drag draws a box.
        pub(super) drawing: Cell<bool>,
        /// The box being drawn, in the view: start and current corner.
        pub(super) drawn: Cell<Option<(f32, f32, f32, f32)>>,
        /// Where a pan started: the picture's rectangle then.
        pub(super) pan_from: Cell<Option<graphene::Rect>>,
        /// The zoom when a pinch started.
        pub(super) pinch_from: Cell<Option<graphene::Rect>>,
        /// What the two fingers on the picture are doing.
        pub(super) pinch: Cell<Pinch>,
        pub(super) turned: RefCell<Option<Turned>>,
        pub(super) pointer: Cell<(f32, f32)>,
        pub(super) box_drawn: RefCell<Option<BoxDrawn>>,
        /// What a drag of the picture out of the view offers.
        pub(super) drag_content: RefCell<Option<DragContent>>,
        /// Whether the picture is surrounded by its blurred fill.
        pub(super) blurred: Cell<bool>,
        /// The blurred fill, once made.
        pub(super) fill: RefCell<Option<gdk::Texture>>,
        /// The fill's opacity, below 1 while it fades in.
        pub(super) fill_opacity: Cell<f32>,
        pub(super) fill_tick: RefCell<Option<gtk::TickCallbackId>>,
        /// Whether the item was painted since it was shown.
        pub(super) painted: Cell<bool>,
        /// The picture being cross-faded from, and how far the fade is.
        pub(super) outgoing: RefCell<Option<Outgoing>>,
        pub(super) fade: Cell<f32>,
        pub(super) fade_tick: RefCell<Option<gtk::TickCallbackId>>,
        /// The video playing, drawn in place of the texture, and its
        /// handlers.
        pub(super) video: RefCell<Option<(gdk::Paintable, [glib::SignalHandlerId; 2])>>,
        /// Whether the video is a photo's clip, drawn over the texture.
        pub(super) clip: Cell<bool>,
        /// Where a fitted picture is fitted: the crop mode leaves room for
        /// its bars. `None` for the whole view.
        pub(super) area: Cell<Option<graphene::Rect>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PictureView {
        const NAME: &'static str = "GlisterPictureView";
        type Type = super::PictureView;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("pictureview");
            // An image, as GTK's own picture, which a screen reader can
            // name (a generic widget cannot have a name).
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for PictureView {
        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.set_overflow(gtk::Overflow::Hidden);
            view.set_focusable(true);
            self.progress.set(1.0);
            self.blurred.set(true);
            view.add_gestures();
        }

        fn dispose(&self) {
            self.obj().set_video(None);
            for mark in self.marks.take() {
                mark.frame.unparent();
                mark.tag.unparent();
            }
        }
    }

    impl WidgetImpl for PictureView {
        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let view = self.obj();
            if let Some(zoomed) = self.zoomed.get() {
                self.zoomed
                    .set(Some(kept_in_view(&zoomed, width as f32, height as f32)));
            }
            let picture = view.picture_rect();
            for mark in self.marks.borrow().iter() {
                let left = picture.x() + mark.bounds.x * picture.width();
                let top = picture.y() + mark.bounds.y * picture.height();
                let box_width = (mark.bounds.width * picture.width()).max(1.0);
                let box_height = (mark.bounds.height * picture.height()).max(1.0);
                let place = |widget: &gtk::Widget, x: f32, y: f32, width: i32, height: i32| {
                    widget.allocate(
                        width,
                        height,
                        -1,
                        Some(gsk::Transform::new().translate(&graphene::Point::new(x, y))),
                    );
                };
                place(
                    &mark.frame,
                    left.round(),
                    top.round(),
                    box_width.round() as i32,
                    box_height.round() as i32,
                );
                let (_, natural) = mark.tag.preferred_size();
                place(
                    &mark.tag,
                    (left + box_width / 2.0 - natural.width() as f32 / 2.0).round(),
                    (top + box_height + TAG_GAP).round(),
                    natural.width(),
                    natural.height(),
                );
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let view = self.obj();
            let (width, height) = (view.width() as f32, view.height() as f32);
            let bounds = graphene::Rect::new(0.0, 0.0, width, height);
            let (rect, backdrop) = view.shown();
            let mut color = BACKDROP;
            color.set_alpha(backdrop);
            snapshot.append_color(&color, &bounds);
            let outgoing = self.outgoing.borrow();
            if let Some(outgoing) = outgoing.as_ref() {
                snapshot.push_cross_fade(f64::from(self.fade.get()));
                view.snapshot_picture(
                    snapshot,
                    outgoing.fill.as_ref(),
                    backdrop * outgoing.fill_opacity,
                    Some(&outgoing.texture),
                    &fitted(width, height, outgoing.aspect),
                );
                snapshot.pop();
            }
            let video = self.video.borrow();
            let video = video.as_ref().map(|(paintable, _)| paintable);
            let clip = self.clip.get();
            let texture = view.texture_for(&rect).filter(|_| video.is_none() || clip);
            view.snapshot_picture(
                snapshot,
                self.fill.borrow().as_ref(),
                backdrop * self.fill_opacity.get(),
                texture.as_ref(),
                &rect,
            );
            if let Some(video) = video {
                // A clip of another shape than its photo fits inside it.
                let aspect = video.intrinsic_aspect_ratio() as f32;
                let frame = if clip && aspect > 0.0 {
                    let inner = fitted(rect.width(), rect.height(), aspect);
                    inner.offset_r(rect.x(), rect.y())
                } else {
                    rect
                };
                snapshot.save();
                snapshot.translate(&graphene::Point::new(frame.x(), frame.y()));
                video.snapshot(
                    snapshot,
                    f64::from(frame.width()),
                    f64::from(frame.height()),
                );
                snapshot.restore();
            }
            if outgoing.is_some() {
                snapshot.pop();
            }
            self.painted.set(true);
            if self.transition.borrow().is_some() {
                return;
            }
            if let Some((x0, y0, x1, y1)) = self.drawn.get() {
                // Over the photo: white on a dark edge reads on any picture.
                let drawn =
                    graphene::Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
                let dark = gdk::RGBA::new(0.0, 0.0, 0.0, 0.6);
                let light = gdk::RGBA::new(1.0, 1.0, 1.0, 0.95);
                snapshot.append_border(
                    &gsk::RoundedRect::from_rect(drawn.inset_r(-1.0, -1.0), 0.0),
                    &[4.0; 4],
                    &[dark; 4],
                );
                snapshot.append_border(
                    &gsk::RoundedRect::from_rect(drawn, 0.0),
                    &[2.0; 4],
                    &[light; 4],
                );
            }
            for mark in self.marks.borrow().iter() {
                view.snapshot_child(&mark.frame, snapshot);
                view.snapshot_child(&mark.tag, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct PictureView(ObjectSubclass<imp::PictureView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for PictureView {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl PictureView {
    /// Shows a new item, `aspect` wide over high, fitted, with `texture`
    /// meanwhile if any, and its `screen` copy if it has one.
    pub fn show(&self, aspect: f32, texture: Option<gdk::Texture>, screen: Option<gdk::Texture>) {
        let imp = self.imp();
        // The texture's shape wins: an item not indexed yet has none.
        let aspect = texture.as_ref().map_or(aspect, aspect_of);
        imp.aspect.set(aspect.max(0.01));
        imp.zoomed.set(None);
        imp.texture.replace(texture);
        imp.screen.replace(screen);
        imp.full.replace(None);
        imp.fill.replace(None);
        if let Some(tick) = imp.fill_tick.take() {
            tick.remove();
        }
        imp.painted.set(false);
        imp.outgoing.replace(None);
        if let Some(tick) = imp.fade_tick.take() {
            tick.remove();
        }
        self.set_video(None);
        self.set_marks(Vec::new());
        self.queue_allocate();
        self.queue_draw();
    }

    /// Shows a new item as [`Self::show`] does, cross-fading into it from
    /// the picture shown, if any, unless animations are off.
    pub fn cross_fade_to(
        &self,
        aspect: f32,
        texture: Option<gdk::Texture>,
        screen: Option<gdk::Texture>,
    ) {
        if !self.animates() {
            self.show(aspect, texture, screen);
            return;
        }
        let imp = self.imp();
        // Fitted, so its screen copy if it has one: a zoomed picture fades
        // out fitted.
        let shown = imp
            .screen
            .borrow()
            .clone()
            .or_else(|| imp.texture.borrow().clone());
        let outgoing = shown.map(|texture| Outgoing {
            texture,
            aspect: imp.aspect.get(),
            fill: imp.fill.borrow().clone(),
            fill_opacity: imp.fill_opacity.get(),
        });
        self.show(aspect, texture, screen);
        let Some(outgoing) = outgoing else {
            return;
        };
        imp.outgoing.replace(Some(outgoing));
        imp.fade.set(0.0);
        let from: Cell<Option<i64>> = Cell::new(None);
        let id = self.add_tick_callback(move |view, clock| {
            let now = clock.frame_time();
            let started = from.get().unwrap_or(now);
            from.set(Some(started));
            let progress = ((now - started) as f32 / CROSS_FADE.as_micros() as f32).min(1.0);
            let imp = view.imp();
            imp.fade.set(progress);
            view.queue_draw();
            if progress < 1.0 {
                return glib::ControlFlow::Continue;
            }
            imp.outgoing.replace(None);
            imp.fade_tick.take();
            glib::ControlFlow::Break
        });
        imp.fade_tick.replace(Some(id));
    }

    /// Draws `fill`, at `fill_opacity`, over the whole view, and `texture`
    /// at `rect`.
    fn snapshot_picture(
        &self,
        snapshot: &gtk::Snapshot,
        fill: Option<&gdk::Texture>,
        fill_opacity: f32,
        texture: Option<&gdk::Texture>,
        rect: &graphene::Rect,
    ) {
        if let Some(fill) = fill {
            snapshot.push_opacity(f64::from(fill_opacity));
            snapshot.append_scaled_texture(
                fill,
                gsk::ScalingFilter::Linear,
                &covering(self.width() as f32, self.height() as f32, aspect_of(fill)),
            );
            snapshot.pop();
        }
        if let Some(texture) = texture {
            let device_width = rect.width() * self.device_scale();
            // Mipmaps when shown smaller: no shimmer from a picture
            // several times the screen's size.
            let filter = if device_width < texture.width() as f32 {
                gsk::ScalingFilter::Trilinear
            } else {
                gsk::ScalingFilter::Linear
            };
            snapshot.append_scaled_texture(texture, filter, rect);
        }
    }

    /// Whether the picture is surrounded by its blurred fill, or by the
    /// plain backdrop.
    pub fn set_blurred(&self, blurred: bool) {
        let imp = self.imp();
        imp.blurred.set(blurred);
        if !blurred {
            imp.fill.replace(None);
        }
        self.queue_draw();
    }

    /// Whether the item shown has its blurred fill.
    pub fn has_fill(&self) -> bool {
        self.imp().fill.borrow().is_some()
    }

    /// Fills the view around the picture with `source`, a thumbnail of the
    /// item shown, blurred; at once while the item is new on screen or
    /// without animations, else fading in.
    pub fn fill_from(&self, source: &gdk::Texture) {
        let imp = self.imp();
        if !imp.blurred.get() {
            return;
        }
        let Some(renderer) = self.native().and_then(|native| native.renderer()) else {
            return;
        };
        let started = std::time::Instant::now();
        imp.fill.replace(Some(blurred_fill(&renderer, source)));
        glister_profiler::profile!(
            "viewer: blurred fill made in {:.2}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.queue_draw();
        if !imp.painted.get() || !self.animates() {
            imp.fill_opacity.set(1.0);
            return;
        }
        imp.fill_opacity.set(0.0);
        if let Some(tick) = imp.fill_tick.take() {
            tick.remove();
        }
        let from: Cell<Option<i64>> = Cell::new(None);
        let id = self.add_tick_callback(move |view, clock| {
            let now = clock.frame_time();
            let started = from.get().unwrap_or(now);
            from.set(Some(started));
            let opacity = ((now - started) as f32 / FILL_FADE.as_micros() as f32).min(1.0);
            let imp = view.imp();
            imp.fill_opacity.set(opacity);
            view.queue_draw();
            if opacity < 1.0 {
                return glib::ControlFlow::Continue;
            }
            imp.fill_tick.take();
            glib::ControlFlow::Break
        });
        imp.fill_tick.replace(Some(id));
    }

    /// Shows the same item sharper: as large as before, with the
    /// texture's `screen` copy if it has one.
    /// A texture of another shape, as an unindexed item's first one, is
    /// fitted afresh; a thumbnail's rounding is not a new shape.
    pub fn sharpen(&self, texture: gdk::Texture, screen: Option<gdk::Texture>) {
        let imp = self.imp();
        let aspect = aspect_of(&texture);
        if (aspect - imp.aspect.get()).abs() > 0.01 * imp.aspect.get() {
            imp.aspect.set(aspect.max(0.01));
            imp.zoomed.set(None);
            self.queue_allocate();
        }
        imp.texture.replace(Some(texture));
        imp.screen.replace(screen);
        imp.full.replace(None);
        self.queue_draw();
    }

    /// The texture to draw at `rect`: the screen copy while it is large
    /// enough, else the full texture, as drawn past its copy.
    fn texture_for(&self, rect: &graphene::Rect) -> Option<gdk::Texture> {
        let imp = self.imp();
        let texture = imp.texture.borrow();
        let texture = texture.as_ref()?;
        let screen = imp.screen.borrow();
        let Some(screen) = screen.as_ref() else {
            return Some(texture.clone());
        };
        if copy_suffices(screen.width(), rect.width() * self.device_scale()) {
            return Some(screen.clone());
        }
        let mut full = imp.full.borrow_mut();
        Some(full.get_or_insert_with(|| rewrapped(texture)).clone())
    }

    /// Device pixels per pixel of the view: the surface's scale, a
    /// fractional one included.
    fn device_scale(&self) -> f32 {
        self.native()
            .and_then(|native| native.surface())
            .map_or(f64::from(self.scale_factor()), |surface| surface.scale()) as f32
    }

    /// The size of the screen the view is on, in device pixels: the
    /// largest a fitted picture shows. `None` while it is on none.
    pub fn screen_size(&self) -> Option<(u32, u32)> {
        let surface = self.native()?.surface()?;
        let monitor = self.display().monitor_at_surface(&surface)?;
        let geometry = monitor.geometry();
        let scale = surface.scale();
        let device = |size: i32| (f64::from(size) * scale).ceil() as u32;
        Some((device(geometry.width()), device(geometry.height())))
    }

    /// Draws `video`'s frames in place of the texture, fitted to its
    /// shape, until another item is shown; `None` goes back to the
    /// texture.
    pub fn set_video(&self, video: Option<&gdk::Paintable>) {
        self.draw_frames(video, false);
    }

    /// Draws `clip`'s frames over the photo shown, in its place, which
    /// keeps its shape, until another item is shown; `None` goes back to
    /// the photo.
    pub fn set_clip(&self, clip: Option<&gdk::Paintable>) {
        self.draw_frames(clip, true);
    }

    /// Draws `frames` as a video or, `clip`, as a photo's clip.
    fn draw_frames(&self, frames: Option<&gdk::Paintable>, clip: bool) {
        let imp = self.imp();
        if let Some((old, handlers)) = imp.video.take() {
            for handler in handlers {
                old.disconnect(handler);
            }
        }
        imp.clip.set(clip);
        if let Some(video) = frames {
            let view = self.downgrade();
            let contents = video.connect_invalidate_contents(move |_| {
                if let Some(view) = view.upgrade() {
                    view.queue_draw();
                }
            });
            let view = self.downgrade();
            let size = video.connect_invalidate_size(move |video| {
                if let Some(view) = view.upgrade() {
                    view.video_shaped(video);
                }
            });
            imp.video.replace(Some((video.clone(), [contents, size])));
            self.video_shaped(video);
        }
        self.queue_draw();
    }

    /// Whether a video's or a clip's frames are drawn.
    pub fn has_video(&self) -> bool {
        self.imp().video.borrow().is_some()
    }

    /// Fits the picture to `video`'s shape, once it knows it, unless it
    /// is a clip, which takes the photo's.
    fn video_shaped(&self, video: &gdk::Paintable) {
        let aspect = video.intrinsic_aspect_ratio() as f32;
        let imp = self.imp();
        if imp.clip.get() {
            self.queue_draw();
        } else if aspect > 0.0 && (aspect - imp.aspect.get()).abs() > 0.01 * imp.aspect.get() {
            imp.aspect.set(aspect);
            imp.zoomed.set(None);
            self.queue_allocate();
        }
    }

    /// The texture shown.
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    /// Whether the desktop wants animations: GNOME's "Reduce Animation"
    /// turns `gtk-enable-animations` off, and the picture then changes at
    /// once.
    fn animates(&self) -> bool {
        self.settings().is_gtk_enable_animations()
    }

    /// Where the picture is, fitted or zoomed, out of any transition.
    pub fn picture_rect(&self) -> graphene::Rect {
        let imp = self.imp();
        imp.zoomed.get().unwrap_or_else(|| {
            let area = imp.area.get().unwrap_or_else(|| {
                graphene::Rect::new(0.0, 0.0, self.width() as f32, self.height() as f32)
            });
            fitted(
                area.width().max(1.0),
                area.height().max(1.0),
                imp.aspect.get().max(0.01),
            )
            .offset_r(area.x(), area.y())
        })
    }

    /// Fits the picture within `area` of the view; `None` within the
    /// whole view.
    pub fn set_area(&self, area: Option<graphene::Rect>) {
        let imp = self.imp();
        if imp.area.get() == area {
            return;
        }
        imp.area.set(area);
        imp.zoomed.set(None);
        self.queue_allocate();
        self.queue_draw();
    }

    /// Shows the picture exactly `aspect` wide over high, fitted, as the
    /// crop mode lays its box over it: [`Self::sharpen`] keeps a shape
    /// within a hundredth.
    pub fn set_aspect(&self, aspect: f32) {
        let imp = self.imp();
        imp.aspect.set(aspect.max(0.01));
        imp.zoomed.set(None);
        self.queue_allocate();
        self.queue_draw();
    }

    /// Whether the picture is zoomed in.
    pub fn is_zoomed(&self) -> bool {
        self.imp().zoomed.get().is_some()
    }

    /// Where the picture is drawn now, and the backdrop's opacity.
    fn shown(&self) -> (graphene::Rect, f32) {
        let imp = self.imp();
        let picture = self.picture_rect();
        let t = ease(imp.progress.get());
        match imp.transition.borrow().as_ref() {
            Some(transition) => {
                let from = transition.from.unwrap_or(picture);
                let to = transition.to.unwrap_or(picture);
                let backdrop = if transition.closing { 1.0 - t } else { t };
                (lerp_rect(&from, &to, t), backdrop)
            }
            None => (picture, 1.0),
        }
    }

    /// Grows the picture from `from`, the thumbnail's place in the view,
    /// as the backdrop fades in; or fades in in place.
    pub fn open_from(&self, from: Option<graphene::Rect>) {
        self.start_transition(Transition {
            from,
            to: None,
            closing: false,
            started: None,
            duration: OPEN_DURATION,
            done: None,
        });
    }

    /// Shrinks the picture back to `to`, or fades it out in place, then
    /// calls `done`.
    pub fn close_to(&self, to: Option<graphene::Rect>, done: impl FnOnce() + 'static) {
        let from = self.shown().0;
        self.start_transition(Transition {
            from: Some(from),
            to: Some(to.unwrap_or(from)),
            closing: true,
            started: None,
            duration: CLOSE_DURATION,
            done: Some(Box::new(done)),
        });
    }

    /// Whether the picture is opening or closing.
    #[cfg(test)]
    pub(crate) fn is_moving(&self) -> bool {
        self.imp().transition.borrow().is_some()
    }

    fn start_transition(&self, mut transition: Transition) {
        // Without animations, it ends on its first frame.
        if !self.animates() {
            transition.duration = Duration::ZERO;
        }
        let imp = self.imp();
        // A transition under way ends where it is: a close during the
        // open shrinks from where the picture got to.
        if let Some(done) = imp
            .transition
            .replace(Some(transition))
            .and_then(|old| old.done)
        {
            done();
        }
        imp.progress.set(0.0);
        if imp.tick.borrow().is_none() {
            let id = self.add_tick_callback(|view, clock| {
                view.advance(clock.frame_time());
                glib::ControlFlow::Continue
            });
            imp.tick.replace(Some(id));
        }
        self.queue_draw();
    }

    /// Moves the transition on to the frame at `now` microseconds.
    fn advance(&self, now: i64) {
        let imp = self.imp();
        let mut guard = imp.transition.borrow_mut();
        let Some(transition) = guard.as_mut() else {
            return;
        };
        let started = *transition.started.get_or_insert(now);
        let progress = if transition.duration.is_zero() {
            1.0
        } else {
            ((now - started) as f32 / transition.duration.as_micros() as f32).clamp(0.0, 1.0)
        };
        imp.progress.set(progress);
        self.queue_draw();
        if progress < 1.0 {
            return;
        }
        let done = guard.take().and_then(|transition| transition.done);
        drop(guard);
        if let Some(tick) = imp.tick.take() {
            tick.remove();
        }
        imp.progress.set(1.0);
        if let Some(done) = done {
            done();
        }
    }

    /// Lays `marks` over the picture, in place of those there.
    pub fn set_marks(&self, marks: Vec<Mark>) {
        for mark in self.imp().marks.replace(Vec::new()) {
            mark.frame.unparent();
            mark.tag.unparent();
        }
        for mark in &marks {
            mark.frame.set_parent(self);
            mark.tag.set_parent(self);
        }
        self.imp().marks.replace(marks);
        self.queue_allocate();
    }

    /// What a drag of the fitted picture out of the view offers: `content`
    /// makes it as the drag starts, or refuses it.
    pub fn set_drag_content(&self, content: impl Fn() -> Option<gdk::ContentProvider> + 'static) {
        self.imp().drag_content.replace(Some(Box::new(content)));
    }

    /// Whether a drag draws a box, rather than moving a zoomed picture.
    pub fn set_drawing(&self, drawing: bool) {
        self.imp().drawing.set(drawing);
        self.imp().drawn.set(None);
        self.queue_draw();
    }

    /// `callback` gets each box drawn, as fractions of the picture.
    pub fn connect_box_drawn(&self, callback: impl Fn(FaceBox) + 'static) {
        self.imp().box_drawn.replace(Some(Box::new(callback)));
    }

    /// Sets what two fingers turning on the picture ask: `callback` gets
    /// the quarter turns, to the right when positive, and says whether the
    /// picture turns. If not, the fingers go on zooming.
    pub fn connect_turn(&self, callback: impl Fn(i32) -> bool + 'static) {
        self.imp().turned.replace(Some(Box::new(callback)));
    }

    /// Two fingers have turned by `angle` radians since they came down.
    fn fingers_turned(&self, angle: f64) {
        let imp = self.imp();
        let before = imp.pinch.get();
        let Pinch::Turn(asked) = before.turned(angle) else {
            return;
        };
        let made = match before {
            Pinch::Turn(made) => made,
            _ => 0,
        };
        if asked == made {
            return;
        }
        let turns = imp
            .turned
            .borrow()
            .as_ref()
            .is_some_and(|turned| turned(asked - made));
        if !turns {
            imp.pinch.set(Pinch::Zoom);
            return;
        }
        imp.pinch.set(Pinch::Turn(asked));
        // What the fingers zoomed on their way is taken back.
        if before == Pinch::Undecided
            && let Some(from) = imp.pinch_from.get()
        {
            let centre = from.center();
            self.zoom_around(from, 1.0, centre.x(), centre.y());
        }
    }

    /// Zooms by `factor` around (`x`, `y`), between fitted and
    /// [`MAX_ZOOM`] times 100 %.
    fn zoom_around(&self, from: graphene::Rect, factor: f32, x: f32, y: f32) {
        let imp = self.imp();
        let (width, height) = (self.width() as f32, self.height() as f32);
        let fit = fitted(width, height, imp.aspect.get().max(0.01));
        let largest = self.actual_width() * MAX_ZOOM;
        let target = (from.width() * factor).min(largest.max(fit.width()));
        if target <= fit.width() + 0.5 {
            imp.zoomed.set(None);
        } else {
            let rect = scaled_around(&from, target / from.width(), x, y);
            imp.zoomed.set(Some(kept_in_view(&rect, width, height)));
        }
        self.queue_allocate();
        self.queue_draw();
    }

    /// The picture's width at 100 %, in pixels of the view: one pixel of
    /// the full picture per device pixel.
    fn actual_width(&self) -> f32 {
        let width = self
            .imp()
            .texture
            .borrow()
            .as_ref()
            .map_or(0, gdk::Texture::width);
        width as f32 / self.device_scale().max(0.01)
    }

    /// Fitted, or 100 % around (`x`, `y`).
    fn toggle_actual_size(&self, x: f32, y: f32) {
        if self.is_zoomed() {
            self.imp().zoomed.set(None);
            self.queue_allocate();
            self.queue_draw();
            return;
        }
        let from = self.picture_rect();
        self.zoom_around(from, self.actual_width() / from.width(), x, y);
    }

    /// Moves a zoomed picture by (`dx`, `dy`) from `from`.
    fn pan(&self, from: graphene::Rect, dx: f32, dy: f32) {
        let moved = graphene::Rect::new(from.x() + dx, from.y() + dy, from.width(), from.height());
        self.imp().zoomed.set(Some(kept_in_view(
            &moved,
            self.width() as f32,
            self.height() as f32,
        )));
        self.queue_allocate();
        self.queue_draw();
    }

    fn add_gestures(&self) {
        let click = gtk::GestureClick::new();
        click.connect_pressed(|gesture, presses, x, y| {
            let Some(view) = gesture.widget().and_downcast::<PictureView>() else {
                return;
            };
            view.grab_focus();
            if presses == 2 && view.imp().transition.borrow().is_none() {
                view.toggle_actual_size(x as f32, y as f32);
            }
        });
        self.add_controller(click);

        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion(|controller, x, y| {
            if let Some(view) = controller.widget().and_downcast::<PictureView>() {
                view.imp().pointer.set((x as f32, y as f32));
            }
        });
        self.add_controller(motion);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.connect_scroll(|controller, dx, dy| {
            let Some(view) = controller.widget().and_downcast::<PictureView>() else {
                return glib::Propagation::Proceed;
            };
            let (x, y) = view.imp().pointer.get();
            let from = view.picture_rect();
            if controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                view.zoom_around(from, WHEEL_ZOOM.powf(-dy) as f32, x, y);
                return glib::Propagation::Stop;
            }
            if !view.is_zoomed() {
                return glib::Propagation::Proceed;
            }
            let step = match controller.unit() {
                gdk::ScrollUnit::Surface => 1.0,
                _ => WHEEL_STEP,
            };
            view.pan(from, (-dx * step) as f32, (-dy * step) as f32);
            glib::Propagation::Stop
        });
        self.add_controller(scroll);

        let pinch = gtk::GestureZoom::new();
        pinch.connect_begin(|gesture, _| {
            if let Some(view) = gesture.widget().and_downcast::<PictureView>() {
                view.imp().pinch_from.set(Some(view.picture_rect()));
                view.imp().pinch.set(Pinch::Undecided);
            }
        });
        pinch.connect_scale_changed(|gesture, scale| {
            let Some(view) = gesture.widget().and_downcast::<PictureView>() else {
                return;
            };
            let imp = view.imp();
            let pinch = imp.pinch.get().scaled(scale);
            imp.pinch.set(pinch);
            if matches!(pinch, Pinch::Turn(_)) {
                return;
            }
            if let (Some(from), Some((x, y))) =
                (imp.pinch_from.get(), gesture.bounding_box_center())
            {
                view.zoom_around(from, scale as f32, x as f32, y as f32);
            }
        });
        // The same two fingers, turning.
        let turn = gtk::GestureRotate::new();
        turn.connect_angle_changed(|gesture, _, angle| {
            if let Some(view) = gesture.widget().and_downcast::<PictureView>() {
                view.fingers_turned(angle);
            }
        });
        self.add_controller(pinch.clone());
        self.add_controller(turn.clone());
        turn.group_with(&pinch);

        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(|gesture, x, y| {
            let Some(view) = gesture.widget().and_downcast::<PictureView>() else {
                return;
            };
            let imp = view.imp();
            if imp.drawing.get() {
                let (x, y) = (x as f32, y as f32);
                imp.drawn.set(Some((x, y, x, y)));
            } else if view.is_zoomed() {
                imp.pan_from.set(Some(view.picture_rect()));
            } else {
                gesture.set_state(gtk::EventSequenceState::Denied);
            }
        });
        drag.connect_drag_update(|gesture, dx, dy| {
            let Some(view) = gesture.widget().and_downcast::<PictureView>() else {
                return;
            };
            let imp = view.imp();
            if let Some((x0, y0, _, _)) = imp.drawn.get() {
                imp.drawn
                    .set(Some((x0, y0, x0 + dx as f32, y0 + dy as f32)));
                view.queue_draw();
            } else if let Some(from) = imp.pan_from.get() {
                view.pan(from, dx as f32, dy as f32);
            }
        });
        drag.connect_drag_end(|gesture, _, _| {
            if let Some(view) = gesture.widget().and_downcast::<PictureView>() {
                view.imp().pan_from.set(None);
                view.end_drawing();
            }
        });
        self.add_controller(drag);

        // Fitted and not drawing, a drag from the picture takes it out.
        let out = gtk::DragSource::new();
        out.set_actions(gdk::DragAction::COPY);
        out.connect_prepare(|source, x, y| {
            let view = source.widget().and_downcast::<PictureView>()?;
            let imp = view.imp();
            let on_picture = view
                .picture_rect()
                .contains_point(&graphene::Point::new(x as f32, y as f32));
            if imp.drawing.get() || view.is_zoomed() || !on_picture {
                return None;
            }
            let content = imp.drag_content.borrow();
            content.as_ref().and_then(|content| content())
        });
        out.connect_drag_begin(|source, drag| {
            if let Some(view) = source.widget().and_downcast::<PictureView>() {
                // Fitted: its screen copy if it has one, uploaded already.
                let fitted = view.imp().screen.borrow().clone();
                crate::share::drag_icon(drag, fitted.or_else(|| view.texture()));
            }
        });
        self.add_controller(out);
    }

    /// A box was drawn: hands it on, unless it was a slip.
    fn end_drawing(&self) {
        let imp = self.imp();
        let Some((x0, y0, x1, y1)) = imp.drawn.take() else {
            return;
        };
        self.queue_draw();
        if (x1 - x0).abs() < SMALLEST_BOX || (y1 - y0).abs() < SMALLEST_BOX {
            return;
        }
        let bounds = face_box(&self.picture_rect(), (x0, y0, x1, y1));
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        if let Some(callback) = imp.box_drawn.borrow().as_ref() {
            callback(bounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    /// Turns the desktop's animations on or off until dropped, then puts
    /// them back as they were.
    struct Animations {
        settings: gtk::Settings,
        were: bool,
    }

    impl Animations {
        fn set(on: bool) -> Self {
            let settings = gtk::Settings::default().expect("GTK's settings");
            let were = settings.is_gtk_enable_animations();
            settings.set_gtk_enable_animations(on);
            Self { settings, were }
        }
    }

    impl Drop for Animations {
        fn drop(&mut self) {
            self.settings.set_gtk_enable_animations(self.were);
        }
    }

    fn texture() -> gdk::Texture {
        gdk::MemoryTexture::new(
            2,
            1,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_static(&[0; 8]),
            8,
        )
        .upcast()
    }

    #[test]
    fn two_fingers_turn_or_zoom_whichever_they_do_first() {
        let turned = |pinch: Pinch, degrees: f64| pinch.turned(degrees.to_radians());
        let start = Pinch::Undecided;
        // A quarter turn at 30°, either way; less is a pinch's wobble.
        assert_eq!(turned(start, 29.0), start);
        assert_eq!(turned(start, -29.0), start);
        assert_eq!(turned(start, 30.5), Pinch::Turn(1));
        assert_eq!(turned(start, -30.5), Pinch::Turn(-1));
        // GTK counts a turn to the left from a whole turn down.
        assert_eq!(turned(start, 325.0), Pinch::Turn(-1));
        assert_eq!(turned(start, 331.0), start);
        // One more for each further 90°, and none back.
        let one = Pinch::Turn(1);
        assert_eq!(turned(one, 119.0), one);
        assert_eq!(turned(one, 121.0), Pinch::Turn(2));
        assert_eq!(turned(start, 121.0), Pinch::Turn(2));
        assert_eq!(turned(Pinch::Turn(2), 40.0), Pinch::Turn(2));
        assert_eq!(turned(one, 0.0), one);
        assert_eq!(turned(one, -40.0), one);
        assert_eq!(turned(Pinch::Turn(-1), -125.0), Pinch::Turn(-2));
        // Past half a turn the angle reads as the other way round: no more.
        assert_eq!(turned(Pinch::Turn(2), 215.0), Pinch::Turn(2));

        // Spread or closed by a quarter first, the fingers zoom for good.
        assert_eq!(start.scaled(1.2), start);
        assert_eq!(start.scaled(0.85), start);
        assert_eq!(start.scaled(1.25), Pinch::Zoom);
        assert_eq!(start.scaled(0.79), Pinch::Zoom);
        assert_eq!(turned(Pinch::Zoom, 90.0), Pinch::Zoom);
        // Turned first, they turn for good.
        assert_eq!(one.scaled(2.0), one);
    }

    #[gtk::test]
    fn without_animations_the_picture_changes_at_once() {
        let view = PictureView::default();
        let closed = Rc::new(Cell::new(false));
        let close = |view: &PictureView| {
            closed.set(false);
            let closed = Rc::clone(&closed);
            view.close_to(None, move || closed.set(true));
        };

        // Animated: a cross-fade leaves the picture it fades from, and the
        // first frame of a close is its start.
        let on = Animations::set(true);
        view.show(2.0, Some(texture()), None);
        view.cross_fade_to(2.0, Some(texture()), None);
        assert!(view.imp().outgoing.borrow().is_some());
        close(&view);
        view.advance(0);
        assert!(!closed.get());
        view.advance(i64::MAX / 2);
        assert!(closed.get());

        drop(on);

        // Without animations: no fade, and the first frame ends the close.
        let _off = Animations::set(false);
        view.show(2.0, Some(texture()), None);
        view.cross_fade_to(2.0, Some(texture()), None);
        assert!(view.imp().outgoing.borrow().is_none());
        close(&view);
        view.advance(0);
        assert!(closed.get());
        view.open_from(None);
        view.advance(0);
        assert!(view.imp().transition.borrow().is_none());
    }

    #[test]
    fn a_drawn_box_is_a_fraction_of_the_fitted_picture() {
        // A 2:1 picture in a square area: bands above and below.
        let picture = fitted(400.0, 400.0, 2.0);
        assert_eq!(
            (picture.x(), picture.y(), picture.width(), picture.height()),
            (0.0, 100.0, 400.0, 200.0)
        );
        // Drawn right to left, and past the picture's bottom edge.
        let drawn = face_box(&picture, (300.0, 150.0, 100.0, 390.0));
        assert_eq!(
            drawn,
            FaceBox {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.75
            }
        );
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_and_the_view_covered() {
        let fit = fitted(1000.0, 500.0, 2.0);
        // Twice as large around the centre stays centred.
        let zoomed = scaled_around(&fit, 2.0, 500.0, 250.0);
        assert_eq!(
            (zoomed.x(), zoomed.y(), zoomed.width()),
            (-500.0, -250.0, 2000.0)
        );
        // Around the top left corner: that corner stays put.
        let corner = scaled_around(&fit, 2.0, 0.0, 0.0);
        assert_eq!((corner.x(), corner.y()), (0.0, 0.0));
        // Moved too far, it comes back to the edge; narrower than the
        // view, it is centred.
        let moved = graphene::Rect::new(100.0, -900.0, 2000.0, 1000.0);
        let kept = kept_in_view(&moved, 1000.0, 500.0);
        assert_eq!((kept.x(), kept.y()), (0.0, -500.0));
        let narrow = graphene::Rect::new(-50.0, -100.0, 400.0, 1000.0);
        assert_eq!(kept_in_view(&narrow, 1000.0, 500.0).x(), 300.0);
    }

    #[test]
    fn at_fit_the_screen_copy_is_drawn_at_any_window_size_and_scale() {
        // A 12 MP picture on a 1920x1200 screen at 100 %, 150 % and 200 %.
        let aspect = 4000.0 / 3000.0;
        for scale in [1.0_f32, 1.5, 2.0] {
            let screen = (
                (1920.0 * scale).ceil() as u32,
                (1200.0 * scale).ceil() as u32,
            );
            let (copy_width, _) =
                crate::screen_copy::shrunk_size(4000, 3000, screen).expect("a smaller copy");
            // Windows up to the whole screen, in pixels of the view.
            for (width, height) in [(800.0, 600.0), (1400.0, 900.0), (1920.0, 1200.0)] {
                let shown = fitted(width, height, aspect).width() * scale;
                assert!(copy_suffices(copy_width as i32, shown), "{scale} {width}");
            }
            // One device pixel wider than the copy: the full picture.
            assert!(!copy_suffices(copy_width as i32, copy_width as f32 + 1.0));
        }
    }

    /// Runs the main loop for `duration`.
    fn run_for(duration: Duration) {
        let until = std::time::Instant::now() + duration;
        let context = glib::MainContext::default();
        while std::time::Instant::now() < until {
            context.iteration(false);
        }
    }

    /// The pixels `texture` holds, without copying them.
    fn bytes_of(texture: &gdk::Texture) -> glib::Bytes {
        let mut downloader = gdk::TextureDownloader::new(texture);
        downloader.set_format(texture.format());
        downloader.download_bytes().0
    }

    #[gtk::test]
    fn zoomed_past_its_screen_copy_the_full_picture_is_drawn() {
        let view = PictureView::default();
        let window = gtk::Window::new();
        window.set_child(Some(&view));
        window.set_default_size(400, 400);
        window.present();
        let full: gdk::Texture = gdk::MemoryTexture::new(
            1600,
            800,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(vec![128u8; 1600 * 800 * 3]),
            1600 * 3,
        )
        .upcast();
        let screen = crate::screen_copy::screen_copy(&full, (800, 600));
        assert_eq!(screen.as_ref().map(gdk::Texture::width), Some(800));
        view.show(2.0, Some(full.clone()), screen.clone());
        run_for(Duration::from_millis(100));
        let scale = view.device_scale();

        // Fitted: the copy, and no upload of the full picture.
        let fit = view.picture_rect();
        assert_eq!(view.texture_for(&fit), screen);
        assert!(view.imp().full.borrow().is_none());
        // Up to the copy's own size, still the copy; past it, the full
        // picture, at the same place.
        let at_copy = scaled_around(&fit, 800.0 / scale / fit.width(), 200.0, 200.0);
        assert_eq!(view.texture_for(&at_copy), screen);
        let past = scaled_around(&fit, 801.0 / scale / fit.width(), 200.0, 200.0);
        let drawn = view.texture_for(&past).expect("a texture");
        assert_eq!((drawn.width(), drawn.height()), (1600, 800));
        // Over the same pixels, not a copy of them, and kept while shown.
        assert_eq!(bytes_of(&drawn).as_ptr(), bytes_of(&full).as_ptr());
        assert_eq!(view.texture_for(&past), Some(drawn));

        // 100 %: one pixel of the full picture per device pixel.
        view.toggle_actual_size(200.0, 200.0);
        let actual = view.picture_rect();
        assert!((actual.width() * scale - 1600.0).abs() < 0.01);
        let drawn = view.texture_for(&actual).expect("a texture");
        assert_eq!(drawn.width(), 1600);

        // A cross-fade leaves fitted, from the copy; the next item lets
        // the full picture's upload go.
        view.cross_fade_to(2.0, Some(texture()), None);
        let outgoing = view
            .imp()
            .outgoing
            .borrow()
            .as_ref()
            .map(|out| out.texture.clone());
        assert_eq!(outgoing, screen);
        assert!(view.imp().full.borrow().is_none());
        window.close();
        run_for(Duration::from_millis(50));
    }

    #[test]
    fn transitions_ease_out() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!(ease(0.5) > 0.5);
    }
}
