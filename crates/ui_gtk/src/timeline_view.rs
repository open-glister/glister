// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Photos timeline: every item, newest first, in month sections, as
//! square, whole or mosaic tiles.
//!
//! The view is virtual. It lays the whole timeline out as rows (see
//! [`crate::layout`]), which knows the exact height of everything, and
//! makes widgets only for the rows in view, plus a margin: as a tile
//! scrolls out, it is recycled for a tile scrolling in. It is a
//! [`gtk::Scrollable`] in a [`gtk::ScrolledWindow`], which brings wheel,
//! touchpad and kinetic scrolling; each change of the scroll offset
//! re-places the widgets in view.

use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::OnceLock,
    time::Instant,
};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use hashlink::LinkedHashMap;

use crate::{
    format,
    hover_card::HoverCard,
    layout::{
        Anchor, Layout, LayoutParams, Rect, RowKind, Section, TILE_GAP, TileStyle, YearMark,
        group_by_month,
    },
    source::{ItemId, LibrarySource, TimelineItem},
    thumbnails::{self, ThumbnailCache},
    tile::Tile,
};

/// Space left and right of the tiles: the same as between them, so the
/// grid's edges look like its seams.
const SIDE_PADDING: f32 = TILE_GAP;

/// Space below the last row.
const BOTTOM_INSET: f32 = 24.0;

/// How far beyond the visible area tiles are made, so their thumbnails
/// load just before they scroll in. Thumbnails are also fetched, without
/// tiles, one screen further in the direction of scrolling.
const OVERSCAN: f32 = 320.0;

/// At most this many thumbnails are asked for at once, visible ones first:
/// well under what the thumbnail pool queues (4,096) before it drops the
/// oldest request, whose tile would then wait forever.
const MAX_REQUESTS: usize = 2048;

/// A layout taking at least this long is reported under --profile.
const SLOW_LAYOUT_MS: f64 = 1.0;

/// The default tile size, in logical pixels.
pub const DEFAULT_TILE_SIZE: f32 = 140.0;

/// A month header row's widgets.
#[derive(Clone)]
struct SectionHeader {
    row: gtk::Box,
    title: gtk::Label,
    counts: gtk::Label,
}

impl SectionHeader {
    fn new(parent: &TimelineView) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("section-header");
        let title = gtk::Label::new(None);
        title.add_css_class("section-title");
        let counts = gtk::Label::new(None);
        counts.add_css_class("section-counts");
        counts.set_hexpand(true);
        counts.set_xalign(1.0);
        title.set_valign(gtk::Align::Baseline);
        counts.set_valign(gtk::Align::Baseline);
        row.set_valign(gtk::Align::End);
        row.append(&title);
        row.append(&counts);
        row.set_parent(parent);
        Self { row, title, counts }
    }

    fn bind(&self, section: &Section) {
        self.title
            .set_label(&format::month_title(section.year, section.month));
        self.counts.set_label(&format::photo_and_video_counts(
            section.photos(),
            section.videos,
        ));
    }
}

/// A thumbnail being fetched.
struct Request {
    /// The index of its item, to find the tile waiting for it.
    index: u32,
    task: glib::JoinHandle<()>,
}

/// What the view shows, and the widgets showing it.
#[derive(Default)]
struct State {
    items: Vec<TimelineItem>,
    aspects: Vec<f32>,
    sections: Vec<Section>,
    style: TileStyle,
    tile_size: f32,
    layout: Option<Layout>,
    /// The tiles in view, by item index, and the spare ones.
    tiles: HashMap<u32, Tile>,
    spare_tiles: Vec<Tile>,
    /// The month headers in view, by section index, and the spare ones.
    headers: HashMap<u32, SectionHeader>,
    spare_headers: Vec<SectionHeader>,
    /// The item under the pointer.
    hovered: Option<u32>,
    /// The item last clicked or opened, which Enter opens when the
    /// pointer is on none.
    current: Option<u32>,
    /// The thumbnails being fetched, by item and size: those of the tiles
    /// in view, then the next screenful's.
    requests: HashMap<(ItemId, u32), Request>,
    /// Items the source has no thumbnail for, not to ask again.
    no_thumbnail: HashSet<ItemId>,
    /// Where the next layout puts the content's top, when new items
    /// replaced the ones the current layout was made for.
    pending_anchor: Option<Anchor>,
    /// The scroll offset last placed, and whether it last moved up.
    last_offset: f32,
    scrolling_up: bool,
}

