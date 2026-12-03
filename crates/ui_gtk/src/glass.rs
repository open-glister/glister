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
//! - [`GlassPopover`] is a popover, which lives on a surface of its own
//!   and cannot be drawn by the frame. It takes the content from a
//!   [`gtk::WidgetPaintable`], which follows the content one frame late;
//!   a popover is shown over still content, so that does not show. It
//!   draws its whole glass itself, card and arrow as one shape.

use std::cell::{Cell, OnceCell, RefCell};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};

/// Blur radius, in logical pixels. GSK's radius is twice the Gaussian's
/// standard deviation, so this is CSS's `blur(16px)`.
pub(crate) const BLUR_RADIUS: f64 = 32.0;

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
pub(crate) const BLUR_REACH: f32 = 1.5 * BLUR_RADIUS as f32;

/// One copy of the backdrop for the blur: the part of the area it fills,
/// and the mirror that maps the backdrop there, per axis as
/// `x' = scale * x + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mirror {
    pub region: graphene::Rect,
    pub scale: (f32, f32),
    pub offset: (f32, f32),
}

/// The copies of a backdrop covering `extent` that fill `area`: the
/// backdrop itself, and past each edge of `extent` that `area` crosses,
/// the backdrop mirrored across that edge, up to the blur's reach.
///
/// A blur averages each point with its neighbours; past the backdrop's
/// edges there is nothing, so frost next to a window edge would fade
/// towards clear. Mirrored, the edge continues the picture that ends
/// there, and the frost is even up to it.
pub(crate) fn mirrors(extent: &graphene::Rect, area: &graphene::Rect) -> Vec<Mirror> {
    // Per axis: (scale, offset, start, end) of the span before the
    // backdrop, the backdrop, and the span after it.
    let spans = |start: f32, end: f32| {
        [
            (-1.0, 2.0 * start, start - BLUR_REACH, start),
            (1.0, 0.0, start, end),
            (-1.0, 2.0 * end, end, end + BLUR_REACH),
        ]
    };
    let mut copies = Vec::new();
    for (scale_x, offset_x, left, right) in spans(extent.x(), extent.x() + extent.width()) {
        for (scale_y, offset_y, top, bottom) in spans(extent.y(), extent.y() + extent.height()) {
            let span = graphene::Rect::new(left, top, right - left, bottom - top);
            if let Some(region) = span.intersection(area)
                && region.width() > 0.0
                && region.height() > 0.0
            {
                copies.push(Mirror {
                    region,
                    scale: (scale_x, scale_y),
                    offset: (offset_x, offset_y),
                });
            }
        }
    }
    copies
}

/// Draw `backdrop`, which covers `extent`, frosted over `area`, for the
/// caller to clip to the shape of its glass. Only the backdrop within the
/// blur's reach of `area` is drawn into the blur: the renderer blurs an
/// offscreen copy of whatever the blur holds, and the whole content of a
/// large window would cost a full-window copy and blur per pane.
fn append_frosted(
    snapshot: &gtk::Snapshot,
    area: &graphene::Rect,
    backdrop: &gsk::RenderNode,
    extent: &graphene::Rect,
) {
    let reach = area.inset_r(-BLUR_REACH, -BLUR_REACH);
    snapshot.push_color_matrix(
        &graphene::Matrix::from_float(saturation_matrix(SATURATION)),
        &graphene::Vec4::zero(),
    );
    snapshot.push_blur(BLUR_RADIUS);
    for mirror in mirrors(extent, &reach) {
        snapshot.push_clip(&mirror.region);
        snapshot.save();
        snapshot.translate(&graphene::Point::new(mirror.offset.0, mirror.offset.1));
        snapshot.scale(mirror.scale.0, mirror.scale.1);
        snapshot.append_node(backdrop);
        snapshot.restore();
        snapshot.pop();
    }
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
                    let extent =
                        graphene::Rect::new(0.0, 0.0, frame.width() as f32, frame.height() as f32);
                    snapshot.push_rounded_clip(&clip);
                    append_frosted(snapshot, &bounds, node, &extent);
                    snapshot.pop();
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

/// How far a popover's arrow stands out of its contents, and how wide its
/// base is: GTK's `TAIL_HEIGHT` and `TAIL_GAP_WIDTH` (gtkpopover.c), the
/// room GTK leaves for its arrow between the contents and the target.
const ARROW_HEIGHT: f32 = 12.0;
const ARROW_WIDTH: f32 = 24.0;

/// The edge of a popover's contents its arrow stands on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    Top,
    Bottom,
}

