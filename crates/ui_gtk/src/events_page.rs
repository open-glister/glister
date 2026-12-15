// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Events page: every event as a card, the newest first, under the
//! heading of its year. A card shows the event's cover, its name, or its
//! date for an event never named (as Shotwell shows it), and how many
//! photos and videos it holds; a click opens them ([`EventsPage::connect_open`]).
//!
//! A library holds thousands of events, so only the cards in view have
//! widgets. The page lays every row out at its width, as geometry alone
//! ([`Grid`]): as many cards to a row as fit, each year's events from a
//! row of their own under the year's heading. It places cards and headings
//! for the rows in view only, plus a margin, and the focused card's row;
//! a card scrolled out shows an event scrolled in. A width that changes
//! how many cards a row holds lays the rows out again while the window is
//! laid out, so the frame drawn at that width shows them. A card asks the
//! source for its cover's thumbnail when it shows an event, keeps the
//! recent ones, and drops the request when it scrolls away.
//!
//! Moving the pointer across a cover skims the event, as iPhoto did: its
//! left edge shows the event's first picture, its right edge the last. The
//! event's items are read once, when the pointer enters, and a picture
//! comes through the same thumbnails as the covers; the one shown stays
//! until the next arrives, and the cover comes back when the pointer
//! leaves.
//!
//! Cards are selected as pictures are in a timeline: Ctrl+click selects
//! or deselects one, Shift+click the cards from the last one clicked so
//! (with Ctrl, adding them), while a plain click opens the event. With
//! cards selected, the header shows their count, a button that clears
//! the selection, as Esc does, and "Merge" for two or more
//! ([`EventsPage::header_items`]); the main window merges them.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::OnceLock,
    time::Instant,
};

use gtk::{gdk, gio, glib, prelude::*, subclass::prelude::*};

use crate::{
    format,
    header_actions::HeaderItem,
    source::{Event, EventId, ItemId, LibrarySource},
    thumbnails::{self, ThumbnailCache},
};

/// The narrowest a card gets before a row holds one fewer, as the mockup's
/// `minmax(190px, 1fr)`.
const CARD_MIN_WIDTH: i32 = 190;
/// Space between two cards, and between two rows.
const CARD_GAP: i32 = 14;
/// Space at either side of the rows.
const SIDE_PADDING: i32 = 24;
/// Space under the last row, past its own gap.
const BOTTOM_PADDING: i32 = 24;
/// How far past the view cards are placed: their covers are asked for
/// before they scroll in, and the keyboard reaches them.
const OVERSCAN: i32 = 320;
/// A layout taking at least this long is reported under --profile.
const SLOW_LAYOUT_MS: f64 = 1.0;
/// The page's action group: `events.select` selects a card, with the
/// modifiers of its click.
const ACTIONS: &str = "events";
/// A cover's width over its height.
const COVER_RATIO: f32 = 4.0 / 3.0;
/// How much decoded cover memory the page keeps, so that scrolling back
/// shows them at once: a few screens of the largest covers.
const CACHE_BYTES: usize = 64 * 1024 * 1024;

/// A row of cards: `len` events from the `first`, the first row of a year
/// under its heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    /// The year, and how many events it has, on the first row of a year.
    heading: Option<(i32, usize)>,
    first: usize,
    len: usize,
}

/// `events`, newest first, as rows of at most `columns` cards: a year's
/// events start a row of their own.
fn rows(events: &[Event], columns: usize) -> Vec<Row> {
    let columns = columns.max(1);
    let mut rows = Vec::with_capacity(events.len() / columns + 1);
    let mut start = 0;
    while start < events.len() {
        let year = events[start].start.civil().year;
        let end = events[start..]
            .iter()
            .position(|event| event.start.civil().year != year)
            .map_or(events.len(), |offset| start + offset);
        let mut first = start;
        while first < end {
            let len = columns.min(end - first);
            rows.push(Row {
                heading: (first == start).then_some((year, end - start)),
                first,
                len,
            });
            first += len;
        }
        start = end;
    }
    rows
}

/// How many cards a row `width` wide holds.
fn columns_for(width: i32) -> usize {
    let room = width - 2 * SIDE_PADDING + CARD_GAP;
    (room / (CARD_MIN_WIDTH + CARD_GAP)).max(1) as usize
}

/// How wide each card is, `columns` to a row `width` wide.
fn card_width(width: i32, columns: usize) -> i32 {
    let columns = columns.max(1) as i32;
    ((width - 2 * SIDE_PADDING - (columns - 1) * CARD_GAP) / columns).max(1)
}

/// The thumbnail size the covers need, `columns` to a row `width` wide,
/// at `scale` device pixels per pixel. The picture covers a 4:3 frame: a
/// portrait picture's shorter edge spans its width.
fn cover_edge(width: i32, columns: usize, scale: i32) -> u32 {
    thumbnails::edge_for(card_width(width, columns) as f32 * COVER_RATIO * scale as f32)
}

/// Where every row goes at a width, from the top of the page: the rows
/// start under the header's inset, a year's first under its heading.
struct Grid {
    width: i32,
    rows: Vec<Row>,
    /// The top of each row, its heading's if it has one.
    tops: Vec<i32>,
    /// Every card's width and height.
    card: (i32, i32),
    /// A heading's height.
    heading: i32,
    height: i32,
}

