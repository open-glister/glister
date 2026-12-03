// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The year scrubber on the timeline's right edge: the years at the
//! heights where they start, a drag along it to travel through the
//! library, and a frosted bubble with the month in view while the
//! timeline scrolls.
//!
//! The scrubber's height stands for the whole scroll range, so a year
//! sits as far down as its first month is down the timeline. Crowded
//! labels are thinned from the top, newest first.

use std::{
    cell::{Cell, OnceCell, RefCell},
    time::Duration,
};

use gtk::{glib, graphene, pango, prelude::*, subclass::prelude::*};

use crate::{
    format,
    layout::{fraction_for_offset, offset_for_fraction, spaced_labels},
    timeline_view::TimelineView,
};

/// The scrubber's width.
pub const SCRUBBER_WIDTH: i32 = 52;

/// Space between the track's ends and the scrubber's.
const TRACK_TOP_GAP: f32 = 14.0;
const TRACK_BOTTOM_GAP: f32 = 14.0;

/// Space between two year labels, beyond their height.
const LABEL_SPACING: f32 = 6.0;

/// Space right of the labels.
const LABEL_RIGHT_PADDING: f32 = 10.0;

/// Space between the bubble and the scrubber.
const BUBBLE_GAP: i32 = 4;

/// How long the bubble stays after the timeline stops moving.
const BUBBLE_LINGER: Duration = Duration::from_millis(900);