/// A popover's arrow: the edge it stands on, the ends of its base along
/// that edge, left then right, and its tip.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Arrow {
    pub edge: Edge,
    pub left: graphene::Point,
    pub tip: graphene::Point,
    pub right: graphene::Point,
}

/// The arrow of a popover whose contents cover `contents` with corners
/// rounded by `radius`, pointing at `target`, where GTK leaves room for
/// it: on the edge facing the target, the top one when the popover sits
/// below its target, the bottom one when it was flipped above. The tip
/// follows the target along the edge, and the base stays clear of the
/// rounded corners. None when the target is level with the contents, or
/// the contents are too narrow for an arrow.
fn arrow(contents: &graphene::Rect, radius: f32, target: &graphene::Point) -> Option<Arrow> {
    let (left, right) = (contents.x(), contents.x() + contents.width());
    let (top, bottom) = (contents.y(), contents.y() + contents.height());
    if right - left < 2.0 * radius + ARROW_WIDTH {
        return None;
    }
    let (edge, base_y, tip_y) = if target.y() < top {
        (Edge::Top, top, top - ARROW_HEIGHT)
    } else if target.y() > bottom {
        (Edge::Bottom, bottom, bottom + ARROW_HEIGHT)
    } else {
        return None;
    };
    let tip_x = target.x().clamp(left, right);
    let start = (tip_x - ARROW_WIDTH / 2.0).clamp(left + radius, right - radius - ARROW_WIDTH);
    Some(Arrow {
        edge,
        left: graphene::Point::new(start, base_y),
        tip: graphene::Point::new(tip_x, tip_y),
        right: graphene::Point::new(start + ARROW_WIDTH, base_y),
    })
}

/// The outline of a popover's glass: the rounded rectangle of its
/// contents with the arrow, if any, rising from its edge, as one closed
/// contour, clockwise, so one stroke draws the border of both, without
/// a line across the arrow's base.
fn outline(contents: &graphene::Rect, radius: f32, arrow: Option<&Arrow>) -> gsk::Path {
    let (left, top) = (contents.x(), contents.y());
    let (right, bottom) = (left + contents.width(), top + contents.height());
    let builder = gsk::PathBuilder::new();
    // A quarter circle around the corner at `(corner_x, corner_y)`.
    let corner = |corner_x, corner_y, x, y| {
        builder.conic_to(corner_x, corner_y, x, y, std::f32::consts::FRAC_1_SQRT_2);
    };
    let notch = |edge| {
        if let Some(arrow) = arrow.filter(|arrow| arrow.edge == edge) {
            let (first, last) = match edge {
                Edge::Top => (arrow.left, arrow.right),
                Edge::Bottom => (arrow.right, arrow.left),
            };
            for point in [first, arrow.tip, last] {
                builder.line_to(point.x(), point.y());
            }
        }
    };
    builder.move_to(left + radius, top);
    notch(Edge::Top);
    builder.line_to(right - radius, top);
    corner(right, top, right, top + radius);
    builder.line_to(right, bottom - radius);
    corner(right, bottom, right - radius, bottom);
    notch(Edge::Bottom);
    builder.line_to(left + radius, bottom);
    corner(left, bottom, left, bottom - radius);
    builder.line_to(left, top + radius);
    corner(left, top, left + radius, top);
    builder.close();
    builder.to_path()
}

/// The veil over a [`GlassPopover`]'s frost and the hairline around it:
/// the stylesheet's `@glister_popover_veil` and `@glister_popover_border`.
/// CSS cannot draw a card and its arrow as one shape, so the popover
/// draws them in these colours itself. GTK deprecated looking up a named
/// colour in 4.10, but its replacement, [`gtk::Widget::color`], reads
/// only the text colour, and the veil is the theme's background.
#[allow(deprecated)]
fn popover_glass_colors(widget: &impl IsA<gtk::Widget>) -> Option<(gdk::RGBA, gdk::RGBA)> {
    let style = widget.style_context();
    Some((
        style.lookup_color("glister_popover_veil")?,
        style.lookup_color("glister_popover_border")?,
    ))
}

