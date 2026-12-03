// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Frosted glass: surfaces that float over the content and show it through
//! themselves blurred and slightly more saturated, under a faint veil of
//! the theme's background that their CSS draws.
//!
//! GTK's CSS has no backdrop filter, so the blur is drawn with GSK nodes,
//! on the GPU. Two widgets do it, for the two places glass lives:
//!
//! - [`GlassFrame`] holds the window's content and the panes floating over
//!   it: the header and the scrubber's date bubble. Each frame, it records
//!   the content's render node once, draws it, then draws it again under
//!   each frosted pane: cut to the pane plus the blur's reach, blurred,
//!   then clipped to the pane. Only that area is blurred, and the content
//!   is not redrawn for it: the second use is the same node. A pane follows the
//!   content within the frame it is drawn in, so a scroll shows under the
//!   header at once.
//! - [`BackdropBlur`] is for a popover, which lives on a surface of its
//!   own and cannot be drawn by the frame. It takes the content from a
//!   [`gtk::WidgetPaintable`], which follows the content one frame late;
//!   a popover is shown over still content, so that does not show.

use std::cell::{OnceCell, RefCell};

use gtk::{glib, graphene, gsk, prelude::*, subclass::prelude::*};

/// Blur radius, in logical pixels. GSK's radius is twice the Gaussian's
/// standard deviation, so this is CSS's `blur(16px)`.
const BLUR_RADIUS: f64 = 32.0;

/// How much the blurred content's colours are boosted, as CSS's
/// `saturate()`: frosted glass reads better with livelier colours behind.
const SATURATION: f32 = 1.5;