/// The share of the text colour the year labels are drawn in.
const LABEL_ALPHA: f32 = 0.62;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct YearScrubber {
        pub(super) view: glib::WeakRef<TimelineView>,
        pub(super) adjustment: RefCell<Option<gtk::Adjustment>>,
        /// Each year's scroll offset and label.
        pub(super) marks: RefCell<Vec<(f32, pango::Layout)>>,
        pub(super) bubble: OnceCell<gtk::Label>,
        pub(super) top_inset: Cell<f32>,
        pub(super) dragging: Cell<bool>,
        pub(super) drag_start: Cell<f32>,
        pub(super) linger: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for YearScrubber {
        const NAME: &'static str = "GlisterYearScrubber";
        type Type = super::YearScrubber;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("scrubber");
        }
    }

    impl ObjectImpl for YearScrubber {
        fn constructed(&self) {
            self.parent_constructed();
            let scrubber = self.obj();
            scrubber.set_size_request(SCRUBBER_WIDTH, -1);
            scrubber.set_cursor_from_name(Some("pointer"));

            let drag = gtk::GestureDrag::new();
            let weak = scrubber.downgrade();
            drag.connect_drag_begin(move |_, _, y| {
                if let Some(scrubber) = weak.upgrade() {
                    scrubber.imp().dragging.set(true);
                    scrubber.imp().drag_start.set(y as f32);
                    scrubber.scroll_to(y as f32);
                }
            });
            let weak = scrubber.downgrade();
            drag.connect_drag_update(move |_, _, dy| {
                if let Some(scrubber) = weak.upgrade() {
                    let y = scrubber.imp().drag_start.get() + dy as f32;
                    scrubber.scroll_to(y);
                }
            });
            let weak = scrubber.downgrade();
            drag.connect_drag_end(move |_, _, _| {
                if let Some(scrubber) = weak.upgrade() {
                    scrubber.imp().dragging.set(false);
                    scrubber.linger_bubble();
                }
            });
            scrubber.add_controller(drag);
        }

        fn dispose(&self) {
            if let Some(timer) = self.linger.take() {
                timer.remove();
            }
        }
    }

    impl WidgetImpl for YearScrubber {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let scrubber = self.obj();
            let Some(max_offset) = scrubber.max_offset() else {
                return;
            };
            let (track_top, track_length) = scrubber.track();
            let marks = self.marks.borrow();
            let positions: Vec<f32> = marks
                .iter()
                .map(|(offset, _)| {
                    track_top + fraction_for_offset(*offset, max_offset) * track_length
                })
                .collect();
            let label_height = marks
                .first()
                .map_or(0.0, |(_, layout)| layout.pixel_size().1 as f32);
            let mut color = scrubber.color();
            color.set_alpha(color.alpha() * LABEL_ALPHA);
            let width = scrubber.width() as f32;
            for index in spaced_labels(&positions, label_height + LABEL_SPACING) {
                let layout = &marks[index].1;
                let (label_width, _) = layout.pixel_size();
                let y = (positions[index] - label_height / 2.0)
                    .clamp(track_top - label_height / 2.0, track_top + track_length);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(
                    width - LABEL_RIGHT_PADDING - label_width as f32,
                    y,
                ));
                snapshot.append_layout(layout, &color);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct YearScrubber(ObjectSubclass<imp::YearScrubber>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl YearScrubber {
    /// A scrubber for `view`, scrolled by `adjustment`, whose top
    /// `top_inset` pixels lie under the frosted header. `bubble` shows the
    /// month in view; it must float over the timeline at the window's
    /// right edge, as the scrubber does.
    pub fn new(
        view: &TimelineView,
        adjustment: &gtk::Adjustment,
        bubble: &gtk::Label,
        top_inset: f32,
    ) -> Self {
        let scrubber: Self = glib::Object::new();
        let imp = scrubber.imp();
        imp.view.set(Some(view));
        imp.adjustment.replace(Some(adjustment.clone()));
        imp.top_inset.set(top_inset);
        bubble.set_halign(gtk::Align::End);
        bubble.set_valign(gtk::Align::Start);
        bubble.set_margin_end(SCRUBBER_WIDTH + BUBBLE_GAP);
        bubble.set_visible(false);
        let _ = imp.bubble.set(bubble.clone());

        let weak = scrubber.downgrade();
        view.connect_layout_changed(move |view| {
            if let Some(scrubber) = weak.upgrade() {
                scrubber.set_marks(view);
            }
        });
        let weak = scrubber.downgrade();
        adjustment.connect_value_changed(move |_| {
            if let Some(scrubber) = weak.upgrade() {
                scrubber.show_bubble();
                scrubber.linger_bubble();
            }
        });
        let weak = scrubber.downgrade();
        adjustment.connect_changed(move |_| {
            if let Some(scrubber) = weak.upgrade() {
                scrubber.queue_draw();
            }
        });
        scrubber
    }

    fn set_marks(&self, view: &TimelineView) {
        let marks = view
            .year_marks()
            .into_iter()
            .map(|mark| {
                (
                    mark.offset,
                    self.create_pango_layout(Some(&mark.year.to_string())),
                )
            })
            .collect();
        self.imp().marks.replace(marks);
        self.queue_draw();
    }

    /// How far the timeline scrolls, once it has a height.
    fn max_offset(&self) -> Option<f32> {
        let adjustment = self.imp().adjustment.borrow().clone()?;
        let max = adjustment.upper() - adjustment.page_size();
        (max > 0.0).then_some(max as f32)
    }

    /// Where the track starts, and its length.
    fn track(&self) -> (f32, f32) {
        let top = self.imp().top_inset.get() + TRACK_TOP_GAP;
        let length = (self.height() as f32 - top - TRACK_BOTTOM_GAP).max(1.0);
        (top, length)
    }

    /// Scroll the timeline to the point of the track at height `y`.
    fn scroll_to(&self, y: f32) {
        let (Some(adjustment), Some(max_offset)) =
            (self.imp().adjustment.borrow().clone(), self.max_offset())
        else {
            return;
        };
        let (top, length) = self.track();
        let offset = offset_for_fraction((y - top) / length, max_offset);
        adjustment.set_value(f64::from(offset));
        self.show_bubble();
    }

    /// Show the month in view next to its point of the track.
    fn show_bubble(&self) {
        let imp = self.imp();
        let (Some(bubble), Some(view), Some(adjustment), Some(max_offset)) = (
            imp.bubble.get(),
            imp.view.upgrade(),
            imp.adjustment.borrow().clone(),
            self.max_offset(),
        ) else {
            return;
        };
        let offset = adjustment.value() as f32;
        let Some((year, month)) = view.month_at(offset) else {
            return;
        };
        bubble.set_label(&format::month_short(year, month));
        bubble.set_visible(true);
        let (top, length) = self.track();
        let y = top + fraction_for_offset(offset, max_offset) * length;
        let Some(parent) = bubble.parent() else {
            return;
        };
        let Some(point) = self.compute_point(&parent, &graphene::Point::new(0.0, y)) else {
            return;
        };
        // The measured height includes the margin this sets: leave it out.
        let (_, natural) = bubble.preferred_size();
        let height = natural.height() - bubble.margin_top() - bubble.margin_bottom();
        bubble.set_margin_top((point.y() - height as f32 / 2.0).max(0.0) as i32);
    }

    /// Hide the bubble once the timeline has been still for a moment.
    fn linger_bubble(&self) {
        let imp = self.imp();
        if let Some(timer) = imp.linger.take() {
            timer.remove();
        }
        let weak = self.downgrade();
        let timer = glib::timeout_add_local_once(BUBBLE_LINGER, move || {
            let Some(scrubber) = weak.upgrade() else {
                return;
            };
            let imp = scrubber.imp();
            imp.linger.take();
            if imp.dragging.get() {
                return;
            }
            if let Some(bubble) = imp.bubble.get() {
                bubble.set_visible(false);
            }
        });
        imp.linger.replace(Some(timer));
    }
}