mod popover_imp {
    use super::*;

    #[derive(Default)]
    pub struct GlassPopover {
        /// The radius of the contents' corners, which their CSS rounds.
        pub(super) corner_radius: Cell<f32>,
        /// A copy of the widget shown through the glass, following it
        /// while the popover is mapped.
        pub(super) backdrop: OnceCell<gtk::WidgetPaintable>,
        pub(super) backdrop_source: glib::WeakRef<gtk::Widget>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for GlassPopover {
        const NAME: &'static str = "GlisterGlassPopover";
        type Type = super::GlassPopover;
        type ParentType = gtk::Popover;
    }

    impl ObjectImpl for GlassPopover {
        fn constructed(&self) {
            self.parent_constructed();
            let backdrop = gtk::WidgetPaintable::new(None::<&gtk::Widget>);
            let popover = self.obj().downgrade();
            backdrop.connect_invalidate_contents(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.queue_draw();
                }
            });
            let _ = self.backdrop.set(backdrop);
        }

        fn dispose(&self) {
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(None::<&gtk::Widget>);
            }
        }
    }

    impl WidgetImpl for GlassPopover {
        // The copy costs a render-node reference per frame of the
        // widget, so it follows the widget only while shown.
        fn map(&self) {
            self.parent_map();
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(self.backdrop_source.upgrade().as_ref());
            }
        }

        fn unmap(&self) {
            if let Some(backdrop) = self.backdrop.get() {
                backdrop.set_widget(None::<&gtk::Widget>);
            }
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let popover = self.obj();
            // The box GTK holds the child in, under the arrow.
            let Some(contents) = popover
                .child()
                .and_then(|child| child.parent())
                .and_then(|contents| contents.compute_bounds(&*popover))
            else {
                self.parent_snapshot(snapshot);
                return;
            };
            let radius = self.corner_radius.get();
            let arrow = popover
                .has_arrow()
                .then(|| self.target())
                .flatten()
                .and_then(|target| arrow(&contents, radius, &target));
            let outline = outline(&contents, radius, arrow.as_ref());
            let bounds = outline.bounds().unwrap_or(contents);

            // The glass, card and arrow alike: the frost, the veil, and
            // the hairline, stroked twice as wide on the outline for the
            // fill to keep its inner half, as a CSS border.
            snapshot.push_fill(&outline, gsk::FillRule::Winding);
            if let Some((backdrop, extent)) = self.backdrop_node() {
                append_frosted(snapshot, &bounds, &backdrop, &extent);
            }
            if let Some((veil, border)) = popover_glass_colors(&*popover) {
                snapshot.append_color(&veil, &bounds);
                snapshot.append_stroke(&outline, &gsk::Stroke::new(2.0), &border);
            }
            snapshot.pop();

            // GTK's drawing: the contents with their child, their shadow,
            // and its own arrow, which the stylesheet leaves bare. GTK
            // draws the shadow all around the contents, under the arrow
            // too, where it would darken the glass: it is kept out of the
            // arrow. The shadow stays GTK's, as only the contents' CSS
            // shadow makes GTK size the popover's surface to hold it.
            let Some(arrow) = arrow else {
                self.parent_snapshot(snapshot);
                return;
            };
            let outside = gsk::PathBuilder::new();
            outside.add_rect(&graphene::Rect::new(
                0.0,
                0.0,
                popover.width() as f32,
                popover.height() as f32,
            ));
            outside.move_to(arrow.left.x(), arrow.left.y());
            outside.line_to(arrow.tip.x(), arrow.tip.y());
            outside.line_to(arrow.right.x(), arrow.right.y());
            outside.close();
            snapshot.push_fill(&outside.to_path(), gsk::FillRule::EvenOdd);
            self.parent_snapshot(snapshot);
            snapshot.pop();
        }
    }

    impl PopoverImpl for GlassPopover {}

    impl GlassPopover {
        /// The centre of what the popover points at, in its coordinates.
        fn target(&self) -> Option<graphene::Point> {
            let popover = self.obj();
            let parent = popover.parent()?;
            let (has_target, target) = popover.pointing_to();
            let target = if has_target {
                graphene::Rect::new(
                    target.x() as f32,
                    target.y() as f32,
                    target.width() as f32,
                    target.height() as f32,
                )
            } else {
                graphene::Rect::new(0.0, 0.0, parent.width() as f32, parent.height() as f32)
            };
            parent.compute_point(&*popover, &target.center())
        }

        /// The backdrop's rendering placed in the popover's coordinates,
        /// and the area it covers there.
        fn backdrop_node(&self) -> Option<(gsk::RenderNode, graphene::Rect)> {
            let backdrop = self.backdrop.get()?;
            let source = backdrop.widget()?;
            let origin = self
                .obj()
                .compute_point(&source, &graphene::Point::zero())?;
            let (width, height) = (source.width() as f32, source.height() as f32);
            let source_snapshot = gtk::Snapshot::new();
            source_snapshot.translate(&graphene::Point::new(-origin.x(), -origin.y()));
            backdrop.snapshot(&source_snapshot, f64::from(width), f64::from(height));
            let extent = graphene::Rect::new(-origin.x(), -origin.y(), width, height);
            Some((source_snapshot.to_node()?, extent))
        }
    }
}