/// The colour matrix that scales saturation by `amount` while keeping
/// luminance (Rec. 709 weights), in GSK's layout: row `i` holds what input
/// channel `i` adds to each output channel.
pub(crate) fn saturation_matrix(amount: f32) -> [f32; 16] {
    let (red, green, blue) = (0.2126, 0.7152, 0.0722);
    let rest = 1.0 - amount;
    [
        amount + rest * red,
        rest * red,
        rest * red,
        0.0,
        rest * green,
        amount + rest * green,
        rest * green,
        0.0,
        rest * blue,
        rest * blue,
        amount + rest * blue,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// How far the blur reaches: three standard deviations, past which the
/// Gaussian's weight is negligible.
const BLUR_REACH: f32 = 1.5 * BLUR_RADIUS as f32;

/// Draw `backdrop` frosted, clipped to `clip`. Only the backdrop within
/// the blur's reach of `clip` is drawn into the blur: the renderer blurs
/// an offscreen copy of whatever the blur holds, and the whole content
/// of a large window would cost a full-window copy and blur per pane.
fn append_frosted(snapshot: &gtk::Snapshot, clip: &gsk::RoundedRect, backdrop: impl FnOnce()) {
    let reach = clip.bounds().inset_r(-BLUR_REACH, -BLUR_REACH);
    snapshot.push_rounded_clip(clip);
    snapshot.push_color_matrix(
        &graphene::Matrix::from_float(saturation_matrix(SATURATION)),
        &graphene::Vec4::zero(),
    );
    snapshot.push_blur(BLUR_RADIUS);
    snapshot.push_clip(&reach);
    backdrop();
    snapshot.pop();
    snapshot.pop();
    snapshot.pop();
    snapshot.pop();
}

/// Whether a pane of a [`GlassFrame`] is frosted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    /// Drawn as is over the content.
    Clear,
    /// The content shows through it blurred, within its bounds rounded by
    /// `corner_radius`, which must match the radius its CSS draws with.
    Frosted { corner_radius: f32 },
}

mod frame_imp {
    use super::*;

    #[derive(Default)]
    pub struct GlassFrame {
        pub(super) content: RefCell<Option<gtk::Widget>>,
        /// The panes, bottom to top.
        pub(super) panes: RefCell<Vec<(gtk::Widget, Pane)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GlassFrame {
        const NAME: &'static str = "GlisterGlassFrame";
        type Type = super::GlassFrame;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            // Each child gets the whole frame, then places itself in it
            // by its alignment and margins, as in a `gtk::Overlay`.
            klass.set_layout_manager_type::<gtk::BinLayout>();
            klass.set_css_name("glassframe");
        }
    }

    impl ObjectImpl for GlassFrame {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for GlassFrame {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let frame = self.obj();
            let content_node = self.content.borrow().as_ref().and_then(|content| {
                let content_snapshot = gtk::Snapshot::new();
                frame.snapshot_child(content, &content_snapshot);
                content_snapshot.to_node()
            });
            if let Some(node) = &content_node {
                snapshot.append_node(node);
            }
            for (pane, kind) in self.panes.borrow().iter() {
                if let (Pane::Frosted { corner_radius }, Some(node)) = (kind, &content_node)
                    && pane.is_drawable()
                    && let Some(bounds) = pane.compute_bounds(&*frame)
                {
                    let clip = gsk::RoundedRect::from_rect(bounds, *corner_radius);
                    append_frosted(snapshot, &clip, || snapshot.append_node(node));
                }
                frame.snapshot_child(pane, snapshot);
            }
        }
    }
}

glib::wrapper! {
    /// The window's content with panes floating over it, some frosted.
    pub struct GlassFrame(ObjectSubclass<frame_imp::GlassFrame>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl GlassFrame {
    /// A frame showing `content` across its whole area.
    pub fn new(content: &impl IsA<gtk::Widget>) -> Self {
        let frame: Self = glib::Object::new();
        content.set_parent(&frame);
        frame.imp().content.replace(Some(content.clone().upcast()));
        frame
    }

    /// Float `pane` over the content and the panes added before it. It is
    /// placed by its alignment and margins.
    pub fn add_pane(&self, pane: &impl IsA<gtk::Widget>, kind: Pane) {
        pane.set_parent(self);
        self.imp()
            .panes
            .borrow_mut()
            .push((pane.clone().upcast(), kind));
    }
}

mod backdrop_imp {
    use super::*;

    #[derive(Default)]
    pub struct BackdropBlur {
        /// A copy of the content behind, following it while this widget
        /// is mapped.
        pub(super) backdrop: OnceCell<gtk::WidgetPaintable>,
        pub(super) content: glib::WeakRef<gtk::Widget>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BackdropBlur {
        const NAME: &'static str = "GlisterBackdropBlur";
        type Type = super::BackdropBlur;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk::BinLayout>();
        }
    }

    impl ObjectImpl for BackdropBlur {
        fn constructed(&self) {
            self.parent_constructed();
            let backdrop = gtk::WidgetPaintable::new(None::<&gtk::Widget>);
            let widget = self.obj().downgrade();
            backdrop.connect_invalidate_contents(move |_| {
                if let Some(widget) = widget.upgrade() {
                    widget.queue_draw();
                }
            });
            let _ = self.backdrop.set(backdrop);
        }

        fn dispose(&self) {
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(None::<&gtk::Widget>);
            }
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for BackdropBlur {
        // The copy costs a render-node reference per frame of the
        // content, so it follows the content only while shown.
        fn map(&self) {
            self.parent_map();
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(self.content.upgrade().as_ref());
            }
        }

        fn unmap(&self) {
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(None::<&gtk::Widget>);
            }
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            if let Some(backdrop) = self.backdrop.get()
                && let Some(content) = backdrop.widget()
                && let Some(origin) = widget.compute_point(&content, &graphene::Point::zero())
            {
                let bounds =
                    graphene::Rect::new(0.0, 0.0, widget.width() as f32, widget.height() as f32);
                append_frosted(snapshot, &gsk::RoundedRect::from_rect(bounds, 0.0), || {
                    snapshot.translate(&graphene::Point::new(-origin.x(), -origin.y()));
                    backdrop.snapshot(
                        snapshot,
                        f64::from(content.width()),
                        f64::from(content.height()),
                    );
                });
            }
            self.parent_snapshot(snapshot);
        }
    }
}

glib::wrapper! {
    /// A child drawn over the content behind it, frosted. Meant for a
    /// popover, whose own surface a [`GlassFrame`] cannot draw on; the
    /// popover's rounded contents clip it.
    pub struct BackdropBlur(ObjectSubclass<backdrop_imp::BackdropBlur>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl BackdropBlur {
    pub fn new(child: &impl IsA<gtk::Widget>) -> Self {
        let blur: Self = glib::Object::new();
        child.set_parent(&blur);
        blur
    }

    /// Show `content` through this widget, from its next map on.
    pub fn set_content(&self, content: &impl IsA<gtk::Widget>) {
        self.imp().content.set(Some(content.upcast_ref()));
        if self.is_mapped()
            && let Some(backdrop) = self.imp().backdrop.get()
        {
            backdrop.set_widget(Some(content));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::saturation_matrix;

    /// `color` through a GSK colour matrix.
    fn apply(matrix: &[f32; 16], color: [f32; 4]) -> [f32; 4] {
        let mut out = [0.0; 4];
        for (input, value) in color.iter().enumerate() {
            for (output, slot) in out.iter_mut().enumerate() {
                *slot += value * matrix[input * 4 + output];
            }
        }
        out
    }

    #[test]
    fn saturation_keeps_greys_and_alpha_and_boosts_colours() {
        let matrix = saturation_matrix(1.5);
        let grey = apply(&matrix, [0.4, 0.4, 0.4, 0.7]);
        for channel in grey {
            assert!((channel - 0.4).abs() < 1e-5 || (channel - 0.7).abs() < 1e-5);
        }
        assert!((grey[3] - 0.7).abs() < 1e-6);
        let tinted = apply(&matrix, [0.6, 0.4, 0.4, 1.0]);
        assert!(tinted[0] > 0.6 && tinted[1] < 0.4);
        assert_eq!(saturation_matrix(1.0), {
            let mut identity = [0.0; 16];
            for i in 0..4 {
                identity[i * 5] = 1.0;
            }
            identity
        });
    }
}