impl State {
    /// Stop showing every tile and header, keeping their widgets.
    fn release_all(&mut self) {
        for (_, tile) in self.tiles.drain() {
            tile.set_child_visible(false);
            self.spare_tiles.push(tile);
        }
        for (_, header) in self.headers.drain() {
            header.row.set_child_visible(false);
            self.spare_headers.push(header);
        }
    }
}

/// The scroll offset, snapped to device pixels so tiles stay sharp.
fn snapped(value: f64, scale: f32) -> f32 {
    (value as f32 * scale).round() / scale
}

/// A tile's allocation from its timeline rectangle, in whole pixels so
/// neighbours share edges, shifted by the scroll `offset`.
fn allocate_rect(widget: &impl IsA<gtk::Widget>, rect: &Rect, offset: f32) {
    let left = (rect.x + SIDE_PADDING).round();
    let top = rect.y.round();
    let width = (rect.x + SIDE_PADDING + rect.width).round() - left;
    let height = (rect.y + rect.height).round() - top;
    widget.allocate(
        width as i32,
        height as i32,
        -1,
        Some(gsk::Transform::new().translate(&graphene::Point::new(left, top - offset))),
    );
}

/// The thumbnail size a tile needs at `scale` device pixels per pixel.
fn thumbnail_edge(rect: &Rect, aspect_ratio: f32, style: TileStyle, scale: f32) -> u32 {
    let longer_edge = match style {
        // The picture covers the square: its shorter edge spans the cell.
        TileStyle::Square => rect.width * aspect_ratio.max(1.0 / aspect_ratio),
        TileStyle::Whole | TileStyle::Mosaic => rect.width.max(rect.height),
    };
    thumbnails::edge_for(longer_edge * scale)
}

mod imp {
    use super::*;

