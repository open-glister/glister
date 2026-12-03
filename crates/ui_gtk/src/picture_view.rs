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
//! - While drawing ([`PictureView::set_drawing`]), a drag draws a box over
//!   the picture instead, handed to [`PictureView::connect_box_drawn`].
//! - It opens by growing from where the item's thumbnail was, the backdrop
//!   fading in, and closes by shrinking back to it.
//!
//! The texture is drawn by the GPU, with mipmaps when it is shown smaller
//! than it is, so a full-resolution picture stays smooth when fitted.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

use crate::people_source::FaceBox;

/// Called with each box drawn.
type BoxDrawn = Box<dyn Fn(FaceBox)>;

/// The backdrop: near black, as in the mockup, in both themes, so the
/// picture's colours read the same.
const BACKDROP: gdk::RGBA = gdk::RGBA::new(0.043, 0.043, 0.047, 1.0);

/// How long the picture takes to grow from its thumbnail, and to shrink
/// back to it.
const OPEN_DURATION: Duration = Duration::from_millis(200);
const CLOSE_DURATION: Duration = Duration::from_millis(160);

/// How far zooming goes past 100 %.
const MAX_ZOOM: f32 = 4.0;

/// How much one wheel notch zooms.
const WHEEL_ZOOM: f64 = 1.25;

/// How far one wheel notch moves a zoomed picture, in pixels.
const WHEEL_STEP: f64 = 64.0;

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

/// Ease out, cubic.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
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
        pub(super) pointer: Cell<(f32, f32)>,
        pub(super) box_drawn: RefCell<Option<BoxDrawn>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PictureView {
        const NAME: &'static str = "GlisterPictureView";
        type Type = super::PictureView;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("pictureview");
        }
    }

    impl ObjectImpl for PictureView {
        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.set_overflow(gtk::Overflow::Hidden);
            view.set_focusable(true);
            self.progress.set(1.0);
            view.add_gestures();
        }

        fn dispose(&self) {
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
            if let Some(texture) = self.texture.borrow().as_ref() {
                let device_width = rect.width() * view.scale_factor() as f32;
                // Mipmaps when shown smaller: no shimmer from a picture
                // several times the screen's size.
                let filter = if device_width < texture.width() as f32 {
                    gsk::ScalingFilter::Trilinear
                } else {
                    gsk::ScalingFilter::Linear
                };
                snapshot.append_scaled_texture(texture, filter, &rect);
            }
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
    /// meanwhile if any.
    pub fn show(&self, aspect: f32, texture: Option<gdk::Texture>) {
        let imp = self.imp();
        imp.aspect.set(aspect.max(0.01));
        imp.zoomed.set(None);
        imp.texture.replace(texture);
        self.set_marks(Vec::new());
        self.queue_allocate();
        self.queue_draw();
    }

    /// Shows the same item sharper: as large as before.
    pub fn sharpen(&self, texture: gdk::Texture) {
        self.imp().texture.replace(Some(texture));
        self.queue_draw();
    }

    /// The texture shown.
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    /// Where the picture is, fitted or zoomed, out of any transition.
    pub fn picture_rect(&self) -> graphene::Rect {
        let imp = self.imp();
        imp.zoomed.get().unwrap_or_else(|| {
            fitted(
                self.width().max(1) as f32,
                self.height().max(1) as f32,
                imp.aspect.get().max(0.01),
            )
        })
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

    fn start_transition(&self, transition: Transition) {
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
        let progress =
            ((now - started) as f32 / transition.duration.as_micros() as f32).clamp(0.0, 1.0);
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

    /// The picture's width at 100 %, in pixels of the view.
    fn actual_width(&self) -> f32 {
        let width = self
            .imp()
            .texture
            .borrow()
            .as_ref()
            .map_or(0, gdk::Texture::width);
        width as f32 / self.scale_factor().max(1) as f32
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
            }
        });
        pinch.connect_scale_changed(|gesture, scale| {
            let Some(view) = gesture.widget().and_downcast::<PictureView>() else {
                return;
            };
            if let (Some(from), Some((x, y))) =
                (view.imp().pinch_from.get(), gesture.bounding_box_center())
            {
                view.zoom_around(from, scale as f32, x as f32, y as f32);
            }
        });
        self.add_controller(pinch);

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
    use super::*;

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
    fn transitions_ease_out() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!(ease(0.5) > 0.5);
    }
}