glib::wrapper! {
    /// A popover of frosted glass: the widget behind shows through its
    /// contents and its arrow blurred, under a veil and within a hairline
    /// the popover draws around both as one shape. Its arrow, if any,
    /// stands on the contents' top or bottom edge, as GTK places it for
    /// the top and bottom positions. The stylesheet leaves the contents
    /// and the arrow bare and rounds the contents by the radius given
    /// here.
    pub struct GlassPopover(ObjectSubclass<popover_imp::GlassPopover>)
        @extends gtk::Popover, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Native,
            gtk::ShortcutManager;
}

impl GlassPopover {
    /// A popover whose contents' CSS rounds their corners by
    /// `corner_radius`.
    pub fn new(corner_radius: f32) -> Self {
        let popover: Self = glib::Object::new();
        popover.imp().corner_radius.set(corner_radius);
        popover
    }

    /// Show `source` through the glass, from the popover's next map on.
    pub fn set_backdrop(&self, source: &impl IsA<gtk::Widget>) {
        self.imp().backdrop_source.set(Some(source.upcast_ref()));
        if self.is_mapped()
            && let Some(backdrop) = self.imp().backdrop.get()
        {
            backdrop.set_widget(Some(source));
        }
    }
}

#[cfg(test)]
mod tests {
    use gtk::{graphene, gsk};

    use super::{
        ARROW_HEIGHT, ARROW_WIDTH, BLUR_REACH, Edge, arrow, mirrors, outline, saturation_matrix,
    };

    #[test]
    fn mirrors_extend_the_backdrop_past_the_edges_the_area_crosses() {
        let extent = graphene::Rect::new(0.0, 0.0, 1000.0, 800.0);
        // A header along the top edge, reaching past the top, left and
        // right edges: the backdrop, three edge copies and two corners.
        let header =
            graphene::Rect::new(-BLUR_REACH, -BLUR_REACH, 1000.0 + 2.0 * BLUR_REACH, 100.0);
        let copies = mirrors(&extent, &header);
        assert_eq!(copies.len(), 6);
        let area: f32 = copies
            .iter()
            .map(|c| c.region.width() * c.region.height())
            .sum();
        assert!((area - header.width() * header.height()).abs() < 1e-2);
        // Each copy draws from inside the backdrop, next to its edge.
        for copy in &copies {
            let map = |x: f32, y: f32| {
                (
                    copy.scale.0 * x + copy.offset.0,
                    copy.scale.1 * y + copy.offset.1,
                )
            };
            let (x, y) = map(copy.region.x() + 1.0, copy.region.y() + 1.0);
            assert!(
                extent.contains_point(&graphene::Point::new(x, y)),
                "{copy:?}"
            );
        }
        let (x, _) = (copies
            .iter()
            .find(|c| c.scale == (-1.0, 1.0) && c.offset.0 == 0.0))
        .map(|c| (c.scale.0 * -10.0 + c.offset.0, 0.0))
        .expect("a copy past the left edge");
        assert_eq!(x, 10.0);

        // Well inside, the backdrop alone.
        let inside = graphene::Rect::new(200.0, 200.0, 100.0, 100.0);
        assert_eq!(mirrors(&extent, &inside).len(), 1);
    }