    pub struct TimelineView {
        pub(super) hadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) state: RefCell<State>,
        pub(super) source: RefCell<Option<Rc<dyn LibrarySource>>>,
        pub(super) thumbnails: Rc<RefCell<ThumbnailCache>>,
        pub(super) hover_card: OnceCell<Rc<HoverCard>>,
        /// The height of the frosted header the timeline scrolls under.
        pub(super) top_inset: std::cell::Cell<f32>,
        /// The profiling clock, until every tile on screen shows its
        /// thumbnail: from startup, then from each change of style.
        pub(super) origin: std::cell::Cell<Option<glister_profiler::ProfileScope>>,
    }

    impl Default for TimelineView {
        fn default() -> Self {
            Self {
                hadjustment: RefCell::default(),
                vadjustment: RefCell::default(),
                vadjustment_handler: RefCell::default(),
                state: RefCell::new(State {
                    tile_size: DEFAULT_TILE_SIZE,
                    ..State::default()
                }),
                source: RefCell::default(),
                thumbnails: Rc::default(),
                hover_card: OnceCell::new(),
                top_inset: std::cell::Cell::new(0.0),
                origin: std::cell::Cell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TimelineView {
        const NAME: &'static str = "GlisterTimelineView";
        type Type = super::TimelineView;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("timeline");
        }
    }

    impl ObjectImpl for TimelineView {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                [
                    "hadjustment",
                    "vadjustment",
                    "hscroll-policy",
                    "vscroll-policy",
                ]
                .into_iter()
                .map(glib::ParamSpecOverride::for_interface::<gtk::Scrollable>)
                .collect()
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            match pspec.name() {
                "hadjustment" => {
                    self.hadjustment.replace(value.get().ok().flatten());
                }
                "vadjustment" => self.set_vadjustment(value.get().ok().flatten()),
                // The view sizes itself to its timeline; the policies do
                // not apply.
                _ => {}
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "hadjustment" => self.hadjustment.borrow().to_value(),
                "vadjustment" => self.vadjustment.borrow().to_value(),
                _ => gtk::ScrollablePolicy::Minimum.to_value(),
            }
        }

        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    glib::subclass::Signal::builder("layout-changed").build(),
                    glib::subclass::Signal::builder("item-activated")
                        .param_types([u32::static_type()])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.set_overflow(gtk::Overflow::Hidden);
            let _ = self.hover_card.set(HoverCard::new(&*view));

            let motion = gtk::EventControllerMotion::new();
            let weak = view.downgrade();
            motion.connect_motion(move |_, x, y| {
                if let Some(view) = weak.upgrade() {
                    view.hover(x as f32, y as f32);
                }
            });
            let weak = view.downgrade();
            motion.connect_leave(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.end_hover();
                }
            });
            view.add_controller(motion);

            // A double click or Enter opens an item.
            view.set_focusable(true);
            let click = gtk::GestureClick::new();
            let weak = view.downgrade();
            click.connect_pressed(move |gesture, presses, x, y| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                view.grab_focus();
                let Some((index, _, _)) = view.index_at(x as f32, y as f32) else {
                    return;
                };
                view.imp().state.borrow_mut().current = Some(index);
                if presses == 2 {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    view.activate_item(index);
                }
            });
            view.add_controller(click);
            let keys = gtk::EventControllerKey::new();
            let weak = view.downgrade();
            keys.connect_key_pressed(move |_, key, _, _| {
                let Some(view) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if !matches!(
                    key,
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
                ) {
                    return glib::Propagation::Proceed;
                }
                let state = view.imp().state.borrow();
                let Some(index) = state.hovered.or(state.current) else {
                    return glib::Propagation::Proceed;
                };
                drop(state);
                view.activate_item(index);
                glib::Propagation::Stop
            });
            view.add_controller(keys);
        }

        fn dispose(&self) {
            if let Some(card) = self.hover_card.get() {
                card.unparent();
            }
            let mut state = self.state.borrow_mut();
            state.release_all();
            for (_, request) in state.requests.drain() {
                request.task.abort();
            }
            drop(state);
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for TimelineView {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let view = self.obj();
            let layout_changed = view.update_layout(width as f32);
            view.update_adjustments(width, height);
            if layout_changed {
                view.emit_by_name::<()>("layout-changed", &[]);
            }
            view.place_children(height as f32);
            if let Some(card) = self.hover_card.get() {
                card.present();
            }
        }
    }

    impl ScrollableImpl for TimelineView {}

    impl TimelineView {
        fn set_vadjustment(&self, adjustment: Option<gtk::Adjustment>) {
            if let (Some(old), Some(handler)) = (
                self.vadjustment.borrow().as_ref(),
                self.vadjustment_handler.take(),
            ) {
                old.disconnect(handler);
            }
            if let Some(adjustment) = &adjustment {
                let weak = self.obj().downgrade();
                let handler = adjustment.connect_value_changed(move |_| {
                    if let Some(view) = weak.upgrade() {
                        view.end_hover();
                        view.queue_allocate();
                    }
                });
                self.vadjustment_handler.replace(Some(handler));
            }
            self.vadjustment.replace(adjustment);
            self.obj().queue_allocate();
        }
    }
}

