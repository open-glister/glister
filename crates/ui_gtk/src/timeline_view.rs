// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Photos timeline: every item, newest first, in month sections, as
//! square, whole or mosaic tiles. The views of imports use it with import
//! sections instead.
//!
//! The view is virtual. It lays the whole timeline out as rows (see
//! [`crate::layout`]), which knows the exact height of everything, and
//! makes widgets only for the rows in view, plus a margin: as a tile
//! scrolls out, it is recycled for a tile scrolling in. It is a
//! [`gtk::Scrollable`] in a [`gtk::ScrolledWindow`], which brings wheel,
//! touchpad and kinetic scrolling; each change of the scroll offset
//! re-places the widgets in view.
//!
//! The view holds its [`Selection`]: a click, Ctrl+click or Shift+click on
//! a tile, a click on a month's header, or a rubber band dragged from
//! anywhere but a selected picture, which scrolls the view near its top
//! and bottom edges. Shift with an arrow, Page Up, Page Down, Home or End
//! steps from the item last clicked and selects from the anchor to where
//! the step lands, as Shift+click there does. A double click or Enter
//! opens an item without
//! changing the selection. A drag from a selected picture takes the whole
//! selection out of the window, as the window offers it
//! ([`TimelineView::set_drag_content`]); so a plain click on a selected
//! picture narrows the selection to it on release, not on press.
//! The hover card shows only over a selected item. The view says when its
//! selection changed and when a menu is asked for over an item; the window
//! shows what can be done with the selection (see
//! [`crate::selection_actions`]).
//!
//! A video plays in its tile while the pointer rests on it
//! ([`HoverPreview`]), unless its original is missing or the view shows
//! the Trash.
//!
//! The tiles show their pictures' tags and places only when the view's
//! options ask for them ([`TimelineView::set_labels`]). The view then
//! reads them for the tiles in view that lack them, all in one read
//! ([`LibrarySource::labels`]), one read at a time, and keeps them while
//! their tiles are in view; with the options off it reads and keeps
//! nothing.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::OnceLock,
    time::Instant,
};

use gtk::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use hashlink::LinkedHashMap;