    #[test]
    fn the_arrow_stands_on_the_edge_facing_the_target() {
        let contents = graphene::Rect::new(20.0, 30.0, 270.0, 200.0);
        // Below its target: the arrow rises from the top edge to it.
        let below = arrow(&contents, 14.0, &graphene::Point::new(155.0, -40.0)).expect("an arrow");
        assert_eq!(below.edge, Edge::Top);
        assert_eq!(below.tip, graphene::Point::new(155.0, 30.0 - ARROW_HEIGHT));
        assert_eq!(
            (below.left, below.right),
            (
                graphene::Point::new(155.0 - ARROW_WIDTH / 2.0, 30.0),
                graphene::Point::new(155.0 + ARROW_WIDTH / 2.0, 30.0)
            )
        );
        // Flipped above it: from the bottom edge.
        let above = arrow(&contents, 14.0, &graphene::Point::new(155.0, 400.0)).expect("an arrow");
        assert_eq!(above.edge, Edge::Bottom);
        assert_eq!(above.tip, graphene::Point::new(155.0, 230.0 + ARROW_HEIGHT));
        assert_eq!(above.left.y(), 230.0);
        // Level with it: none.
        assert_eq!(
            arrow(&contents, 14.0, &graphene::Point::new(400.0, 100.0)),
            None
        );
        // Too narrow for an arrow between the corners: none.
        let narrow = graphene::Rect::new(0.0, 30.0, 2.0 * 14.0 + ARROW_WIDTH - 1.0, 100.0);
        assert_eq!(arrow(&narrow, 14.0, &graphene::Point::new(20.0, 0.0)), None);
    }

    #[test]
    fn the_arrow_base_stays_clear_of_the_corners() {
        let contents = graphene::Rect::new(20.0, 30.0, 270.0, 200.0);
        // A target past the left end: the tip stops at the edge's end,
        // the base just after the corner.
        let left = arrow(&contents, 14.0, &graphene::Point::new(0.0, 0.0)).expect("an arrow");
        assert_eq!(left.tip.x(), 20.0);
        assert_eq!(left.left.x(), 20.0 + 14.0);
        assert_eq!(left.right.x(), 20.0 + 14.0 + ARROW_WIDTH);
        let right = arrow(&contents, 14.0, &graphene::Point::new(285.0, 0.0)).expect("an arrow");
        assert_eq!(right.tip.x(), 285.0);
        assert_eq!(right.right.x(), 290.0 - 14.0);
    }

    #[test]
    fn the_outline_holds_the_card_and_its_arrow_as_one_shape() {
        let contents = graphene::Rect::new(20.0, 30.0, 270.0, 200.0);
        let inside = |path: &gsk::Path, x, y| {
            path.in_fill(&graphene::Point::new(x, y), gsk::FillRule::Winding)
        };
        for target in [
            graphene::Point::new(100.0, 0.0),
            graphene::Point::new(100.0, 300.0),
        ] {
            let arrow = arrow(&contents, 14.0, &target).expect("an arrow");
            let path = outline(&contents, 14.0, Some(&arrow));
            let toward_tip = if arrow.edge == Edge::Top { 1.0 } else { -1.0 };
            let (tip_x, tip_y) = (arrow.tip.x(), arrow.tip.y());
            // Inside the arrow, near its tip and across its base.
            assert!(inside(&path, tip_x, tip_y + 2.0 * toward_tip));
            assert!(inside(&path, tip_x, arrow.left.y()));
            // Beside the arrow, and out of the rounded corners.
            assert!(!inside(
                &path,
                tip_x + ARROW_WIDTH,
                tip_y + 2.0 * toward_tip
            ));
            assert!(!inside(&path, 21.0, 31.0));
            assert!(!inside(&path, 289.0, 229.0));
            // The card itself.
            assert!(inside(&path, 155.0, 130.0));
            assert!(inside(&path, 21.0, 130.0));
        }
        let plain = outline(&contents, 14.0, None);
        assert!(!inside(&plain, 100.0, 25.0));
        assert!(inside(&plain, 100.0, 31.0));
    }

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