impl Grid {
    /// `events` as rows `width` wide under `top`, with cards as tall as
    /// `card_height` says for their width and headings `heading` tall.
    fn new(
        events: &[Event],
        width: i32,
        top: i32,
        card_height: impl FnOnce(i32) -> i32,
        heading: i32,
    ) -> Self {
        let columns = columns_for(width);
        let card_width = card_width(width, columns);
        let card = (card_width, card_height(card_width));
        let rows = rows(events, columns);
        let mut tops = Vec::with_capacity(rows.len());
        let mut y = top;
        for row in &rows {
            tops.push(y);
            let heading = if row.heading.is_some() { heading } else { 0 };
            y += heading + card.1 + CARD_GAP;
        }
        Self {
            width,
            rows,
            tops,
            card,
            heading,
            height: y + BOTTOM_PADDING,
        }
    }

    /// The rows that show between `from` and `to` from the top of the
    /// page: each reaches down to the next one's top.
    fn rows_between(&self, from: i32, to: i32) -> Range<usize> {
        let start = self
            .tops
            .get(1..)
            .map_or(0, |nexts| nexts.partition_point(|&next| next <= from));
        let end = self.tops.partition_point(|&top| top < to);
        start..end.max(start)
    }

    /// How tall `row` is, down to the next one's top.
    fn row_height(&self, row: usize) -> i32 {
        let next = self.tops.get(row + 1).copied();
        next.unwrap_or(self.height - BOTTOM_PADDING) - self.tops[row]
    }

    /// The row that holds the event at `index`.
    fn row_of(&self, index: usize) -> Option<usize> {
        let row = self
            .rows
            .partition_point(|row| row.first + row.len <= index);
        (row < self.rows.len()).then_some(row)
    }

    /// Where the cards of `row` go: their left edges, and their top.
    fn cards_of(&self, row: usize) -> (impl Iterator<Item = i32> + use<>, i32) {
        let heading = if self.rows[row].heading.is_some() {
            self.heading
        } else {
            0
        };
        let step = self.card.0 + CARD_GAP;
        let lefts = (0..self.rows[row].len as i32).map(move |index| SIDE_PADDING + index * step);
        (lefts, self.tops[row] + heading)
    }
}

/// Where the view stands among the events: the first event of the row
/// at its top, under the header, and how far down that row its top is,
/// from 0 to 1. A layout at another width keeps it there.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    event: EventId,
    into: f64,
}

/// The card's title: the event's name, or its date.
pub fn event_title(event: &Event) -> String {
    event
        .name
        .clone()
        .unwrap_or_else(|| format::short_date(event.start.civil()))
}

mod imp {
    use super::*;

    /// A cover: a picture at a 4:3 ratio, as wide as its card.
    #[derive(Default)]
    pub struct EventCover {
        pub(super) picture: gtk::Picture,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EventCover {
        const NAME: &'static str = "GlisterEventCover";
        type Type = super::EventCover;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("eventcover");
        }
    }

    impl ObjectImpl for EventCover {
        fn constructed(&self) {
            self.parent_constructed();
            let cover = self.obj();
            // The CSS rounds the corners; the picture is clipped to them.
            cover.set_overflow(gtk::Overflow::Hidden);
            self.picture.set_content_fit(gtk::ContentFit::Cover);
            self.picture.set_can_shrink(true);
            self.picture.set_parent(&*cover);
        }

        fn dispose(&self) {
            self.picture.unparent();
        }
    }

