// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The strip a video is trimmed on: small frames of it from end to end,
//! side by side with no gap, under two handles. What the trim cuts is
//! dimmed and what it keeps stays framed.
//!
//! The strip only shows and reports: the frames come from the library as
//! they are decoded ([`TrimStrip::set_frame`]), and a handle dragged is
//! told to whoever holds the trim ([`TrimStrip::connect_moved`]), which
//! sets what is kept ([`TrimStrip::set_kept`]).

use std::cell::{Cell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

/// How many frames the strip shows.
pub const FRAMES: u32 = 12;

/// The strip's height.
const HEIGHT: i32 = 44;

/// The width of a handle.
const HANDLE: f32 = 8.0;

/// The thickness of the frame's top and bottom.
const EDGE: f32 = 2.0;

const RADIUS: f32 = 6.0;

/// How dark what is cut gets.
const DIMMED: f32 = 0.62;

/// One end of what a trim keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Start,
    End,
}

/// What hears a handle dragged: the end, and where along the video it
/// now is (0 to 1).
type Moved = Box<dyn Fn(End, f64)>;

mod imp {
    use super::*;

    pub struct TrimStrip {
        pub(super) frames: RefCell<Vec<Option<gdk::Texture>>>,
        /// What is kept, along the video (0 to 1).
        pub(super) kept: Cell<(f64, f64)>,
        /// The handle being dragged, where the pointer took it (in
        /// pixels) and where the handle then was (along the video).
        pub(super) dragged: Cell<Option<(End, f64, f64)>>,
        pub(super) moved: RefCell<Option<Moved>>,
    }

    impl Default for TrimStrip {
        fn default() -> Self {
            Self {
                frames: RefCell::new(vec![None; FRAMES as usize]),
                kept: Cell::new((0.0, 1.0)),
                dragged: Cell::default(),
                moved: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TrimStrip {
        const NAME: &'static str = "GlisterTrimStrip";
        type Type = super::TrimStrip;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("trimstrip");
        }
    }

    impl ObjectImpl for TrimStrip {
        fn constructed(&self) {
            self.parent_constructed();
            let strip = self.obj();
            strip.set_size_request(-1, HEIGHT);
            strip.set_hexpand(true);
            strip.set_cursor_from_name(Some("ew-resize"));
            strip.set_tooltip_text(Some("Drag an end to trim the video"));

            let drag = gtk::GestureDrag::new();
            let weak = strip.downgrade();
            drag.connect_drag_begin(move |_, x, _| {
                if let Some(strip) = weak.upgrade() {
                    // The handle moves by as much as the pointer does: a
                    // press alone changes nothing.
                    let end = strip.nearest(strip.along(x));
                    let (start, finish) = strip.imp().kept.get();
                    let from = match end {
                        End::Start => start,
                        End::End => finish,
                    };
                    strip.imp().dragged.set(Some((end, x, from)));
                }
            });
            let weak = strip.downgrade();
            drag.connect_drag_update(move |_, dx, _| {
                if let Some(strip) = weak.upgrade()
                    && let Some((end, _, from)) = strip.imp().dragged.get()
                {
                    let moved = dx / f64::from(strip.width().max(1));
                    strip.drag(end, (from + moved).clamp(0.0, 1.0));
                }
            });
            let weak = strip.downgrade();
            drag.connect_drag_end(move |_, _, _| {
                if let Some(strip) = weak.upgrade() {
                    strip.imp().dragged.set(None);
                }
            });
            strip.add_controller(drag);
        }
    }

    impl WidgetImpl for TrimStrip {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let strip = self.obj();
            let (width, height) = (strip.width() as f32, strip.height() as f32);
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            let whole = graphene::Rect::new(0.0, 0.0, width, height);
            let color = strip.color();
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(whole, RADIUS));
            // Until its frame comes, a stretch shows the strip's ground.
            let mut ground = color;
            ground.set_alpha(0.12);
            snapshot.append_color(&ground, &whole);
            let cell = width / FRAMES as f32;
            for (index, frame) in self.frames.borrow().iter().enumerate() {
                let Some(frame) = frame else {
                    continue;
                };
                let bounds = graphene::Rect::new(index as f32 * cell, 0.0, cell, height);
                snapshot.push_clip(&bounds);
                snapshot.append_texture(frame, &covering(frame, &bounds));
                snapshot.pop();
            }
            let (start, end) = self.kept.get();
            let (left, right) = (start as f32 * width, end as f32 * width);
            let dim = gdk::RGBA::new(0.0, 0.0, 0.0, DIMMED);
            snapshot.append_color(&dim, &graphene::Rect::new(0.0, 0.0, left, height));
            snapshot.append_color(
                &dim,
                &graphene::Rect::new(right, 0.0, width - right, height),
            );
            snapshot.pop();
            // The frame around what is kept: its sides are the handles,
            // inside what is kept where there is room for them.
            let framed = graphene::Rect::new(left, 0.0, (right - left).max(2.0 * HANDLE), height);
            let framed = if framed.x() + framed.width() > width {
                graphene::Rect::new(width - framed.width(), 0.0, framed.width(), height)
            } else {
                framed
            };
            snapshot.append_border(
                &gsk::RoundedRect::from_rect(framed, RADIUS),
                &[EDGE, HANDLE, EDGE, HANDLE],
                &[color; 4],
            );
        }
    }
}