use crate::{
    format,
    hover_card::HoverCard,
    hover_preview::HoverPreview,
    layout::{
        Anchor, Grouping, HEADER_HEIGHT, Layout, LayoutParams, Rect, RowKind, Section, SectionKey,
        Step, TILE_GAP, TileStyle, YearMark,
    },
    selection::Selection,
    share,
    shortcuts::{self, Command, Scope},
    source::{
        GridLabels, ItemId, ItemLabels, LibrarySource, LocalDateTime, LocalFuture, MediaKind,
        NoThumbnail, PlaceMap, TimelineItem,
    },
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

/// How close to the top or bottom edge a rubber band scrolls the view.
const AUTOSCROLL_EDGE: f32 = 48.0;

/// How fast a rubber band scrolls the view, at the edge or beyond it, in
/// pixels per second; slower further in.
const AUTOSCROLL_SPEED: f32 = 1800.0;

/// A section header row's widgets: a month's, or an import's.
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
        row.insert_before(parent, parent.imp().rubberband.get());
        Self { row, title, counts }
    }

    fn bind(&self, section: &Section) {
        self.title.set_label(&match section.key {
            SectionKey::Month { year, month } => format::month_title(year, month),
            SectionKey::Import(import) => format::import_title(import),
            SectionKey::Largest => "Largest first".to_owned(),
            SectionKey::MostAlike => "Most alike first".to_owned(),
        });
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

/// An item's labels as its tile shows them; `None` for none.
#[derive(Default)]
struct TileLabels {
    place: Option<String>,
    /// Its tags' names, in one line.
    tags: Option<String>,
}

impl TileLabels {
    /// Shows on `tile` those of the labels that `shown` asks for.
    fn show(labels: Option<&Self>, shown: GridLabels, tile: &Tile) {
        let place = labels.filter(|_| shown.places);
        let tags = labels.filter(|_| shown.tags);
        tile.set_labels(
            place.and_then(|labels| labels.place.as_deref()),
            tags.and_then(|labels| labels.tags.as_deref()),
        );
    }
}

/// A rubber band being dragged.
#[derive(Clone, Copy)]
struct Band {
    /// Where it started, in timeline coordinates.
    start: (f32, f32),
    /// The pointer, in the view.
    pointer: (f32, f32),
    /// What it covers, in timeline coordinates.
    rect: Rect,
}

/// What the view shows, and the widgets showing it.
#[derive(Default)]
struct State {
    items: Vec<TimelineItem>,
    aspects: Vec<f32>,
    grouping: Grouping,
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
    /// Where the pointer is in the view, while it is over it.
    pointer: Option<(f32, f32)>,
    selection: Selection,
    /// Files an import put in the library, shown so
    /// ([`TimelineView::show_imported`]).
    imported: HashSet<ItemId>,
    /// The selection before the last single click, which a double click
    /// restores: opening a picture does not select it.
    before_click: Option<Selection>,
    band: Option<Band>,
    /// The picture of the last press, if it was selected and pressed
    /// without Ctrl or Shift: a drag from there takes the selection out
    /// rather than draw a band.
    drag_armed: Option<u32>,
    /// That press's picture and point: a release near it, with no drag,
    /// selects the picture alone, as a click does.
    narrow_on_release: Option<(u32, (f32, f32))>,
    /// The item last clicked, opened or reached by the keyboard, which
    /// Enter opens when the pointer is on none, and which Shift with a key
    /// that moves steps from.
    current: Option<u32>,
    /// The thumbnails being fetched, by item and size: those of the tiles
    /// in view, then the next screenful's.
    requests: HashMap<(ItemId, u32), Request>,
    /// The [`thumbnails::generation`] the tiles' thumbnails and the
    /// requests were made in.
    generation: u64,
    /// Items the source has no thumbnail for, not to ask again until new
    /// items are set: a file put back then shows.
    no_thumbnail: HashSet<ItemId>,
    /// Items whose original the source last found missing, with where
    /// it expected it. Their tiles say so, still while they are asked
    /// again.
    missing: HashMap<ItemId, PathBuf>,
    /// Which labels the tiles show over their pictures.
    labels: GridLabels,
    /// The labels of the tiles in view, as read: an item without any has
    /// an entry too. Empty while none is shown.
    labelled: HashMap<ItemId, TileLabels>,
    /// The read of labels under way.
    labels_read: Option<glib::JoinHandle<()>>,
    /// Where the next layout puts the content's top, when new items
    /// replaced the ones the current layout was made for.
    pending_anchor: Option<Anchor>,
    /// The item to scroll to at the next layout ([`TimelineView::reveal`]).
    pending_reveal: Option<ItemId>,
    /// The scroll offset last placed, and whether it last moved up.
    last_offset: f32,
    scrolling_up: bool,
}

impl State {
    /// Stop showing every tile and header, keeping their widgets: they are
    /// hidden by the next [`TimelineView::place_children`].
    fn release_all(&mut self) {
        self.spare_tiles
            .extend(self.tiles.drain().map(|(_, tile)| tile));
        self.spare_headers
            .extend(self.headers.drain().map(|(_, header)| header));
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

/// The gesture that drags a rubber band, from anywhere in the view: a
/// press that moves past the drag threshold. A press released before then
/// is a click, and a click on no tile and no header clears the selection.
fn rubber_band_gesture(view: &TimelineView) -> gtk::GestureDrag {
    let drag = gtk::GestureDrag::new();
    // Whether the press was on nothing, and whether it became a band.
    let on_nothing = Rc::new(Cell::new(false));
    let banding = Rc::new(Cell::new(false));
    let weak = view.downgrade();
    let (nothing, band) = (Rc::clone(&on_nothing), Rc::clone(&banding));
    drag.connect_drag_begin(move |_, x, y| {
        if let Some(view) = weak.upgrade() {
            let (x, y) = (x as f32, y as f32);
            nothing.set(view.index_at(x, y).is_none() && view.header_at(y).is_none());
            band.set(false);
        }
    });
    let weak = view.downgrade();
    let band = Rc::clone(&banding);
    drag.connect_drag_update(move |gesture, dx, dy| {
        let (Some(view), Some((x, y))) = (weak.upgrade(), gesture.start_point()) else {
            return;
        };
        let pointer = ((x + dx) as f32, (y + dy) as f32);
        if !band.get() {
            // A drag from a selected picture takes the selection out.
            if view.imp().state.borrow().drag_armed.is_some() {
                return;
            }
            if !view.drag_check_threshold(x as i32, y as i32, pointer.0 as i32, pointer.1 as i32) {
                return;
            }
            band.set(true);
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let add = gesture
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            view.begin_band((x as f32, y as f32), add);
        }
        view.drag_band(pointer);
    });
    let weak = view.downgrade();
    drag.connect_drag_end(move |gesture, _, _| {
        let Some(view) = weak.upgrade() else {
            return;
        };
        if banding.replace(false) {
            view.end_band();
        } else if on_nothing.get()
            && !gesture
                .current_event_state()
                .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK)
        {
            view.clear_selection();
        }
    });
    drag
}

/// What a drag of the selection out of a view offers.
type DragContent = Box<dyn Fn(&TimelineView) -> Option<gdk::ContentProvider>>;

/// The drag source that takes the selection out of the window, from a
/// selected picture: a copy, never a move. Its picture is the pressed
/// tile's thumbnail.
fn drag_out_source(view: &TimelineView) -> gtk::DragSource {
    let source = gtk::DragSource::new();
    source.set_actions(gdk::DragAction::COPY);
    let weak = view.downgrade();
    source.connect_prepare(move |_, _, _| {
        let view = weak.upgrade()?;
        view.imp().state.borrow().drag_armed?;
        let content = view.imp().drag_content.borrow();
        content.as_ref().and_then(|content| content(&view))
    });
    let weak = view.downgrade();
    source.connect_drag_begin(move |_, drag| {
        let Some(view) = weak.upgrade() else {
            return;
        };
        view.end_hover();
        view.imp().state.borrow_mut().narrow_on_release = None;
        let texture = {
            let state = view.imp().state.borrow();
            state
                .drag_armed
                .and_then(|index| state.tiles.get(&index)?.texture())
        };
        share::drag_icon(drag, texture);
    });
    let weak = view.downgrade();
    source.connect_drag_end(move |_, _, _| {
        if let Some(view) = weak.upgrade() {
            view.imp().state.borrow_mut().drag_armed = None;
        }
    });
    source
}

mod imp {
    use super::*;

    pub struct TimelineView {
        pub(super) hadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub(super) state: RefCell<State>,
        /// The library, for the hover card: none for files not in it.
        pub(super) source: RefCell<Option<Rc<dyn LibrarySource>>>,
        /// Where the thumbnails come from.
        pub(super) fetch: RefCell<Option<Thumbnails>>,
        pub(super) thumbnails: Rc<RefCell<ThumbnailCache>>,
        pub(super) hover_card: OnceCell<Rc<HoverCard>>,
        /// The height of the frosted header the timeline scrolls under.
        pub(super) top_inset: std::cell::Cell<f32>,
        /// The profiling clock, until every tile on screen shows its
        /// thumbnail: from startup, then from each change of style.
        pub(super) origin: std::cell::Cell<Option<glister_profiler::ProfileScope>>,
        /// Drawn over the tiles while a rubber band is dragged: tiles and
        /// headers go beneath it.
        pub(super) rubberband: OnceCell<gtk::Widget>,
        /// Whether a rubber band is scrolling the view.
        pub(super) autoscrolling: Cell<bool>,
        /// Plays the video under the pointer, for every timeline of the
        /// window.
        pub(super) preview: RefCell<Option<Rc<HoverPreview>>>,
        /// Whether its videos play under the pointer: not in the Trash.
        pub(super) plays_videos: Cell<bool>,
        /// What a drag of the selection offers, if anything.
        pub(super) drag_content: RefCell<Option<DragContent>>,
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
                fetch: RefCell::default(),
                thumbnails: Rc::default(),
                hover_card: OnceCell::new(),
                top_inset: std::cell::Cell::new(0.0),
                origin: std::cell::Cell::new(None),
                rubberband: OnceCell::new(),
                autoscrolling: Cell::new(false),
                preview: RefCell::default(),
                plays_videos: Cell::new(true),
                drag_content: RefCell::default(),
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
            // A grid of pictures, as GTK's own grid view, which a screen
            // reader can name (a generic widget cannot have a name).
            klass.set_accessible_role(gtk::AccessibleRole::Grid);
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
                    glib::subclass::Signal::builder("selection-changed").build(),
                    glib::subclass::Signal::builder("context-menu")
                        .param_types([f64::static_type(), f64::static_type()])
                        .build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            let view = self.obj();
            view.set_overflow(gtk::Overflow::Hidden);
            let _ = self.hover_card.set(HoverCard::new(&*view));
            let rubberband = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            rubberband.add_css_class("rubberband");
            rubberband.set_can_target(false);
            rubberband.set_child_visible(false);
            rubberband.set_parent(&*view);
            let _ = self.rubberband.set(rubberband.upcast());

            let motion = gtk::EventControllerMotion::new();
            let weak = view.downgrade();
            motion.connect_motion(move |_, x, y| {
                if let Some(view) = weak.upgrade() {
                    let pointer = (x as f32, y as f32);
                    // GTK may repeat the pointer's place as the content
                    // moves under it: that is no movement.
                    let moved =
                        view.imp().state.borrow_mut().pointer.replace(pointer) != Some(pointer);
                    view.update_hover();
                    if moved {
                        view.update_preview();
                    }
                }
            });
            let weak = view.downgrade();
            motion.connect_leave(move |_| {
                if let Some(view) = weak.upgrade() {
                    view.imp().state.borrow_mut().pointer = None;
                    view.end_hover();
                }
            });
            view.add_controller(motion);

            // A click selects; a double click opens, undoing its first
            // click's selection.
            view.set_focusable(true);
            let click = gtk::GestureClick::new();
            let weak = view.downgrade();
            click.connect_pressed(move |gesture, presses, x, y| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                view.grab_focus();
                match presses {
                    1 => {
                        let before = view.imp().state.borrow().selection.clone();
                        view.imp().state.borrow_mut().before_click = Some(before);
                        view.press_at(x as f32, y as f32, gesture.current_event_state());
                    }
                    2 => {
                        if let Some((index, _, _)) = view.index_at(x as f32, y as f32) {
                            gesture.set_state(gtk::EventSequenceState::Claimed);
                            let before = view.imp().state.borrow_mut().before_click.take();
                            if let Some(before) = before {
                                view.imp().state.borrow_mut().selection = before;
                                view.selection_changed();
                            }
                            view.activate_item(index);
                        }
                    }
                    _ => {}
                }
            });
            // A release near its press, however long held, selects the
            // picture pressed alone; a press that became a drag, or moved
            // as far as one would, or two, does not.
            let weak = view.downgrade();
            click.connect_released(move |_, presses, x, y| {
                let Some(view) = weak.upgrade() else {
                    return;
                };
                let pressed = view.imp().state.borrow_mut().narrow_on_release.take();
                if let Some((index, (start_x, start_y))) = pressed.filter(|_| presses == 1)
                    && !view.drag_check_threshold(
                        start_x as i32,
                        start_y as i32,
                        x as i32,
                        y as i32,
                    )
                {
                    view.narrow_to(index);
                }
            });
            let weak = view.downgrade();
            click.connect_cancel(move |_, _| {
                if let Some(view) = weak.upgrade() {
                    view.imp().state.borrow_mut().narrow_on_release = None;
                }
            });
            view.add_controller(click);
            view.add_controller(rubber_band_gesture(&view));
            view.add_controller(drag_out_source(&view));

            // A secondary click asks for the item's menu.
            let menu_click = gtk::GestureClick::new();
            menu_click.set_button(gdk::BUTTON_SECONDARY);
            let weak = view.downgrade();
            menu_click.connect_pressed(move |gesture, _, x, y| {
                if let Some(view) = weak.upgrade()
                    && view.menu_at(x as f32, y as f32)
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            });
            view.add_controller(menu_click);

            for scope in [Scope::Timeline, Scope::Menu] {
                let weak = view.downgrade();
                let keys = shortcuts::controller(scope, move |command| {
                    let Some(view) = weak.upgrade() else {
                        return false;
                    };
                    if let Command::Extend(step) = command {
                        return view.extend_selection(step);
                    }
                    let state = view.imp().state.borrow();
                    let Some(index) = state.hovered.or(state.current) else {
                        return false;
                    };
                    drop(state);
                    match command {
                        Command::Open => view.activate_item(index),
                        Command::ContextMenu => view.menu_on(index),
                        // The window's and the viewer's own.
                        _ => return false,
                    }
                    true
                });
                view.add_controller(keys);
            }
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
            if let Some(read) = state.labels_read.take() {
                read.abort();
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

        fn unmap(&self) {
            self.obj().end_hover();
            self.parent_unmap();
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let view = self.obj();
            let layout_changed = view.update_layout(width as f32);
            view.update_adjustments(width, height);
            let pending = self.state.borrow_mut().pending_reveal.take();
            if let Some(id) = pending {
                // The view is being allocated: it follows the scroll here.
                view.with_blocked_handler(|| view.reveal(id));
            }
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
                        // A rubber band keeps its start in the timeline.
                        view.update_band();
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

/// Where a view's thumbnails come from: the thumbnail of an item at an
/// edge, or why it has none.
pub type Thumbnails = Rc<dyn Fn(ItemId, u32) -> LocalFuture<Result<gdk::Texture, NoThumbnail>>>;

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
        let library = Rc::clone(&source);
        let view = Self::with_thumbnails(
            Rc::new(move |id, edge| library.thumbnail(id, edge)),
            top_inset,
            origin,
        );
        view.imp().source.replace(Some(source));
        view
    }

    /// A view whose thumbnails come from `thumbnails` instead of the
    /// library: files not in it yet, as a device's.
    pub fn with_thumbnails(
        thumbnails: Thumbnails,
        top_inset: f32,
        origin: Option<glister_profiler::ProfileScope>,
    ) -> Self {
        let view: Self = glib::Object::new();
        view.imp().fetch.replace(Some(thumbnails));
        view.imp().top_inset.set(top_inset);
        view.imp().origin.set(origin);
        view
    }

    /// Show `items`, newest first. When they replace others, the item at
    /// the top of the content stays there. If its time changed, as when its
    /// date was changed, it moves away and the next item that kept its time
    /// stays there instead: the view keeps the user's place.
    pub fn set_items(&self, items: Vec<TimelineItem>) {
        let started = Instant::now();
        let imp = self.imp();
        let top = self.vadjustment_value() + imp.top_inset.get();
        self.end_hover();
        let mut guard = imp.state.borrow_mut();
        let state = &mut *guard;
        // The anchor and its item's index, to find it among the new items.
        let anchored = state.layout.as_ref().and_then(|layout| {
            let anchor = layout.anchor_at(top)?;
            Some((anchor, anchor.item_index(&state.sections) as usize))
        });
        let new_places: HashMap<ItemId, (usize, LocalDateTime)> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id, (index, item.captured_at)))
            .collect();
        let old_items = &state.items;
        let kept_place = anchored.and_then(|(anchor, index)| {
            let from_anchor = old_items.get(index..)?;
            let index = from_anchor
                .iter()
                .find_map(|item| match new_places.get(&item.id) {
                    Some(&(index, time)) if time == item.captured_at => Some(index),
                    _ => None,
                })
                .or_else(|| Some(new_places.get(&from_anchor.first()?.id)?.0))?;
            Some((anchor, index))
        });
        state.release_all();
        state.current = None;
        state.aspects = items.iter().map(|item| item.aspect_ratio).collect();
        state.sections = state.grouping.sections(&items);
        state.pending_anchor =
            kept_place.map(|(anchor, index)| anchor.moved_to(index as u32, &state.sections));
        state.selection.retain(&items);
        state.imported.retain(|id| new_places.contains_key(id));
        state.no_thumbnail.clear();
        state.items = items;
        state.layout = None;
        glister_profiler::profile!(
            "timeline: {} items in {} sections grouped in {:.2}ms",
            state.items.len(),
            state.sections.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        drop(guard);
        self.queue_allocate();
        self.emit_by_name::<()>("selection-changed", &[]);
    }

    /// Plays the video under the pointer with `preview`, which the
    /// window's timelines share.
    pub fn set_hover_preview(&self, preview: &Rc<HoverPreview>) {
        self.imp().preview.replace(Some(Rc::clone(preview)));
    }

    /// Whether videos play under the pointer: not the Trash's.
    pub fn set_plays_videos(&self, plays: bool) {
        self.imp().plays_videos.set(plays);
        if !plays {
            self.stop_preview();
        }
    }

    /// Gathers the items by month, the default, or by import.
    pub fn set_grouping(&self, grouping: Grouping) {
        let mut state = self.imp().state.borrow_mut();
        if state.grouping == grouping {
            return;
        }
        state.grouping = grouping;
        let items = std::mem::take(&mut state.items);
        drop(state);
        self.set_items(items);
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

    /// How much of the world the hover card's map of a picture's place
    /// shows.
    pub fn set_place_map(&self, shown: PlaceMap) {
        if let Some(card) = self.imp().hover_card.get() {
            card.set_place_map(shown);
        }
    }

    /// Shows the pictures' tags, their places, both or neither over the
    /// tiles. A view of files not in the library shows none.
    pub fn set_labels(&self, labels: GridLabels) {
        let mut state = self.imp().state.borrow_mut();
        let state = &mut *state;
        if state.labels == labels {
            return;
        }
        state.labels = labels;
        if !labels.any() {
            state.labelled.clear();
            if let Some(read) = state.labels_read.take() {
                read.abort();
            }
        }
        for tile in state.tiles.values() {
            let known = tile.id().and_then(|id| state.labelled.get(&id));
            TileLabels::show(known, labels, tile);
        }
        self.queue_allocate();
    }

    /// Tags or places changed in the library: the tiles in view keep
    /// their labels until they are read again, at once.
    pub fn labels_changed(&self) {
        let mut state = self.imp().state.borrow_mut();
        if !state.labels.any() {
            return;
        }
        state.labelled.clear();
        // Its answer may be from before the change.
        if let Some(read) = state.labels_read.take() {
            read.abort();
        }
        drop(state);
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
    /// `offset`, if the view is by month.
    pub fn month_at(&self, offset: f32) -> Option<(i32, u32)> {
        let state = self.imp().state.borrow();
        let section = state
            .layout
            .as_ref()?
            .section_at(offset + self.imp().top_inset.get())?;
        match state.sections.get(section as usize)?.key {
            SectionKey::Month { year, month } => Some((year, month)),
            SectionKey::Import(_) | SectionKey::Largest | SectionKey::MostAlike => None,
        }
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

    /// Where the source expected the original of `id`, if it last found
    /// it missing.
    pub fn missing_original(&self, id: ItemId) -> Option<PathBuf> {
        self.imp().state.borrow().missing.get(&id).cloned()
    }

    /// Asks again for the thumbnails the source had none for, those of
    /// the tiles in view first: a file put back since then shows. Costs
    /// nothing when every thumbnail came.
    pub fn ask_again(&self) {
        let mut state = self.imp().state.borrow_mut();
        if state.no_thumbnail.is_empty() {
            return;
        }
        let none = std::mem::take(&mut state.no_thumbnail);
        for tile in state.tiles.values() {
            if tile.id().is_some_and(|id| none.contains(&id)) {
                tile.want(tile.edge());
            }
        }
        drop(state);
        self.queue_allocate();
    }

    /// Scrolls the tile of `id` into the middle of the view, unless it is
    /// in view already; once the items are laid out, if they are not yet.
    pub fn reveal(&self, id: ItemId) {
        let imp = self.imp();
        let mut state = imp.state.borrow_mut();
        if state.layout.is_none() {
            state.pending_reveal = Some(id);
            return;
        }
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

    /// Lay out the rows in view. Three steps, so that no widget is hidden
    /// while the state is borrowed: hiding the tile under the pointer, or
    /// a part of it, makes GTK tell the view at once that the pointer
    /// left, and that handler changes the state. The widgets no longer in
    /// view become spares; the spares are hidden; the rows in view are
    /// placed, from spares hidden by then.
    fn place_children(&self, height: f32) {
        let in_view = self.recycle_rows(height);
        let spares: Vec<gtk::Widget> = {
            let state = self.imp().state.borrow();
            let tiles = state.spare_tiles.iter().map(|tile| tile.clone().upcast());
            let headers = state
                .spare_headers
                .iter()
                .map(|header| header.row.clone().upcast());
            tiles
                .chain(headers)
                .filter(|widget: &gtk::Widget| widget.is_child_visible())
                .collect()
        };
        for widget in spares {
            widget.set_child_visible(false);
        }
        if in_view {
            self.place_rows(height);
        }
    }

    /// Makes spares of the tiles and headers no longer in view. Returns
    /// whether any row is in view.
    fn recycle_rows(&self, height: f32) -> bool {
        let imp = self.imp();
        let offset = self.offset();
        let mut state = imp.state.borrow_mut();
        let state = &mut *state;
        if offset != state.last_offset {
            state.scrolling_up = offset < state.last_offset;
            state.last_offset = offset;
        }
        if let Some(rubberband) = imp.rubberband.get() {
            rubberband.set_child_visible(state.band.is_some());
            if let Some(band) = &state.band {
                allocate_rect(rubberband, &band.rect, offset);
            }
        }
        let Some(layout) = state.layout.as_ref() else {
            state.release_all();
            return false;
        };
        let rows =
            &layout.rows()[layout.rows_between(offset - OVERSCAN, offset + height + OVERSCAN)];
        let (Some(first_row), Some(last_row)) = (rows.first(), rows.last()) else {
            state.release_all();
            return false;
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
        let preview = imp.preview.borrow();
        state.tiles.retain(|index, tile| {
            let keep = items.contains(index);
            if !keep {
                if let Some(preview) = preview.as_ref() {
                    preview.release(tile);
                }
                spare_tiles.push(tile.clone());
            }
            keep
        });
        drop(preview);
        let spare_headers = &mut state.spare_headers;
        state.headers.retain(|index, header| {
            let keep = headings.contains(index);
            if !keep {
                spare_headers.push(header.clone());
            }
            keep
        });

        true
    }

    /// Makes and places the widgets of the rows in view, and asks for
    /// their thumbnails.
    fn place_rows(&self, height: f32) {
        let imp = self.imp();
        let scale = self.scale_factor() as f32;
        let offset = self.offset();
        let mut state = imp.state.borrow_mut();
        let state = &mut *state;
        let Some(layout) = state.layout.as_ref() else {
            return;
        };
        let rows =
            &layout.rows()[layout.rows_between(offset - OVERSCAN, offset + height + OVERSCAN)];
        let style = state.style;
        // Thumbnails forgotten since (a photo turned, thumbnails rebuilt):
        // the tiles ask again, even for the items they show already, and
        // what was asked before is not waited for, as it may show the
        // picture as it was.
        let generation = thumbnails::generation();
        if state.generation != generation {
            state.generation = generation;
            for (_, request) in state.requests.drain() {
                request.task.abort();
            }
            for tile in state.tiles.values() {
                tile.want(0);
            }
            state.no_thumbnail.clear();
        }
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
                                tile.insert_before(self, imp.rubberband.get());
                                tile
                            });
                            tile.set_child_visible(true);
                            tile.bind(item, style);
                            tile.set_missing(state.missing.contains_key(&item.id));
                            if state.labels.any() {
                                let labels = state.labelled.get(&item.id);
                                TileLabels::show(labels, state.labels, &tile);
                            }
                            tile
                        });
                        tile.set_selected(state.selection.contains(item.id));
                        tile.set_imported(state.imported.contains(&item.id));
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
        if state.labels.any() {
            self.read_labels(state);
        }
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
        let Some(fetch) = imp.fetch.borrow().clone() else {
            return;
        };
        for ((id, edge), index) in wanted {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                state.requests.entry((id, edge))
            {
                let thumbnail = fetch(id, edge);
                let view = self.downgrade();
                let task = glib::spawn_future_local(async move {
                    let thumbnail = thumbnail.await;
                    // Asked before the thumbnails were forgotten: it may
                    // show the picture as it was.
                    if thumbnails::generation() != generation {
                        return;
                    }
                    if let Some(view) = view.upgrade() {
                        view.thumbnail_arrived(id, edge, thumbnail);
                    }
                });
                entry.insert(Request { index, task });
            }
        }
    }

    /// Keep the thumbnail of `id` at `edge`, and show it on its tile if
    /// that still wants it; or why there is none.
    fn thumbnail_arrived(
        &self,
        id: ItemId,
        edge: u32,
        thumbnail: Result<gdk::Texture, NoThumbnail>,
    ) {
        let imp = self.imp();
        let mut state = imp.state.borrow_mut();
        match &thumbnail {
            Ok(texture) => {
                imp.thumbnails
                    .borrow_mut()
                    .insert(id, edge, texture.clone());
                state.missing.remove(&id);
            }
            Err(why) => {
                state.no_thumbnail.insert(id);
                if let NoThumbnail::Missing(path) = why {
                    state.missing.insert(id, path.clone());
                } else {
                    state.missing.remove(&id);
                }
            }
        }
        let Some(request) = state.requests.remove(&(id, edge)) else {
            return;
        };
        if let Some(tile) = state.tiles.get(&request.index)
            && tile.id() == Some(id)
            && tile.edge() == edge
        {
            tile.set_missing(state.missing.contains_key(&id));
            tile.show_thumbnail(thumbnail.ok());
        }
        self.mark_screen_complete(&state);
    }

    /// Reads the labels of the tiles in view that have none yet, all in
    /// one read. One read at a time: the tiles bound meanwhile are read
    /// for once it answers.
    fn read_labels(&self, state: &mut State) {
        if state.labels_read.is_some() {
            return;
        }
        let Some(source) = self.imp().source.borrow().clone() else {
            return;
        };
        let ids: Vec<ItemId> = state
            .tiles
            .values()
            .filter_map(Tile::id)
            .filter(|id| !state.labelled.contains_key(id))
            .collect();
        if ids.is_empty() {
            return;
        }
        let started = Instant::now();
        let read = source.labels(ids.clone());
        let view = self.downgrade();
        state.labels_read = Some(glib::spawn_future_local(async move {
            let labels = read.await;
            if let Some(view) = view.upgrade() {
                view.labels_arrived(&ids, labels, started);
            }
        }));
    }

    /// Keeps the labels read for the items `asked` and shows them on
    /// their tiles; forgets those of the tiles no longer in view.
    fn labels_arrived(
        &self,
        asked: &[ItemId],
        labels: Result<Vec<ItemLabels>, String>,
        started: Instant,
    ) {
        let mut state = self.imp().state.borrow_mut();
        let state = &mut *state;
        state.labels_read = None;
        let labels = match labels {
            Ok(labels) => labels,
            // Asked again when the tiles are next placed.
            Err(error) => {
                eprintln!("glister: {error}");
                return;
            }
        };
        if !state.labels.any() {
            return;
        }
        let in_view: HashSet<ItemId> = state.tiles.values().filter_map(Tile::id).collect();
        state.labelled.retain(|id, _| in_view.contains(id));
        let wanted = |id: &ItemId| in_view.contains(id);
        for id in asked.iter().copied().filter(wanted) {
            state.labelled.insert(id, TileLabels::default());
        }
        for labels in labels.into_iter().filter(|labels| wanted(&labels.id)) {
            let tags = (!labels.tags.is_empty()).then(|| labels.tags.join(", "));
            let place = labels.place;
            state.labelled.insert(labels.id, TileLabels { place, tags });
        }
        for tile in state.tiles.values() {
            if let Some(labels) = tile.id().and_then(|id| state.labelled.get(&id)) {
                TileLabels::show(Some(labels), state.labels, tile);
            }
        }
        glister_profiler::profile!(
            "labels: {} items read in {:.2}ms",
            asked.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.read_labels(state);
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

    /// The scroll offset, snapped as the tiles are placed.
    fn offset(&self) -> f32 {
        snapped(
            self.imp()
                .vadjustment
                .borrow()
                .as_ref()
                .map_or(0.0, |adjustment| adjustment.value()),
            self.scale_factor() as f32,
        )
    }

    /// The index and box of the item at (`x`, `y`) in the view, and the
    /// scroll offset the box is relative to.
    fn index_at(&self, x: f32, y: f32) -> Option<(u32, Rect, f32)> {
        let offset = self.offset();
        let state = self.imp().state.borrow();
        let (index, rect) =
            state
                .layout
                .as_ref()?
                .item_at(x - SIDE_PADDING, y + offset, &state.aspects)?;
        Some((index, rect, offset))
    }

    /// The month whose header is at height `y` in the view, if any.
    fn header_at(&self, y: f32) -> Option<u32> {
        let offset = self.offset();
        self.imp()
            .state
            .borrow()
            .layout
            .as_ref()?
            .header_at(y + offset)
    }

    /// Shows the card of the item under the pointer if it is selected,
    /// once the pointer rests there; else none.
    fn update_hover(&self) {
        let imp = self.imp();
        let pointer = imp.state.borrow().pointer;
        let Some((index, rect, offset)) = pointer.and_then(|(x, y)| self.index_at(x, y)) else {
            self.end_hover();
            return;
        };
        let Some(card) = imp.hover_card.get() else {
            return;
        };
        let mut state = imp.state.borrow_mut();
        state.hovered = Some(index);
        let item = &state.items[index as usize];
        if state.band.is_some() || !state.selection.contains(item.id) {
            drop(state);
            card.dismiss();
            return;
        }
        if card.item() == Some(item.id) {
            return;
        }
        let item = item.clone();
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
        if let Some(source) = imp.source.borrow().clone() {
            card.schedule(source, item, target);
        }
    }

    fn end_hover(&self) {
        let imp = self.imp();
        imp.state.borrow_mut().hovered = None;
        if let Some(card) = imp.hover_card.get() {
            card.dismiss();
        }
        self.stop_preview();
    }

    /// The pointer moved: the video under it plays once it rests there,
    /// and any other stops.
    fn update_preview(&self) {
        let Some(preview) = self.imp().preview.borrow().clone() else {
            return;
        };
        match self.video_under_pointer() {
            Some((id, tile)) => preview.rest_on(id, &tile),
            None => preview.leave(self),
        }
    }

    /// The video under the pointer, and its tile, if it can play there:
    /// its original is there, and no rubber band is dragged.
    fn video_under_pointer(&self) -> Option<(ItemId, Tile)> {
        let imp = self.imp();
        let (x, y) = imp.state.borrow().pointer?;
        if !imp.plays_videos.get() {
            return None;
        }
        let (index, _, _) = self.index_at(x, y)?;
        let state = imp.state.borrow();
        let item = state.items.get(index as usize)?;
        let playable = matches!(item.kind, MediaKind::Video { .. })
            && state.band.is_none()
            && !state.missing.contains_key(&item.id);
        let tile = state.tiles.get(&index).filter(|_| playable)?;
        Some((item.id, tile.clone()))
    }

    /// Stops the video playing in one of the view's tiles, if any.
    fn stop_preview(&self) {
        if let Some(preview) = self.imp().preview.borrow().clone() {
            preview.leave(self);
        }
    }

    /// What a drag of the selection out of the view offers: `content`
    /// makes it as the drag starts, or refuses it.
    pub fn set_drag_content(
        &self,
        content: impl Fn(&Self) -> Option<gdk::ContentProvider> + 'static,
    ) {
        self.imp().drag_content.replace(Some(Box::new(content)));
    }

    /// A single press of the primary button at (`x`, `y`) with
    /// `modifiers`. On a selected picture without Ctrl or Shift, it may
    /// start a drag of the selection: the click's selection waits for the
    /// release. Anything else selects at once ([`Self::select_at`]).
    fn press_at(&self, x: f32, y: f32, modifiers: gdk::ModifierType) {
        let plain =
            !modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
        let index = self.index_at(x, y).map(|(index, _, _)| index);
        let mut state = self.imp().state.borrow_mut();
        let on_selected = index.filter(|&index| {
            state
                .items
                .get(index as usize)
                .is_some_and(|item| state.selection.contains(item.id))
        });
        let armed = on_selected.filter(|_| plain);
        state.drag_armed = armed;
        state.narrow_on_release = armed.map(|index| (index, (x, y)));
        if armed.is_some() {
            state.current = armed;
            return;
        }
        drop(state);
        self.select_at(x, y, modifiers);
    }

    /// A click released on the item at `index`, with no drag: it alone is
    /// selected, or, if it already was, none.
    fn narrow_to(&self, index: u32) {
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        state.selection.click(&state.items, index);
        drop(guard);
        self.selection_changed();
    }

    /// A press of the primary button at (`x`, `y`) with `modifiers`: on a
    /// tile, selects it alone, toggles it with Ctrl, or selects up to it
    /// from the anchor with Shift (adding with Ctrl too); on a month's
    /// header, selects the month, or adds it with Ctrl.
    pub(crate) fn select_at(&self, x: f32, y: f32, modifiers: gdk::ModifierType) {
        let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let index = self.index_at(x, y).map(|(index, _, _)| index);
        let header = self.header_at(y);
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        if let Some(index) = index {
            state.current = Some(index);
            match (shift, ctrl) {
                (true, add) => state.selection.select_to(&state.items, index, add),
                (false, true) => state.selection.toggle(&state.items, index),
                (false, false) => state.selection.click(&state.items, index),
            }
        } else if let Some(section) = header.and_then(|header| state.sections.get(header as usize))
        {
            // The month's range ends at its last item: the keyboard
            // extends it from there.
            state.current = section.items().next_back();
            state
                .selection
                .select_group(&state.items, section.items(), ctrl);
        } else {
            return;
        }
        drop(guard);
        self.selection_changed();
    }

    /// Shift with a key that moves: the selection becomes the items from
    /// its anchor to where `step` lands from the item last clicked or
    /// reached, which comes into view. Stepping back towards the anchor
    /// shrinks it. Whether there was an item to step from.
    fn extend_selection(&self, step: Step) -> bool {
        let started = Instant::now();
        let imp = self.imp();
        let Some(adjustment) = imp.vadjustment.borrow().clone() else {
            return false;
        };
        let (value, page) = (adjustment.value() as f32, adjustment.page_size() as f32);
        let top_inset = imp.top_inset.get();
        let mut guard = imp.state.borrow_mut();
        let state = &mut *guard;
        let Some(to) = state.current.and_then(|from| {
            state
                .layout
                .as_ref()?
                .step_from(from, step, page - top_inset, &state.aspects)
        }) else {
            return false;
        };
        state.current = Some(to);
        state.selection.select_to(&state.items, to, false);
        let rect = self.tile_rect(state, to);
        drop(guard);
        // No further than it takes to show the whole tile: below the
        // window's header, with room for its month's above it.
        if let Some(rect) = rect {
            if rect.y < value + top_inset {
                adjustment.set_value(f64::from(rect.y - top_inset - HEADER_HEIGHT));
            } else if rect.y + rect.height > value + page {
                adjustment.set_value(f64::from(rect.y + rect.height + TILE_GAP - page));
            }
        }
        self.selection_changed();
        glister_profiler::profile!(
            "selection: extended by the keyboard in {:.2}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        true
    }

    /// A secondary click at (`x`, `y`): over an item, selects it alone
    /// unless it is selected, and asks for the selection's menu there.
    /// Whether it was over an item.
    fn menu_at(&self, x: f32, y: f32) -> bool {
        let Some((index, _, _)) = self.index_at(x, y) else {
            return false;
        };
        self.grab_focus();
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        state.current = Some(index);
        let id = state.items[index as usize].id;
        let changed = !state.selection.contains(id);
        if changed {
            state.selection.select_only(&state.items, index);
        }
        drop(guard);
        if changed {
            self.selection_changed();
        }
        self.emit_by_name::<()>("context-menu", &[&f64::from(x), &f64::from(y)]);
        true
    }

    /// The menu key or Shift+F10: the menu of the item at `index`, from
    /// the middle of its tile, scrolled into view.
    fn menu_on(&self, index: u32) {
        let Some(id) = self
            .imp()
            .state
            .borrow()
            .items
            .get(index as usize)
            .map(|item| item.id)
        else {
            return;
        };
        self.reveal(id);
        let state = self.imp().state.borrow();
        let Some(rect) = self.tile_rect(&state, index) else {
            return;
        };
        drop(state);
        let x = rect.x + SIDE_PADDING + rect.width / 2.0;
        let y = rect.y - self.offset() + rect.height / 2.0;
        self.menu_at(x, y);
    }

    /// Shows the item `id` imported: a file an import put in the library.
    pub fn show_imported(&self, id: ItemId) {
        let mut state = self.imp().state.borrow_mut();
        if !state.imported.insert(id) {
            return;
        }
        for (index, tile) in &state.tiles {
            if state.items.get(*index as usize).map(|item| item.id) == Some(id) {
                tile.set_imported(true);
            }
        }
    }

    /// Selects every item.
    pub fn select_all(&self) {
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        state.selection.select_all(&state.items);
        drop(guard);
        self.selection_changed();
    }

    /// Selects the item `id` alone: whether the view holds it.
    pub fn select_only(&self, id: ItemId) -> bool {
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        let Some(index) = state.items.iter().position(|item| item.id == id) else {
            return false;
        };
        state.selection.select_only(&state.items, index as u32);
        state.current = Some(index as u32);
        drop(guard);
        self.selection_changed();
        true
    }

    /// Clears the selection. Whether anything was selected.
    pub fn clear_selection(&self) -> bool {
        let mut state = self.imp().state.borrow_mut();
        if state.selection.is_empty() {
            return false;
        }
        state.selection.clear();
        drop(state);
        self.selection_changed();
        true
    }

    /// How many items are selected.
    pub fn selection_count(&self) -> usize {
        self.imp().state.borrow().selection.len()
    }

    /// How many items the view shows.
    pub fn item_count(&self) -> usize {
        self.imp().state.borrow().items.len()
    }

    /// The selected items, in timeline order.
    pub fn selected_items(&self) -> Vec<TimelineItem> {
        let state = self.imp().state.borrow();
        state
            .items
            .iter()
            .filter(|item| state.selection.contains(item.id))
            .cloned()
            .collect()
    }

    /// The selected item and its index, while exactly one is selected.
    pub fn single_selected(&self) -> Option<(u32, TimelineItem)> {
        let state = self.imp().state.borrow();
        let id = state.selection.single()?;
        let index = state.items.iter().position(|item| item.id == id)?;
        Some((index as u32, state.items[index].clone()))
    }

    /// Whether the item `id` is selected.
    pub fn is_selected(&self, id: ItemId) -> bool {
        self.imp().state.borrow().selection.contains(id)
    }

    /// How many of the selected items are in `missing`, or found missing
    /// by the view.
    pub fn selected_missing(&self, missing: &HashSet<ItemId>) -> usize {
        let state = self.imp().state.borrow();
        if missing.is_empty() && state.missing.is_empty() {
            return 0;
        }
        state
            .items
            .iter()
            .filter(|item| {
                (missing.contains(&item.id) || state.missing.contains_key(&item.id))
                    && state.selection.contains(item.id)
            })
            .count()
    }

    /// How many of the selected items are photos.
    pub fn selected_photos(&self) -> usize {
        let state = self.imp().state.borrow();
        state
            .items
            .iter()
            .filter(|item| item.kind == MediaKind::Photo && state.selection.contains(item.id))
            .count()
    }

    /// How many of the selected items are favourites.
    pub fn selected_favourites(&self) -> usize {
        let state = self.imp().state.borrow();
        state
            .items
            .iter()
            .filter(|item| item.favourite && state.selection.contains(item.id))
            .count()
    }

    /// How many of the selected items are hidden.
    pub fn selected_hidden(&self) -> usize {
        let state = self.imp().state.borrow();
        state
            .items
            .iter()
            .filter(|item| item.hidden && state.selection.contains(item.id))
            .count()
    }

    /// The items `ids` are now favourites, or no longer: their tiles show
    /// it at once, without a new layout.
    pub fn set_favourite(&self, ids: &HashSet<ItemId>, favourite: bool) {
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        for item in &mut state.items {
            if ids.contains(&item.id) {
                item.favourite = favourite;
            }
        }
        for tile in state.tiles.values() {
            if tile.id().is_some_and(|id| ids.contains(&id)) {
                tile.set_favourite(favourite);
            }
        }
    }

    /// `callback` runs whenever the selection changes.
    pub fn connect_selection_changed(&self, callback: impl Fn(&Self) + 'static) {
        self.connect_local("selection-changed", false, move |values| {
            if let Some(view) = values.first().and_then(|value| value.get::<Self>().ok()) {
                callback(&view);
            }
            None
        });
    }

    /// `callback` gets where, in the view, the selection's menu is asked
    /// for: a secondary click, the menu key or Shift+F10 on an item.
    pub fn connect_context_menu(&self, callback: impl Fn(&Self, f64, f64) + 'static) {
        self.connect_local("context-menu", false, move |values| {
            if let (Some(view), Some(x), Some(y)) = (
                values.first().and_then(|value| value.get::<Self>().ok()),
                values.get(1).and_then(|value| value.get::<f64>().ok()),
                values.get(2).and_then(|value| value.get::<f64>().ok()),
            ) {
                callback(&view, x, y);
            }
            None
        });
    }

    /// The tiles show the selection, the card follows it, and the window
    /// hears of it.
    /// Under --profile, how long that takes, but while a band is dragged.
    fn selection_changed(&self) {
        let started = Instant::now();
        let state = self.imp().state.borrow();
        for (index, tile) in &state.tiles {
            if let Some(item) = state.items.get(*index as usize) {
                tile.set_selected(state.selection.contains(item.id));
            }
        }
        let (count, banding) = (state.selection.len(), state.band.is_some());
        drop(state);
        self.update_hover();
        self.emit_by_name::<()>("selection-changed", &[]);
        if !banding {
            glister_profiler::profile!(
                "selection: {count} selected, shown in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// A rubber band starts at (`x`, `y`) in the view, adding to the
    /// selection when `add`, else replacing it.
    pub(crate) fn begin_band(&self, (x, y): (f32, f32), add: bool) {
        let start = (x - SIDE_PADDING, y + self.offset());
        let mut state = self.imp().state.borrow_mut();
        state.selection.begin_band(add);
        state.band = Some(Band {
            start,
            pointer: (x, y),
            rect: Rect::from_corners(start, start),
        });
        drop(state);
        self.end_hover();
    }

    /// The rubber band's pointer moved to (`x`, `y`) in the view.
    pub(crate) fn drag_band(&self, pointer: (f32, f32)) {
        if let Some(band) = self.imp().state.borrow_mut().band.as_mut() {
            band.pointer = pointer;
        }
        self.update_band();
        self.autoscroll();
    }

    /// Selects what the rubber band covers, from its start in the
    /// timeline to the pointer at the current scroll offset.
    fn update_band(&self) {
        let offset = self.offset();
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        let (Some(band), Some(layout)) = (state.band.as_mut(), state.layout.as_ref()) else {
            return;
        };
        let pointer = (band.pointer.0 - SIDE_PADDING, band.pointer.1 + offset);
        band.rect = Rect::from_corners(band.start, pointer);
        let covered = layout.items_in(band.rect, &state.aspects);
        state.selection.set_band(&state.items, covered);
        drop(guard);
        self.selection_changed();
        self.queue_allocate();
    }

    /// The rubber band is released: what it covers is selected.
    pub(crate) fn end_band(&self) {
        let mut state = self.imp().state.borrow_mut();
        state.band = None;
        state.selection.end_band();
        drop(state);
        self.selection_changed();
        self.queue_allocate();
    }

    /// How fast a rubber band whose pointer is at `y` in the view scrolls
    /// it, in pixels per second: up near the top, below the frosted
    /// header, down near the bottom.
    fn autoscroll_speed(&self, y: f32) -> f32 {
        let top = self.imp().top_inset.get() + AUTOSCROLL_EDGE;
        let bottom = self.height() as f32 - AUTOSCROLL_EDGE;
        let depth = if y < top {
            -(top - y)
        } else if y > bottom {
            y - bottom
        } else {
            return 0.0;
        };
        (depth / AUTOSCROLL_EDGE).clamp(-1.0, 1.0) * AUTOSCROLL_SPEED
    }

    /// Scrolls the view, frame by frame, while a rubber band's pointer is
    /// near its top or bottom edge.
    fn autoscroll(&self) {
        let imp = self.imp();
        let Some(band) = imp.state.borrow().band else {
            return;
        };
        if imp.autoscrolling.get() || self.autoscroll_speed(band.pointer.1) == 0.0 {
            return;
        }
        imp.autoscrolling.set(true);
        let last_frame = Cell::new(None::<i64>);
        self.add_tick_callback(move |view, clock| {
            let imp = view.imp();
            let band = imp.state.borrow().band;
            let speed = band.map_or(0.0, |band| view.autoscroll_speed(band.pointer.1));
            let adjustment = imp.vadjustment.borrow().clone();
            let (Some(adjustment), true) = (adjustment, speed != 0.0) else {
                imp.autoscrolling.set(false);
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            if let Some(last) = last_frame.replace(Some(now)) {
                let seconds = (now - last) as f32 / 1e6;
                let value = adjustment.value() + f64::from(speed * seconds);
                adjustment.set_value(value.clamp(0.0, adjustment.upper() - adjustment.page_size()));
            }
            glib::ControlFlow::Continue
        });
    }
}