    impl WidgetImpl for EventCover {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        /// As wide as given, and tall for that width: the thumbnail's own
        /// size never shapes the card.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Vertical if for_size > 0 => {
                    let height = (for_size as f32 / COVER_RATIO).round() as i32;
                    (height, height, -1, -1)
                }
                _ => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.picture.allocate(width, height, baseline, None);
        }
    }

    /// The cards in view and their headings: see [`super::EventsGrid`].
    #[derive(Default)]
    pub struct EventsGrid {
        pub(super) shared: OnceCell<Rc<Shared>>,
        pub(super) top_inset: Cell<i32>,
        /// Where the view stands, kept from one layout to the next until
        /// the view scrolls: resizing back and forth never moves it.
        pub(super) anchor: Cell<Option<Anchor>>,
        pub(super) state: RefCell<GridState>,
        pub(super) hadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment: RefCell<Option<gtk::Adjustment>>,
        pub(super) vadjustment_handler: RefCell<Option<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EventsGrid {
        const NAME: &'static str = "GlisterEventsGrid";
        type Type = super::EventsGrid;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::Scrollable,);

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("events");
            klass.set_accessible_role(gtk::AccessibleRole::List);
        }
    }

    impl ObjectImpl for EventsGrid {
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
                // The grid sizes itself to its rows; the policies do not
                // apply.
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

        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for EventsGrid {
        /// As small as can be: the rows scroll.
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let grid = self.obj();
            let value = grid.lay_out(width);
            grid.update_adjustments(width, height, value);
            grid.place_children(height);
        }

        /// A card given the focus scrolls into view, below the header.
        fn set_focus_child(&self, child: Option<&gtk::Widget>) {
            self.parent_set_focus_child(child);
            if let Some(child) = child {
                self.obj().scroll_to_child(child);
            }
        }
    }

    impl ScrollableImpl for EventsGrid {}

    impl EventsGrid {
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
                    if let Some(grid) = weak.upgrade() {
                        // Scrolled: the next layout keeps what is at the
                        // top then.
                        grid.imp().anchor.set(None);
                        grid.queue_allocate();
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
    pub struct EventCover(ObjectSubclass<imp::EventCover>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl EventCover {
    fn new() -> Self {
        let cover: Self = glib::Object::new();
        cover.set_hexpand(true);
        cover
    }

    fn set_texture(&self, texture: Option<&gtk::gdk::Texture>) {
        self.imp().picture.set_paintable(texture);
    }
}

glib::wrapper! {
    /// The events as rows of cards under their years' headings, with
    /// widgets for the rows in view only: a [`gtk::Scrollable`] in a
    /// [`gtk::ScrolledWindow`], which brings wheel, touchpad and kinetic
    /// scrolling.
    pub struct EventsGrid(ObjectSubclass<imp::EventsGrid>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

impl EventsGrid {
    /// A grid of the events of `shared`, whose rows start `top_inset`
    /// down: they scroll under the header.
    fn new(shared: Rc<Shared>, top_inset: i32) -> Self {
        let grid: Self = glib::Object::new();
        let _ = grid.imp().shared.set(shared);
        grid.imp().top_inset.set(top_inset);
        grid.add_css_class("events-list");
        grid.update_property(&[gtk::accessible::Property::Label("Events")]);
        grid
    }

    fn shared(&self) -> Rc<Shared> {
        Rc::clone(self.imp().shared.get().expect("set when made"))
    }

    /// The scroll offset, in whole pixels.
    fn offset(&self) -> i32 {
        self.imp()
            .vadjustment
            .borrow()
            .as_ref()
            .map_or(0, |adjustment| adjustment.value().round() as i32)
    }

    /// Where the view stands: as kept since it last scrolled, else as
    /// last laid out.
    fn anchor(&self) -> Option<Anchor> {
        if let Some(anchor) = self.imp().anchor.get() {
            return Some(anchor);
        }
        let state = self.imp().state.borrow();
        let grid = state.layout.as_ref()?;
        let top = self.offset() + self.imp().top_inset.get();
        let row = grid.rows_between(top, i32::MAX).next()?;
        let into = f64::from(top - grid.tops[row]) / f64::from(grid.row_height(row).max(1));
        let event = self.shared().events.borrow().get(grid.rows[row].first)?.id;
        Some(Anchor {
            event,
            into: into.clamp(0.0, 1.0),
        })
    }

    /// The events are about to change: the rows are laid out again at
    /// the next allocation, the view where it stands, and the cards in
    /// view show their events again.
    fn events_changing(&self) {
        self.imp().anchor.set(self.anchor());
        let mut state = self.imp().state.borrow_mut();
        state.layout = None;
        state.refresh = true;
        drop(state);
        self.queue_allocate();
    }

    /// The cards that show an event.
    fn cards(&self) -> Vec<Rc<Card>> {
        self.imp().state.borrow().cards.values().cloned().collect()
    }

    /// Lays the rows out again if the width or the events changed, with
    /// the view kept where it stands: the scroll offset that keeps it.
    fn lay_out(&self, width: i32) -> Option<f64> {
        let imp = self.imp();
        let shared = self.shared();
        let columns = columns_for(width);
        let edge = cover_edge(width, columns, self.scale_factor());
        if shared.edge.replace(edge) != edge {
            // The covers in view are asked for again, at their new size.
            imp.state.borrow_mut().refresh = true;
        }
        let first = {
            let state = imp.state.borrow();
            match &state.layout {
                Some(grid) if grid.width == width => return None,
                layout => layout.is_none(),
            }
        };
        let anchor = self.anchor();
        imp.anchor.set(anchor);
        let started = Instant::now();
        let card = self.measured_card();
        let heading = self.measured_heading();
        let top = imp.top_inset.get();
        let events = shared.events.borrow();
        let grid = Grid::new(
            &events,
            width,
            top,
            |card_width| {
                card.button
                    .measure(gtk::Orientation::Vertical, card_width)
                    .1
            },
            heading.row.measure(gtk::Orientation::Vertical, width).1,
        );
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if first || elapsed_ms >= SLOW_LAYOUT_MS {
            glister_profiler::profile!(
                "events: layout of {} rows at {width}px in {elapsed_ms:.2}ms",
                grid.rows.len()
            );
        }
        let value = anchor.and_then(|anchor| {
            let index = events.iter().position(|event| event.id == anchor.event)?;
            let row = grid.row_of(index)?;
            let into = anchor.into * f64::from(grid.row_height(row));
            Some(f64::from(grid.tops[row] - top) + into)
        });
        imp.state.borrow_mut().layout = Some(grid);
        value
    }

    /// A card, to measure: one in view, else a spare, else a new spare.
    fn measured_card(&self) -> Rc<Card> {
        let mut state = self.imp().state.borrow_mut();
        let known = state
            .cards
            .values()
            .next()
            .or(state.spare_cards.last())
            .cloned();
        known.unwrap_or_else(|| {
            let card = Card::new(&self.shared());
            card.button.set_parent(self);
            card.button.set_child_visible(false);
            state.spare_cards.push(Rc::clone(&card));
            card
        })
    }

    /// A heading, to measure, as [`Self::measured_card`].
    fn measured_heading(&self) -> Rc<Heading> {
        let mut state = self.imp().state.borrow_mut();
        let known = state
            .headings
            .values()
            .next()
            .or(state.spare_headings.last())
            .cloned();
        known.unwrap_or_else(|| {
            let heading = Rc::new(Heading::new());
            heading.row.set_parent(self);
            heading.row.set_child_visible(false);
            state.spare_headings.push(Rc::clone(&heading));
            heading
        })
    }

    /// The scroll range for the rows, `value` the offset if given.
    fn update_adjustments(&self, width: i32, height: i32, value: Option<f64>) {
        let imp = self.imp();
        let total = imp
            .state
            .borrow()
            .layout
            .as_ref()
            .map_or(0, |grid| grid.height);
        let page = f64::from(height);
        if let Some(adjustment) = imp.vadjustment.borrow().clone() {
            let upper = f64::from(total).max(page);
            let value = value
                .unwrap_or_else(|| adjustment.value())
                .clamp(0.0, upper - page);
            // The grid is being allocated: its own handler is not needed.
            let handler = imp.vadjustment_handler.borrow();
            if let Some(handler) = handler.as_ref() {
                adjustment.block_signal(handler);
            }
            adjustment.configure(value, 0.0, upper, page * 0.1, page * 0.9, page);
            if let Some(handler) = handler.as_ref() {
                adjustment.unblock_signal(handler);
            }
        }
        if let Some(adjustment) = imp.hadjustment.borrow().clone() {
            let width = f64::from(width);
            adjustment.configure(0.0, 0.0, width, width * 0.1, width * 0.9, width);
        }
    }

    /// Places the cards and headings of the rows in view, plus a margin,
    /// and the focused card. Those that scrolled out show the events
    /// scrolled in, or become
    /// spares. What goes where is settled first, the widgets changed
    /// after: hiding the card under the pointer makes GTK tell it at once
    /// that the pointer left.
    fn place_children(&self, height: i32) {
        let shared = self.shared();
        let offset = self.offset();
        let events = shared.events.borrow();
        let mut guard = self.imp().state.borrow_mut();
        let state = &mut *guard;
        let Some(grid) = state.layout.as_ref() else {
            return;
        };
        let refresh = std::mem::take(&mut state.refresh);
        // The rows in view, and the focused card's: it keeps its event
        // while it has the focus, wherever it scrolled, as a list keeps
        // its focused item.
        let in_view = grid.rows_between(offset - OVERSCAN, offset + height + OVERSCAN);
        let focused = state
            .cards
            .iter()
            .find(|(_, card)| card.button.is_focus())
            .and_then(|(id, _)| events.iter().position(|event| event.id == *id))
            .and_then(|index| grid.row_of(index))
            .filter(|row| !in_view.contains(row));
        let rows: Vec<usize> = in_view.chain(focused).collect();
        let shown: HashSet<EventId> = rows
            .iter()
            .flat_map(|&row| {
                let Row { first, len, .. } = grid.rows[row];
                &events[first..first + len]
            })
            .map(|event| event.id)
            .collect();
        let mut free_cards = Vec::new();
        state.cards.retain(|event, card| {
            let keep = shown.contains(event);
            if !keep {
                free_cards.push(Rc::clone(card));
            }
            keep
        });
        let years: HashSet<i32> = rows
            .iter()
            .filter_map(|&row| grid.rows[row].heading.map(|(year, _)| year))
            .collect();
        let mut free_headings = Vec::new();
        state.headings.retain(|year, heading| {
            let keep = years.contains(year);
            if !keep {
                free_headings.push(Rc::clone(heading));
            }
            keep
        });
        // Each card and heading in view, where it goes, and what it shows
        // if it shows it anew.
        let mut cards = Vec::new();
        let mut headings = Vec::new();
        for row in rows {
            let Row {
                heading,
                first,
                len,
            } = grid.rows[row];
            if let Some((year, count)) = heading {
                let rect = (
                    SIDE_PADDING,
                    grid.tops[row] - offset,
                    grid.width - 2 * SIDE_PADDING,
                    grid.heading,
                );
                let shown = state.headings.get(&year).cloned();
                let shown = shown.map_or_else(
                    || {
                        let heading = free_headings
                            .pop()
                            .or_else(|| state.spare_headings.pop())
                            .unwrap_or_else(|| {
                                let heading = Rc::new(Heading::new());
                                heading.row.set_parent(self);
                                heading
                            });
                        state.headings.insert(year, Rc::clone(&heading));
                        (heading, Some((year, count)))
                    },
                    |heading| (heading, refresh.then_some((year, count))),
                );
                headings.push((shown, rect));
            }
            let (lefts, top) = grid.cards_of(row);
            for (index, left) in (first..first + len).zip(lefts) {
                let id = events[index].id;
                let rect = (left, top - offset, grid.card.0, grid.card.1);
                let shown = state.cards.get(&id).cloned();
                let shown = shown.map_or_else(
                    || {
                        let card = free_cards
                            .pop()
                            .or_else(|| state.spare_cards.pop())
                            .unwrap_or_else(|| {
                                let card = Card::new(&shared);
                                card.button.set_parent(self);
                                card
                            });
                        state.cards.insert(id, Rc::clone(&card));
                        (card, Some(index))
                    },
                    |card| (card, refresh.then_some(index)),
                );
                cards.push((shown, rect));
            }
        }
        state.spare_cards.extend(free_cards.iter().cloned());
        state.spare_headings.extend(free_headings.iter().cloned());
        drop(guard);
        for card in free_cards {
            card.release();
            card.button.set_child_visible(false);
        }
        for heading in free_headings {
            heading.row.set_child_visible(false);
        }
        for ((heading, show), (x, y, width, height)) in headings {
            if let Some((year, count)) = show {
                heading.show(year, count);
            }
            heading.row.set_child_visible(true);
            heading
                .row
                .size_allocate(&gtk::Allocation::new(x, y, width, height), -1);
        }
        for ((card, show), (x, y, width, height)) in cards {
            if let Some(index) = show {
                card.show(&events[index], &shared);
            }
            card.button.set_child_visible(true);
            card.button
                .size_allocate(&gtk::Allocation::new(x, y, width, height), -1);
        }
    }

    /// Scrolls `child` into view, below the header.
    fn scroll_to_child(&self, child: &gtk::Widget) {
        let (Some(bounds), Some(adjustment)) = (
            child.compute_bounds(self),
            self.imp().vadjustment.borrow().clone(),
        ) else {
            return;
        };
        let top = f64::from(bounds.y()) - f64::from(self.imp().top_inset.get());
        let bottom = f64::from(bounds.y() + bounds.height()) - f64::from(self.height());
        if top < 0.0 {
            adjustment.set_value(adjustment.value() + top);
        } else if bottom > 0.0 {
            adjustment.set_value(adjustment.value() + bottom);
        }
    }
}

/// What the cards share: the source, the events shown, and the covers
/// recently shown.
struct Shared {
    source: Rc<dyn LibrarySource>,
    events: RefCell<Vec<Event>>,
    /// The covers' thumbnail size.
    edge: Cell<u32>,
    cache: RefCell<ThumbnailCache>,
    open: RefCell<Option<OpenEvent>>,
    /// The events selected, and the last one Ctrl+clicked or clicked
    /// alone, where Shift+click ranges start.
    selected: RefCell<HashSet<EventId>>,
    anchor: Cell<Option<EventId>>,
}

/// What a card's click calls.
type OpenEvent = Rc<dyn Fn(EventId)>;

/// The item of `items` shown with the pointer `at` a fraction of the
/// cover's width: the first at 0, the last at 1.
fn skimmed(items: &[ItemId], at: f64) -> Option<ItemId> {
    let last = items.len().checked_sub(1)?;
    // A negative or NaN place converts to 0.
    let index = (at * items.len() as f64) as usize;
    items.get(index.min(last)).copied()
}

/// A skim, while the pointer is over a cover: the event's items once
/// read, and where the pointer is across the cover, from 0 to 1.
struct Skim {
    items: Vec<ItemId>,
    at: f64,
    /// Reading the items.
    query: Option<glib::JoinHandle<()>>,
}

impl Drop for Skim {
    fn drop(&mut self) {
        if let Some(query) = self.query.take() {
            query.abort();
        }
    }
}

/// A card: the cover, the title and the count, as one button.
struct Card {
    button: gtk::Button,
    cover: EventCover,
    title: gtk::Label,
    subtitle: gtk::Label,
    /// The event shown, with its cover.
    event: Cell<Option<(EventId, ItemId)>>,
    /// The picture shown or asked for, at its size.
    shown: Cell<Option<(ItemId, u32)>>,
    request: RefCell<Option<glib::JoinHandle<()>>>,
    skim: RefCell<Option<Skim>>,
}

impl Card {
    fn new(shared: &Rc<Shared>) -> Rc<Self> {
        let cover = EventCover::new();
        let title = gtk::Label::new(None);
        title.add_css_class("card-title");
        title.set_xalign(0.0);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("event-count");
        subtitle.set_xalign(0.0);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&cover);
        content.append(&title);
        content.append(&subtitle);
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("event-card");
        button.set_child(Some(&content));
        let card = Rc::new(Self {
            button,
            cover,
            title,
            subtitle,
            event: Cell::default(),
            shown: Cell::default(),
            request: RefCell::default(),
            skim: RefCell::default(),
        });
        let (weak_card, weak_shared) = (Rc::downgrade(&card), Rc::downgrade(shared));
        card.button.connect_clicked(move |_| {
            let (Some(card), Some(shared)) = (weak_card.upgrade(), weak_shared.upgrade()) else {
                return;
            };
            let open = shared.open.borrow().clone();
            if let (Some((event, _)), Some(open)) = (card.event.get(), open) {
                open(event);
            }
        });
        card.connect_skimming(shared);
        card.connect_selecting();
        card
    }

    /// Ctrl+click and Shift+click select, through the page's
    /// `events.select`, instead of opening the event.
    fn connect_selecting(self: &Rc<Self>) {
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let card = Rc::downgrade(self);
        press.connect_pressed(move |gesture, _, _, _| {
            let modifiers = gesture.current_event_state()
                & (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
            let Some(card) = card.upgrade().filter(|_| !modifiers.is_empty()) else {
                return;
            };
            let Some((event, _)) = card.event.get() else {
                return;
            };
            // Claimed, the press never reaches the button: no click opens.
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let _ = card.button.activate_action(
                &format!("{ACTIONS}.select"),
                Some(&(event.0, modifiers.bits()).to_variant()),
            );
        });
        self.button.add_controller(press);
    }

    /// Shows whether its event is selected.
    fn show_selected(&self, shared: &Shared) {
        let selected = self
            .event
            .get()
            .is_some_and(|(event, _)| shared.selected.borrow().contains(&event));
        if selected {
            self.button.add_css_class("selected");
        } else {
            self.button.remove_css_class("selected");
        }
    }

    /// Skims the event while the pointer is over the cover.
    fn connect_skimming(self: &Rc<Self>, shared: &Rc<Shared>) {
        let upgrade = {
            let (card, shared) = (Rc::downgrade(self), Rc::downgrade(shared));
            move || Some((card.upgrade()?, shared.upgrade()?))
        };
        let motion = gtk::EventControllerMotion::new();
        let entered = upgrade.clone();
        motion.connect_enter(move |_, x, _| {
            if let Some((card, shared)) = entered() {
                card.skim_at(x, &shared);
            }
        });
        let moved = upgrade.clone();
        motion.connect_motion(move |_, x, _| {
            if let Some((card, shared)) = moved() {
                card.skim_at(x, &shared);
            }
        });
        motion.connect_leave(move |_| {
            if let Some((card, shared)) = upgrade() {
                card.end_skim(&shared);
            }
        });
        self.cover.add_controller(motion);
    }

    /// The pointer is over the cover at `x`: shows the item there, once
    /// the event's items are read. The first move reads them, as does
    /// the first after the card shows another event under a still pointer.
    fn skim_at(self: &Rc<Self>, x: f64, shared: &Rc<Shared>) {
        let at = x / f64::from(self.cover.width().max(1));
        let skimming = self
            .skim
            .borrow_mut()
            .as_mut()
            .map(|skim| skim.at = at)
            .is_some();
        if skimming {
            self.show_skimmed(shared);
        } else {
            self.start_skim(at, shared);
        }
    }

    /// Reads the event's items, to skim them from `at`.
    fn start_skim(self: &Rc<Self>, at: f64, shared: &Rc<Shared>) {
        let Some((event, _)) = self.event.get() else {
            return;
        };
        let started = Instant::now();
        let items = shared.source.event_items(event);
        let (weak_card, weak_shared) = (Rc::downgrade(self), Rc::downgrade(shared));
        let query = glib::spawn_future_local(async move {
            // Unread, the cover stays.
            let Ok(items) = items.await else {
                return;
            };
            glister_profiler::profile!(
                "events: {} items to skim read in {:.2}ms",
                items.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            let (Some(card), Some(shared)) = (weak_card.upgrade(), weak_shared.upgrade()) else {
                return;
            };
            if let Some(skim) = card.skim.borrow_mut().as_mut() {
                // The event page lists them newest first; skimming runs
                // as time does, the oldest at the left.
                skim.items = items.into_iter().rev().collect();
                skim.query = None;
            }
            card.show_skimmed(&shared);
        });
        self.skim.replace(Some(Skim {
            items: Vec::new(),
            at,
            query: Some(query),
        }));
    }

    /// Shows the item under the pointer, once the items are read.
    fn show_skimmed(&self, shared: &Rc<Shared>) {
        let item = self
            .skim
            .borrow()
            .as_ref()
            .and_then(|skim| skimmed(&skim.items, skim.at));
        if let Some(item) = item {
            self.show_cover(item, shared.edge.get(), shared);
        }
    }

    /// The pointer left: the cover comes back.
    fn end_skim(&self, shared: &Rc<Shared>) {
        self.skim.take();
        if let Some((_, cover)) = self.event.get() {
            self.show_cover(cover, shared.edge.get(), shared);
        }
    }

    /// Shows `event`. A skim ends.
    fn show(&self, event: &Event, shared: &Rc<Shared>) {
        self.skim.take();
        let previous = self.event.replace(Some((event.id, event.cover)));
        self.show_selected(shared);
        if previous.map(|(id, _)| id) != Some(event.id) {
            // Another event's picture never stands for this one.
            self.forget_cover();
        }
        self.title.set_label(&event_title(event));
        self.subtitle
            .set_label(&format::photos_and_videos(event.photos, event.videos));
        self.show_cover(event.cover, shared.edge.get(), shared);
    }

    /// Scrolled away: shows no event, and drops its cover's request.
    fn release(&self) {
        self.skim.take();
        self.event.set(None);
        self.forget_cover();
    }

    fn forget_cover(&self) {
        self.shown.set(None);
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.cover.set_texture(None);
    }

    /// Shows the thumbnail of `item`, one of the event's, `edge` large,
    /// kept or asked for; a request for another one is dropped. The
    /// picture shown stays until the one asked for comes.
    fn show_cover(&self, item: ItemId, edge: u32, shared: &Rc<Shared>) {
        if self.shown.replace(Some((item, edge))) == Some((item, edge)) {
            return;
        }
        if let Some(request) = self.request.take() {
            request.abort();
        }
        if let Some(kept) = shared.cache.borrow_mut().get(item, edge) {
            self.cover.set_texture(Some(&kept));
            return;
        }
        let thumbnail = shared.source.thumbnail(item, edge);
        let (weak_cover, weak_shared) = (self.cover.downgrade(), Rc::downgrade(shared));
        self.request
            .replace(Some(glib::spawn_future_local(async move {
                // No thumbnail: what the cover shows stays.
                let Ok(texture) = thumbnail.await else {
                    return;
                };
                if let Some(shared) = weak_shared.upgrade() {
                    shared
                        .cache
                        .borrow_mut()
                        .insert(item, edge, texture.clone());
                }
                if let Some(cover) = weak_cover.upgrade() {
                    cover.set_texture(Some(&texture));
                }
            })));
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        if let Some(request) = self.request.take() {
            request.abort();
        }
    }
}

/// A year's heading: the year, and how many events it has.
struct Heading {
    row: gtk::Box,
    year: gtk::Label,
    count: gtk::Label,
}

impl Heading {
    fn new() -> Self {
        let year = gtk::Label::new(None);
        year.add_css_class("section-title");
        let count = gtk::Label::new(None);
        count.add_css_class("section-counts");
        count.set_hexpand(true);
        count.set_xalign(1.0);
        year.set_valign(gtk::Align::Baseline);
        count.set_valign(gtk::Align::Baseline);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("section-header");
        row.append(&year);
        row.append(&count);
        Self { row, year, count }
    }

    fn show(&self, year: i32, count: usize) {
        self.year.set_label(&year.to_string());
        self.count.set_label(&format!(
            "{} {}",
            crate::sidebar::thousands(count),
            if count == 1 { "event" } else { "events" }
        ));
    }
}

/// What [`EventsGrid`] places: the layout, and the cards and headings in
/// view, by event and by year, with those free for the next ones.
#[derive(Default)]
struct GridState {
    layout: Option<Grid>,
    /// Whether the cards in view show their events again: they changed.
    refresh: bool,
    cards: HashMap<EventId, Rc<Card>>,
    spare_cards: Vec<Rc<Card>>,
    headings: HashMap<i32, Rc<Heading>>,
    spare_headings: Vec<Rc<Heading>>,
}

pub struct EventsPage {
    /// The cards, or what the page is for while there are none.
    pub widget: gtk::Stack,
    /// The header's: how many cards are selected, what clears them, and
    /// what merges them, which the main window does.
    count: gtk::Label,
    clear: gtk::Button,
    pub merge: gtk::Button,
    grid: EventsGrid,
    shared: Rc<Shared>,
}

impl EventsPage {
    /// A page whose cards scroll under the header, `top_inset` tall.
    pub fn new(source: Rc<dyn LibrarySource>, top_inset: f32) -> Rc<Self> {
        let shared = Rc::new(Shared {
            source,
            events: RefCell::default(),
            edge: Cell::new(thumbnails::edge_for(CARD_MIN_WIDTH as f32)),
            cache: RefCell::new(ThumbnailCache::with_budget(CACHE_BYTES)),
            open: RefCell::default(),
            selected: RefCell::default(),
            anchor: Cell::default(),
        });
        let grid = EventsGrid::new(Rc::clone(&shared), top_inset as i32);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.vscrollbar().set_margin_top(top_inset as i32);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&grid));

        let empty_title = gtk::Label::new(Some("No events yet"));
        empty_title.add_css_class("empty-title");
        let empty_hint = gtk::Label::new(Some(
            "Events gather photos and videos taken together: those imported from \
             Shotwell, and those made from the gaps in time of each folder or device \
             imported. They show here, newest first.",
        ));
        empty_hint.add_css_class("empty-hint");
        empty_hint.set_wrap(true);
        empty_hint.set_justify(gtk::Justification::Center);
        empty_hint.set_max_width_chars(48);
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.add_css_class("empty-page");
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        empty.append(&empty_title);
        empty.append(&empty_hint);

        let widget = gtk::Stack::new();
        widget.set_hexpand(true);
        widget.add_named(&scroller, Some("events"));
        widget.add_named(&empty, Some("empty"));
        widget.set_visible_child_name("empty");

        let count = gtk::Label::new(None);
        count.add_css_class("selection-count");
        let clear = gtk::Button::from_icon_name("window-close-symbolic");
        crate::header::set_icon_label(&clear, "Select none");
        clear.add_css_class("flat");
        let merge = gtk::Button::with_label("Merge");
        merge.set_tooltip_text(Some("Merge the selected events into the earliest"));
        let page = Rc::new(Self {
            widget,
            count,
            clear,
            merge,
            grid,
            shared,
        });
        page.selection_changed();
        let weak = Rc::downgrade(&page);
        page.clear.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.clear_selection();
            }
        });
        let actions = gio::SimpleActionGroup::new();
        let select = gio::SimpleAction::new("select", Some(&<(u64, u32)>::static_variant_type()));
        let weak = Rc::downgrade(&page);
        select.connect_activate(move |_, parameter| {
            let (Some(page), Some((event, modifiers))) = (
                weak.upgrade(),
                parameter.and_then(|parameter| parameter.get::<(u64, u32)>()),
            ) else {
                return;
            };
            page.select(
                EventId(event),
                gdk::ModifierType::from_bits_truncate(modifiers),
            );
        });
        actions.add_action(&select);
        page.widget.insert_action_group(ACTIONS, Some(&actions));
        page
    }

    /// Calls `open` with the event whose card is clicked.
    pub fn connect_open(&self, open: impl Fn(EventId) + 'static) {
        self.shared.open.replace(Some(Rc::new(open)));
    }

    /// The header's items: the count, what clears the selection, and
    /// Merge; each shows only while it applies.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![
            HeaderItem::Pinned(self.count.clone().upcast()),
            HeaderItem::Pinned(self.clear.clone().upcast()),
            HeaderItem::Button(self.merge.clone()),
        ]
    }

    /// The events selected, newest first.
    pub fn selected(&self) -> Vec<EventId> {
        let selected = self.shared.selected.borrow();
        self.shared
            .events
            .borrow()
            .iter()
            .map(|event| event.id)
            .filter(|event| selected.contains(event))
            .collect()
    }

    /// Clears the selection: whether there was one.
    pub fn clear_selection(&self) -> bool {
        if self.shared.selected.borrow().is_empty() {
            return false;
        }
        self.shared.selected.borrow_mut().clear();
        self.selection_changed();
        true
    }

    /// A click on the card of `event` with `modifiers`: Ctrl selects or
    /// deselects it, Shift selects the cards from the anchor to it,
    /// adding them with Ctrl, as a timeline does.
    fn select(&self, event: EventId, modifiers: gdk::ModifierType) {
        {
            let events = self.shared.events.borrow();
            let Some(index) = events.iter().position(|known| known.id == event) else {
                return;
            };
            let mut selected = self.shared.selected.borrow_mut();
            if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                let anchor = self
                    .shared
                    .anchor
                    .get()
                    .and_then(|anchor| events.iter().position(|known| known.id == anchor))
                    .unwrap_or(index);
                self.shared.anchor.set(Some(events[anchor].id));
                if !modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                    selected.clear();
                }
                selected.extend(
                    events[anchor.min(index)..=anchor.max(index)]
                        .iter()
                        .map(|known| known.id),
                );
            } else {
                if !selected.remove(&event) {
                    selected.insert(event);
                }
                self.shared.anchor.set(Some(event));
            }
        }
        self.selection_changed();
    }

    /// The cards and the header show the selection.
    fn selection_changed(&self) {
        let count = self.shared.selected.borrow().len();
        self.count.set_label(&format!("{count} selected"));
        self.count.set_visible(count > 0);
        self.clear.set_visible(count > 0);
        self.merge.set_visible(count >= 2);
        for card in self.grid.cards() {
            card.show_selected(&self.shared);
        }
    }

    /// Shows `events`, newest first, keeping in view the event at the top.
    /// Those selected that are gone leave the selection.
    pub fn show(&self, events: Vec<Event>) {
        if *self.shared.events.borrow() == events {
            return;
        }
        let started = Instant::now();
        let count = events.len();
        let known: HashSet<EventId> = events.iter().map(|event| event.id).collect();
        self.shared
            .selected
            .borrow_mut()
            .retain(|event| known.contains(event));
        self.selection_changed();
        self.widget
            .set_visible_child_name(if events.is_empty() { "empty" } else { "events" });
        self.grid.events_changing();
        self.shared.events.replace(events);
        glister_profiler::profile!(
            "events: {count} shown in {:.2}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{CivilDateTime, LocalDateTime};

    fn event(id: u64, year: i32) -> Event {
        Event {
            id: EventId(id),
            name: None,
            key: None,
            cover: ItemId(id),
            photos: 1,
            videos: 0,
            start: LocalDateTime::from_civil(CivilDateTime {
                year,
                month: 6,
                day: 1,
                hour: 12,
                minute: 0,
                second: 0,
            }),
        }
    }

    #[test]
    fn each_year_starts_its_rows_under_its_heading() {
        let events: Vec<Event> = [2026, 2026, 2026, 2026, 2026, 2024, 2023, 2023]
            .into_iter()
            .enumerate()
            .map(|(index, year)| event(index as u64 + 1, year))
            .collect();
        let row = |heading, first, len| Row {
            heading,
            first,
            len,
        };
        assert_eq!(
            rows(&events, 3),
            [
                row(Some((2026, 5)), 0, 3),
                row(None, 3, 2),
                row(Some((2024, 1)), 5, 1),
                row(Some((2023, 2)), 6, 2),
            ]
        );
        assert_eq!(rows(&events, 0).len(), events.len());
        assert!(rows(&[], 4).is_empty());
    }

    #[test]
    fn rows_hold_as_many_cards_as_fit() {
        // Two 24-pixel sides, then 190-pixel cards 14 pixels apart.
        assert_eq!(columns_for(0), 1);
        assert_eq!(columns_for(48 + 190), 1);
        assert_eq!(columns_for(48 + 2 * 190 + 14), 2);
        assert_eq!(columns_for(48 + 2 * 190 + 14 - 1), 1);
        assert_eq!(columns_for(1400 - 210), 5);
        // A 4:3 cover of a 190-pixel card needs 253 pixels; twice as many
        // on a scaled display.
        assert_eq!(cover_edge(48 + 190, 1, 1), 256);
        assert_eq!(cover_edge(48 + 190, 1, 2), 512);
    }

    #[test]
    fn rows_go_one_under_another_from_the_inset_their_headings_above() {
        let events: Vec<Event> = [2026, 2026, 2026, 2026, 2026, 2024, 2023, 2023]
            .into_iter()
            .enumerate()
            .map(|(index, year)| event(index as u64 + 1, year))
            .collect();
        // Three 190-pixel cards, each 40 pixels taller than its cover.
        let width = 48 + 3 * 190 + 2 * 14;
        let grid = Grid::new(&events, width, 64, |card| card * 3 / 4 + 40, 30);
        assert_eq!(grid.card, (190, 182));
        // A row with a heading takes 30 pixels more, each 14 apart.
        assert_eq!(grid.tops, [64, 290, 486, 712]);
        assert_eq!(grid.height, 712 + 30 + 182 + 14 + 24);
        // A row reaches down to the next one; the last one, past the end.
        assert_eq!(grid.rows_between(0, 64), 0..0);
        assert_eq!(grid.rows_between(0, 65), 0..1);
        assert_eq!(grid.rows_between(289, 290), 0..1);
        assert_eq!(grid.rows_between(290, 500), 1..3);
        assert_eq!(grid.rows_between(5000, 6000), 3..4);
        assert_eq!(grid.row_height(0), 226);
        assert_eq!(grid.row_height(1), 196);
        assert_eq!(grid.row_height(3), 30 + 182 + 14);
        assert_eq!(grid.row_of(4), Some(1));
        assert_eq!(grid.row_of(5), Some(2));
        assert_eq!(grid.row_of(8), None);
        let (lefts, top) = grid.cards_of(0);
        assert_eq!((lefts.collect::<Vec<_>>(), top), (vec![24, 228, 432], 94));
        let (lefts, top) = grid.cards_of(1);
        assert_eq!((lefts.collect::<Vec<_>>(), top), (vec![24, 228], 290));
        let empty = Grid::new(&[], width, 64, |card| card, 30);
        assert_eq!(empty.rows_between(0, 1000), 0..0);
        assert_eq!(empty.height, 64 + 24);
    }

    #[test]
    fn the_pointer_across_the_cover_picks_an_item() {
        let items = [ItemId(1), ItemId(2), ItemId(3), ItemId(4)];
        assert_eq!(skimmed(&items, 0.0), Some(ItemId(1)));
        assert_eq!(skimmed(&items, 0.24), Some(ItemId(1)));
        assert_eq!(skimmed(&items, 0.25), Some(ItemId(2)));
        assert_eq!(skimmed(&items, 0.5), Some(ItemId(3)));
        assert_eq!(skimmed(&items, 0.99), Some(ItemId(4)));
        // Past either edge, as a pointer leaving can report.
        assert_eq!(skimmed(&items, 1.0), Some(ItemId(4)));
        assert_eq!(skimmed(&items, -0.1), Some(ItemId(1)));
        assert_eq!(skimmed(&[], 0.5), None);
    }

    #[test]
    fn an_unnamed_event_shows_its_date() {
        let mut named = event(1, 2026);
        assert_eq!(event_title(&named), "Mon 1 Jun 2026");
        named.name = Some("Picnic".to_owned());
        assert_eq!(event_title(&named), "Picnic");
    }
}