/// Where `frame` goes to cover `bounds`, centred, at its own proportions.
fn covering(frame: &gdk::Texture, bounds: &graphene::Rect) -> graphene::Rect {
    let (frame_width, frame_height) = (frame.width() as f32, frame.height() as f32);
    let scale = (bounds.width() / frame_width).max(bounds.height() / frame_height);
    let (width, height) = (frame_width * scale, frame_height * scale);
    graphene::Rect::new(
        bounds.x() + (bounds.width() - width) / 2.0,
        bounds.y() + (bounds.height() - height) / 2.0,
        width,
        height,
    )
}

glib::wrapper! {
    pub struct TrimStrip(ObjectSubclass<imp::TrimStrip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for TrimStrip {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl TrimStrip {
    /// Shows no frame, as before a video's first one comes.
    pub fn clear(&self) {
        self.imp().frames.borrow_mut().fill(None);
        self.queue_draw();
    }

    /// Shows `frame` on the stretch `index` and on those after it, until
    /// theirs come: a stretch left out repeats the one before it.
    pub fn set_frame(&self, index: u32, frame: &gdk::Texture) {
        if let Some(stretches) = self.imp().frames.borrow_mut().get_mut(index as usize..) {
            stretches.fill(Some(frame.clone()));
        }
        self.queue_draw();
    }

    /// Whether the stretch `index` shows a frame.
    #[cfg(test)]
    pub fn has_frame(&self, index: u32) -> bool {
        self.imp()
            .frames
            .borrow()
            .get(index as usize)
            .is_some_and(Option::is_some)
    }

    /// Shows what is kept, from `start` to `end` along the video (0 to 1).
    pub fn set_kept(&self, start: f64, end: f64) {
        self.imp().kept.set((start, end));
        self.queue_draw();
    }

    /// Sets what hears a handle dragged.
    pub fn connect_moved(&self, moved: impl Fn(End, f64) + 'static) {
        self.imp().moved.replace(Some(Box::new(moved)));
    }

    /// Tells that `end` was dragged to `at` along the video.
    pub fn drag(&self, end: End, at: f64) {
        if let Some(moved) = self.imp().moved.borrow().as_ref() {
            moved(end, at);
        }
    }

    /// Where `x`, in the strip, is along the video.
    fn along(&self, x: f64) -> f64 {
        (x / f64::from(self.width().max(1))).clamp(0.0, 1.0)
    }

    /// The end a press at `at` along the video takes.
    fn nearest(&self, at: f64) -> End {
        // Outside what is kept, the end on that side: the nearer one
        // would be the wrong one where the two meet.
        let (start, end) = self.imp().kept.get();
        if at >= end {
            End::End
        } else if at <= start || at - start <= end - at {
            End::Start
        } else {
            End::End
        }
    }
}