glib::wrapper! {
    pub struct TimelineView(ObjectSubclass<imp::TimelineView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl TimelineView {
    /// A view of `source`'s timeline, whose top `top_inset` pixels lie
    /// under the frosted header. `origin` times the first thumbnails.
    pub fn new(
        source: Rc<dyn LibrarySource>,
        top_inset: f32,
        origin: Option<glister_profiler::ProfileScope>,
    ) -> Self {
        let view: Self = glib::Object::new();
        view.imp().source.replace(Some(source));
        view.imp().top_inset.set(top_inset);
        view.imp().origin.set(origin);
        view
    }

    /// Show `items`, newest first. When they replace others, the item at
    /// the top of the content stays there.
    pub fn set_items(&self, items: Vec<TimelineItem>) {
        let started = Instant::now();
        let imp = self.imp();
        let top = self.vadjustment_value() + imp.top_inset.get();
        self.end_hover();
        let mut guard = imp.state.borrow_mut();
        let state = &mut *guard;
        // The anchor's item, to find it among the new items.
        let anchored = state.layout.as_ref().and_then(|layout| {
            let anchor = layout.anchor_at(top)?;
            let index = anchor.item_index(&state.sections);
            Some((anchor, state.items.get(index as usize)?.id))
        });
        state.release_all();
        state.current = None;
        state.aspects = items.iter().map(|item| item.aspect_ratio).collect();
        state.sections = group_by_month(&items);
        state.pending_anchor = anchored.and_then(|(anchor, id)| {
            let index = items.iter().position(|item| item.id == id)?;
            Some(anchor.moved_to(index as u32, &state.sections))
        });
        state.items = items;
        state.layout = None;
        glister_profiler::profile!(
            "timeline: {} items in {} months grouped in {:.2}ms",
            state.items.len(),
            state.sections.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        drop(guard);
        self.queue_allocate();
    }

    pub fn set_style(&self, style: TileStyle) {
        let mut state = self.imp().state.borrow_mut();
        if state.style == style {
            return;
        }
        state.style = style;
        for tile in state.tiles.values() {
            tile.set_style(style);
        }
        drop(state);
        self.imp()
            .origin
            .set(glister_profiler::ProfileScope::start());
        self.end_hover();
        self.queue_allocate();
    }

    pub fn set_tile_size(&self, tile_size: f32) {
        self.imp().state.borrow_mut().tile_size = tile_size;
        self.end_hover();
        self.queue_allocate();
    }

    /// Where each year starts, as scroll offsets.
    pub fn year_marks(&self) -> Vec<YearMark> {
        let state = self.imp().state.borrow();
        state
            .layout
            .as_ref()
            .map(|layout| layout.year_marks(&state.sections))
            .unwrap_or_default()
    }

    /// The year and month at the top of the content when scrolled to
    /// `offset`.
    pub fn month_at(&self, offset: f32) -> Option<(i32, u32)> {
        let state = self.imp().state.borrow();
        let section = state
            .layout
            .as_ref()?
            .section_at(offset + self.imp().top_inset.get())?;
        state
            .sections
            .get(section as usize)
            .map(|section| (section.year, section.month))
    }

    pub fn connect_layout_changed(&self, callback: impl Fn(&Self) + 'static) {
        self.connect_local("layout-changed", false, move |values| {
            if let Some(view) = values.first().and_then(|value| value.get::<Self>().ok()) {
                callback(&view);
            }
            None
        });
    }

    /// `callback` gets the index of each item opened, by a double click or
    /// Enter.
    pub fn connect_item_activated(&self, callback: impl Fn(&Self, u32) + 'static) {
        self.connect_local("item-activated", false, move |values| {
            if let (Some(view), Some(index)) = (
                values.first().and_then(|value| value.get::<Self>().ok()),
                values.get(1).and_then(|value| value.get::<u32>().ok()),
            ) {
                callback(&view, index);
            }
            None
        });
    }

    /// Opens the item at `index`: its card goes, as it opens over it.
    fn activate_item(&self, index: u32) {
        self.end_hover();
        self.imp().state.borrow_mut().current = Some(index);
        self.emit_by_name::<()>("item-activated", &[&index]);
    }

    /// The items shown, in order.
    pub fn items(&self) -> Vec<TimelineItem> {
        self.imp().state.borrow().items.clone()
    }

    /// Where the picture of `id` is in the view, whether in view or not,
    /// and the thumbnail its tile shows, if any.
    pub fn picture_of(&self, id: ItemId) -> Option<(graphene::Rect, Option<gdk::Texture>)> {
        let state = self.imp().state.borrow();
        let index = state.items.iter().position(|item| item.id == id)? as u32;
        let rect = self.tile_rect(&state, index)?;
        let offset = self.vadjustment_value();
        let picture = rect.contain(state.aspects[index as usize]);
        let texture = state.tiles.get(&index).and_then(Tile::texture);
        Some((
            graphene::Rect::new(
                picture.x + SIDE_PADDING,
                picture.y - offset,
                picture.width,
                picture.height,
            ),
            texture,
        ))
    }

    /// Scrolls the tile of `id` into the middle of the view, unless it is
    /// in view already.
    pub fn reveal(&self, id: ItemId) {
        let imp = self.imp();
        let state = imp.state.borrow();
        let Some(rect) = state
            .items
            .iter()
            .position(|item| item.id == id)
            .and_then(|index| self.tile_rect(&state, index as u32))
        else {
            return;
        };
        drop(state);
        let Some(adjustment) = imp.vadjustment.borrow().clone() else {
            return;
        };
        let (value, page) = (adjustment.value() as f32, adjustment.page_size() as f32);
        let top_inset = imp.top_inset.get();
        if rect.y < value + top_inset || rect.y + rect.height > value + page {
            // The middle of the band below the header.
            let middle = (top_inset + page) / 2.0;
            adjustment.set_value(f64::from(rect.y + rect.height / 2.0 - middle));
        }
    }

    /// The tile of the item at `index`, in timeline coordinates.
    fn tile_rect(&self, state: &State, index: u32) -> Option<Rect> {
        let layout = state.layout.as_ref()?;
        let rows = layout.rows();
        // The last row starting at or before the item: its tile row, as a
        // month's header shares its first item.
        let row = rows.get(
            rows.partition_point(|row| row.first <= index)
                .checked_sub(1)?,
        )?;
        layout
            .tiles(row, &state.aspects)
            .find(|(item, _)| *item == index)
            .map(|(_, rect)| rect)
    }

    /// Lay the timeline out for `width` if anything changed, keeping the
    /// row at the top of the content there. Whether it did.
    fn update_layout(&self, width: f32) -> bool {
        let imp = self.imp();
        let top_inset = imp.top_inset.get();
        let mut state = imp.state.borrow_mut();
        let params = LayoutParams {
            width: (width - 2.0 * SIDE_PADDING).max(1.0),
            tile_size: state.tile_size,
            style: state.style,
            top_inset,
            bottom_inset: BOTTOM_INSET,
        };
        if state.items.is_empty()
            || state
                .layout
                .as_ref()
                .is_some_and(|layout| layout.params() == params)
        {
            return false;
        }
        let vadjustment = imp.vadjustment.borrow().clone();
        let value = vadjustment
            .as_ref()
            .map_or(0.0, |adjustment| adjustment.value() as f32);
        let anchor = state.pending_anchor.take().or_else(|| {
            state
                .layout
                .as_ref()
                .and_then(|layout| layout.anchor_at(value + top_inset))
        });
        let started = Instant::now();
        let first = state.layout.is_none();
        let layout = Layout::new(&state.sections, &state.aspects, params);
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if first || elapsed_ms >= SLOW_LAYOUT_MS {
            glister_profiler::profile!(
                "timeline: {:?} layout of {} rows at {:.0}px in {elapsed_ms:.2}ms",
                params.style,
                layout.rows().len(),
                params.width,
            );
        }
        if let (Some(anchor), Some(adjustment)) = (anchor, &vadjustment) {
            // The new range and position together, so that whoever follows
            // the scroll position sees it in the new range. The view's own
            // handler only queues an allocation: it is being allocated.
            let offset = layout.offset_of(anchor) - top_inset;
            let upper = f64::from(layout.height()).max(adjustment.page_size());
            state.layout = Some(layout);
            drop(state);
            self.with_blocked_handler(|| {
                adjustment.configure(
                    f64::from(offset),
                    adjustment.lower(),
                    upper,
                    adjustment.step_increment(),
                    adjustment.page_increment(),
                    adjustment.page_size(),
                );
            });
        } else {
            state.layout = Some(layout);
        }
        true
    }

    /// The scroll offset.
    fn vadjustment_value(&self) -> f32 {
        self.imp()
            .vadjustment
            .borrow()
            .as_ref()
            .map_or(0.0, |adjustment| adjustment.value() as f32)
    }

    /// Run `f` without the view's own reaction to scroll changes: the
    /// view is already being allocated.
    fn with_blocked_handler(&self, f: impl FnOnce()) {
        let imp = self.imp();
        let adjustment = imp.vadjustment.borrow().clone();
        let handler = imp.vadjustment_handler.borrow();
        match (adjustment, handler.as_ref()) {
            (Some(adjustment), Some(handler)) => {
                adjustment.block_signal(handler);
                f();
                adjustment.unblock_signal(handler);
            }
            _ => f(),
        }
    }

    fn update_adjustments(&self, width: i32, height: i32) {
        let imp = self.imp();
        let total = imp
            .state
            .borrow()
            .layout
            .as_ref()
            .map_or(0.0, Layout::height);
        let page = f64::from(height);
        if let Some(adjustment) = imp.vadjustment.borrow().clone() {
            let upper = f64::from(total).max(page);
            let value = adjustment.value().clamp(0.0, upper - page);
            self.with_blocked_handler(|| {
                adjustment.configure(value, 0.0, upper, page * 0.1, page * 0.9, page);
            });
        }
        if let Some(adjustment) = imp.hadjustment.borrow().clone() {
            let width = f64::from(width);
            adjustment.configure(0.0, 0.0, width, width * 0.1, width * 0.9, width);
        }
    }

    /// Make, recycle and place the widgets of the rows in view.
    fn place_children(&self, height: f32) {
        let imp = self.imp();
        let scale = self.scale_factor() as f32;
        let offset = snapped(
            imp.vadjustment
                .borrow()
                .as_ref()
                .map_or(0.0, |adjustment| adjustment.value()),
            scale,
        );
        let mut state = imp.state.borrow_mut();
        let state = &mut *state;
        if offset != state.last_offset {
            state.scrolling_up = offset < state.last_offset;
            state.last_offset = offset;
        }
        let Some(layout) = state.layout.as_ref() else {
            state.release_all();
            return;
        };
        let rows =
            &layout.rows()[layout.rows_between(offset - OVERSCAN, offset + height + OVERSCAN)];
        let (Some(first_row), Some(last_row)) = (rows.first(), rows.last()) else {
            state.release_all();
            return;
        };
        // Rows hold consecutive items, so the tiles in view are one range.
        // A month's heading is in view only if its own row is: the month's
        // later rows may be in view without it.
        let items = first_row.first..last_row.first + last_row.count;
        let headings: Vec<u32> = rows
            .iter()
            .filter(|row| row.kind == RowKind::Header)
            .map(|row| row.section)
            .collect();

        let spare_tiles = &mut state.spare_tiles;
        state.tiles.retain(|index, tile| {
            let keep = items.contains(index);
            if !keep {
                tile.set_child_visible(false);
                spare_tiles.push(tile.clone());
            }
            keep
        });
        let spare_headers = &mut state.spare_headers;
        state.headers.retain(|index, header| {
            let keep = headings.contains(index);
            if !keep {
                header.row.set_child_visible(false);
                spare_headers.push(header.clone());
            }
            keep
        });

        let style = state.style;
        // The thumbnails wanted, in the order to ask for them: the tiles in
        // view first.
        let mut wanted = LinkedHashMap::new();
        let mut cache = imp.thumbnails.borrow_mut();
        for row in rows {
            match row.kind {
                RowKind::Header => {
                    let header = state.headers.entry(row.section).or_insert_with(|| {
                        let header = state
                            .spare_headers
                            .pop()
                            .unwrap_or_else(|| SectionHeader::new(self));
                        header.row.set_child_visible(true);
                        header.bind(&state.sections[row.section as usize]);
                        header
                    });
                    allocate_rect(
                        &header.row,
                        &Rect {
                            x: 0.0,
                            y: row.y,
                            width: layout.params().width,
                            height: row.height,
                        },
                        offset,
                    );
                }
                RowKind::Tiles => {
                    for (index, rect) in layout.tiles(row, &state.aspects) {
                        let item = &state.items[index as usize];
                        let tile = state.tiles.entry(index).or_insert_with(|| {
                            let tile = state.spare_tiles.pop().unwrap_or_else(|| {
                                let tile = Tile::default();
                                tile.set_parent(self);
                                tile
                            });
                            tile.set_child_visible(true);
                            tile.bind(item, style);
                            tile
                        });
                        allocate_rect(tile, &rect, offset);
                        let edge = thumbnail_edge(&rect, item.aspect_ratio, style, scale);
                        if tile.edge() != edge {
                            tile.want(edge);
                            if let Some(texture) = cache.get(item.id, edge) {
                                tile.show_thumbnail(Some(texture));
                            } else if state.no_thumbnail.contains(&item.id) {
                                tile.show_thumbnail(None);
                            }
                        }
                        if !tile.is_ready() {
                            wanted.insert((item.id, edge), index);
                        }
                    }
                }
            }
        }
        // Prefetch: the next screenful in the direction of scrolling.
        let ahead = if state.scrolling_up {
            layout.rows_between(offset - OVERSCAN - height, offset - OVERSCAN)
        } else {
            layout.rows_between(offset + height + OVERSCAN, offset + 2.0 * height + OVERSCAN)
        };
        'prefetch: for row in &layout.rows()[ahead] {
            for (index, rect) in layout.tiles(row, &state.aspects) {
                if wanted.len() >= MAX_REQUESTS {
                    break 'prefetch;
                }
                let item = &state.items[index as usize];
                let edge = thumbnail_edge(&rect, item.aspect_ratio, style, scale);
                if !cache.contains(item.id, edge) && !state.no_thumbnail.contains(&item.id) {
                    wanted.entry((item.id, edge)).or_insert(index);
                }
            }
        }
        drop(cache);
        self.mark_screen_complete(state);
        // Cancel what is no longer wanted, then ask for what is new.
        state.requests.retain(|key, request| match wanted.get(key) {
            Some(&index) => {
                request.index = index;
                true
            }
            None => {
                request.task.abort();
                false
            }
        });
        let Some(source) = imp.source.borrow().clone() else {
            return;
        };
        for ((id, edge), index) in wanted {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                state.requests.entry((id, edge))
            {
                let thumbnail = source.thumbnail(id, edge);
                let view = self.downgrade();
                let task = glib::spawn_future_local(async move {
                    let texture = thumbnail.await;
                    if let Some(view) = view.upgrade() {
                        view.thumbnail_arrived(id, edge, texture);
                    }
                });
                entry.insert(Request { index, task });
            }
        }
    }

    /// Keep the thumbnail of `id` at `edge`, and show it on its tile if
    /// that still wants it.
    fn thumbnail_arrived(&self, id: ItemId, edge: u32, texture: Option<gdk::Texture>) {
        let imp = self.imp();
        let mut state = imp.state.borrow_mut();
        match &texture {
            Some(texture) => imp
                .thumbnails
                .borrow_mut()
                .insert(id, edge, texture.clone()),
            None => {
                state.no_thumbnail.insert(id);
            }
        }
        let Some(request) = state.requests.remove(&(id, edge)) else {
            return;
        };
        if let Some(tile) = state.tiles.get(&request.index)
            && tile.id() == Some(id)
            && tile.edge() == edge
        {
            tile.show_thumbnail(texture);
        }
        self.mark_screen_complete(&state);
    }

    /// Under --profile, report once every tile on screen shows its
    /// thumbnail.
    fn mark_screen_complete(&self, state: &State) {
        let origin = &self.imp().origin;
        if origin.get().is_some()
            && !state.tiles.is_empty()
            && state.tiles.values().all(Tile::is_ready)
        {
            glister_profiler::profile_mark!(
                origin.take(),
                "thumbnails: screen complete, {} tiles",
                state.tiles.len()
            );
        }
    }

    /// The pointer is at (`x`, `y`): schedule the card of the item under
    /// it.
    /// The item at (`x`, `y`) in the view, if any.
    pub fn item_at(&self, x: f32, y: f32) -> Option<TimelineItem> {
        let (index, _, _) = self.index_at(x, y)?;
        self.imp().state.borrow().items.get(index as usize).cloned()
    }

    /// The index and box of the item at (`x`, `y`) in the view, and the
    /// scroll offset the box is relative to.
    fn index_at(&self, x: f32, y: f32) -> Option<(u32, Rect, f32)> {
        let imp = self.imp();
        let scale = self.scale_factor() as f32;
        let offset = snapped(
            imp.vadjustment
                .borrow()
                .as_ref()
                .map_or(0.0, |adjustment| adjustment.value()),
            scale,
        );
        let state = imp.state.borrow();
        let (index, rect) =
            state
                .layout
                .as_ref()?
                .item_at(x - SIDE_PADDING, y + offset, &state.aspects)?;
        Some((index, rect, offset))
    }

    fn hover(&self, x: f32, y: f32) {
        let imp = self.imp();
        let found = self.index_at(x, y);
        let mut state = imp.state.borrow_mut();
        let Some((index, rect, offset)) = found else {
            drop(state);
            self.end_hover();
            return;
        };
        if state.hovered == Some(index) {
            return;
        }
        state.hovered = Some(index);
        let item = state.items[index as usize].clone();
        let picture = match state.style {
            TileStyle::Whole => rect.contain(item.aspect_ratio),
            TileStyle::Square | TileStyle::Mosaic => rect,
        };
        drop(state);
        let target = gdk::Rectangle::new(
            (picture.x + SIDE_PADDING).round() as i32,
            (picture.y - offset).round() as i32,
            picture.width.round() as i32,
            picture.height.round() as i32,
        );
        if let (Some(card), Some(source)) = (imp.hover_card.get(), imp.source.borrow().clone()) {
            card.schedule(source, item, target);
        }
    }

    fn end_hover(&self) {
        let imp = self.imp();
        imp.state.borrow_mut().hovered = None;
        if let Some(card) = imp.hover_card.get() {
            card.dismiss();
        }
    }
}
