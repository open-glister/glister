// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Events page: every event as a card, the newest first, under the
//! heading of its year. A card shows the event's cover, its name, or its
//! date for an event never named (as Shotwell shows it), and how many
//! photos and videos it holds; a click opens them ([`EventsPage::connect_open`]).
//!
//! A library holds thousands of events, so only the rows in view have
//! widgets: the page is a list of rows of cards, made again when the width
//! changes how many cards a row holds. A card asks the source for its
//! cover's thumbnail when it shows, keeps the recent ones, and drops the
//! request when it scrolls away.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    time::Instant,
};

use gtk::{gio, glib, prelude::*, subclass::prelude::*};

use crate::{
    format,
    source::{Event, EventId, ItemId, LibrarySource},
    thumbnails::{self, ThumbnailCache},
};

/// The narrowest a card gets before a row holds one fewer, as the mockup's
/// `minmax(190px, 1fr)`.
const CARD_MIN_WIDTH: i32 = 190;
/// Space between two cards, and between two rows.
const CARD_GAP: i32 = 14;
/// Space at either side of the rows: the CSS's `.events-list` padding.
const SIDE_PADDING: i32 = 24;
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

/// The thumbnail size the covers need, `columns` to a row `width` wide,
/// at `scale` device pixels per pixel. The picture covers a 4:3 frame: a
/// portrait picture's shorter edge spans its width.
fn cover_edge(width: i32, columns: usize, scale: i32) -> u32 {
    let columns = columns.max(1) as i32;
    let card = (width - 2 * SIDE_PADDING - (columns - 1) * CARD_GAP) / columns;
    thumbnails::edge_for(card.max(1) as f32 * COVER_RATIO * scale as f32)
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

/// What the cards share: the source, the events shown, and the covers
/// recently shown.
struct Shared {
    source: Rc<dyn LibrarySource>,
    events: RefCell<Vec<Event>>,
    columns: Cell<usize>,
    /// The rows of `events` in the list.
    rows_made: RefCell<Vec<Row>>,
    /// The covers' thumbnail size.
    edge: Cell<u32>,
    cache: RefCell<ThumbnailCache>,
    /// The widgets of each row made, by its outer widget.
    rows: RefCell<HashMap<gtk::Widget, Rc<RowWidgets>>>,
    open: RefCell<Option<OpenEvent>>,
}

/// What a card's click calls.
type OpenEvent = Rc<dyn Fn(EventId)>;

/// A card: the cover, the title and the count, in a slot of its row that
/// keeps its place while it shows no event.
struct Card {
    slot: gtk::Box,
    button: gtk::Button,
    cover: EventCover,
    title: gtk::Label,
    subtitle: gtk::Label,
    event: Cell<Option<EventId>>,
    /// The cover shown or asked for, at its size.
    shown: Cell<Option<(ItemId, u32)>>,
    request: RefCell<Option<glib::JoinHandle<()>>>,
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
        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.set_hexpand(true);
        slot.append(&button);
        let card = Rc::new(Self {
            slot,
            button,
            cover,
            title,
            subtitle,
            event: Cell::default(),
            shown: Cell::default(),
            request: RefCell::default(),
        });
        let (weak_card, weak_shared) = (Rc::downgrade(&card), Rc::downgrade(shared));
        card.button.connect_clicked(move |_| {
            let (Some(card), Some(shared)) = (weak_card.upgrade(), weak_shared.upgrade()) else {
                return;
            };
            let open = shared.open.borrow().clone();
            if let (Some(event), Some(open)) = (card.event.get(), open) {
                open(event);
            }
        });
        card
    }

    /// Shows `event`, or nothing, keeping the card's place.
    fn show(&self, event: Option<&Event>, shared: &Rc<Shared>) {
        self.button.set_visible(event.is_some());
        self.event.set(event.map(|event| event.id));
        let Some(event) = event else {
            self.show_cover(None, shared);
            return;
        };
        self.title.set_label(&event_title(event));
        self.subtitle
            .set_label(&format::photos_and_videos(event.photos, event.videos));
        self.show_cover(Some((event.cover, shared.edge.get())), shared);
    }

    /// Shows the thumbnail of `cover`, at its size, kept or asked for;
    /// a request for another one is dropped.
    fn show_cover(&self, cover: Option<(ItemId, u32)>, shared: &Rc<Shared>) {
        if self.shown.replace(cover) == cover {
            return;
        }
        if let Some(request) = self.request.take() {
            request.abort();
        }
        let kept = cover.and_then(|(item, edge)| shared.cache.borrow_mut().get(item, edge));
        self.cover.set_texture(kept.as_ref());
        let Some((item, edge)) = cover.filter(|_| kept.is_none()) else {
            return;
        };
        let thumbnail = shared.source.thumbnail(item, edge);
        let (weak_cover, weak_shared) = (self.cover.downgrade(), Rc::downgrade(shared));
        self.request
            .replace(Some(glib::spawn_future_local(async move {
                // No thumbnail: the cover's background stays.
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

/// A row's widgets: the year's heading, shown on its first row, and the
/// cards.
struct RowWidgets {
    heading: gtk::Box,
    year: gtk::Label,
    count: gtk::Label,
    cards: gtk::Box,
    slots: RefCell<Vec<Rc<Card>>>,
    /// The row shown, while bound.
    row: Cell<Option<Row>>,
}

impl RowWidgets {
    fn new() -> (gtk::Box, Rc<Self>) {
        let year = gtk::Label::new(None);
        year.add_css_class("section-title");
        let count = gtk::Label::new(None);
        count.add_css_class("section-counts");
        count.set_hexpand(true);
        count.set_xalign(1.0);
        year.set_valign(gtk::Align::Baseline);
        count.set_valign(gtk::Align::Baseline);
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        heading.add_css_class("section-header");
        heading.append(&year);
        heading.append(&count);
        let cards = gtk::Box::new(gtk::Orientation::Horizontal, CARD_GAP);
        cards.set_homogeneous(true);
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        outer.add_css_class("event-row");
        outer.append(&heading);
        outer.append(&cards);
        let widgets = Rc::new(Self {
            heading,
            year,
            count,
            cards,
            slots: RefCell::default(),
            row: Cell::default(),
        });
        (outer, widgets)
    }

    fn bind(&self, row: Row, shared: &Rc<Shared>) {
        self.row.set(Some(row));
        self.heading.set_visible(row.heading.is_some());
        if let Some((year, count)) = row.heading {
            self.year.set_label(&year.to_string());
            self.count.set_label(&format!(
                "{} {}",
                crate::sidebar::thousands(count),
                if count == 1 { "event" } else { "events" }
            ));
        }
        // As many cards as a row holds, so the last of a year keep the
        // width of the others.
        let columns = shared.columns.get();
        let mut slots = self.slots.borrow_mut();
        while slots.len() > columns {
            if let Some(card) = slots.pop() {
                self.cards.remove(&card.slot);
            }
        }
        while slots.len() < columns {
            let card = Card::new(shared);
            self.cards.append(&card.slot);
            slots.push(card);
        }
        let events = shared.events.borrow();
        for (index, card) in slots.iter().enumerate() {
            let event = (index < row.len)
                .then(|| events.get(row.first + index))
                .flatten();
            card.show(event, shared);
        }
    }

    /// Scrolled away: the cards drop their covers' requests.
    fn unbind(&self, shared: &Rc<Shared>) {
        self.row.set(None);
        for card in self.slots.borrow().iter() {
            card.show(None, shared);
        }
    }
}

pub struct EventsPage {
    /// The cards, or what the page is for while there are none.
    pub widget: gtk::Stack,
    list: gtk::ListView,
    store: gio::ListStore,
    shared: Rc<Shared>,
    /// How far the header covers the list's top.
    top_inset: f32,
    /// The list's width as last laid out, and whether rows are to be made
    /// again for it.
    width: Cell<i32>,
    relayout: Cell<bool>,
}

impl EventsPage {
    /// A page whose cards scroll under the header, `top_inset` tall.
    pub fn new(source: Rc<dyn LibrarySource>, top_inset: f32) -> Rc<Self> {
        let shared = Rc::new(Shared {
            source,
            events: RefCell::default(),
            columns: Cell::new(1),
            rows_made: RefCell::default(),
            edge: Cell::new(thumbnails::edge_for(CARD_MIN_WIDTH as f32)),
            cache: RefCell::new(ThumbnailCache::with_budget(CACHE_BYTES)),
            rows: RefCell::default(),
            open: RefCell::default(),
        });
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let factory = gtk::SignalListItemFactory::new();
        let weak = Rc::downgrade(&shared);
        factory.connect_setup(move |_, item| {
            let (Some(item), Some(shared)) = (item.downcast_ref::<gtk::ListItem>(), weak.upgrade())
            else {
                return;
            };
            item.set_activatable(false);
            item.set_selectable(false);
            item.set_focusable(false);
            let (outer, widgets) = RowWidgets::new();
            shared
                .rows
                .borrow_mut()
                .insert(outer.clone().upcast(), widgets);
            item.set_child(Some(&outer));
        });
        let weak = Rc::downgrade(&shared);
        factory.connect_bind(move |_, item| {
            let Some((shared, widgets, item)) = row_of(&weak, item) else {
                return;
            };
            if let Some(row) = item.item().and_downcast::<glib::BoxedAnyObject>() {
                widgets.bind(*row.borrow::<Row>(), &shared);
            }
        });
        let weak = Rc::downgrade(&shared);
        factory.connect_unbind(move |_, item| {
            if let Some((shared, widgets, _)) = row_of(&weak, item) {
                widgets.unbind(&shared);
            }
        });
        let weak = Rc::downgrade(&shared);
        factory.connect_teardown(move |_, item| {
            let (Some(shared), Some(child)) = (
                weak.upgrade(),
                item.downcast_ref::<gtk::ListItem>()
                    .and_then(gtk::ListItem::child),
            ) else {
                return;
            };
            shared.rows.borrow_mut().remove(&child);
        });
        let list = gtk::ListView::new(
            Some(gtk::NoSelection::new(Some(store.clone()))),
            Some(factory),
        );
        list.add_css_class("events-list");
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.vscrollbar().set_margin_top(top_inset as i32);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));

        let empty_title = gtk::Label::new(Some("No events yet"));
        empty_title.add_css_class("empty-title");
        let empty_hint = gtk::Label::new(Some(
            "Events gather photos and videos taken together. Those imported from \
             Shotwell show here, newest first.",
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
        let page = Rc::new(Self {
            widget,
            list,
            store,
            shared,
            top_inset,
            width: Cell::new(0),
            relayout: Cell::new(false),
        });
        // The list sets the across adjustment to its width as it lays out.
        // The rows are made again after, not during, that layout.
        let weak = Rc::downgrade(&page);
        scroller
            .hadjustment()
            .connect_page_size_notify(move |adjustment| {
                let Some(page) = weak.upgrade() else {
                    return;
                };
                page.width.set(adjustment.page_size() as i32);
                if !page.relayout.replace(true) {
                    let weak = Rc::downgrade(&page);
                    glib::idle_add_local_once(move || {
                        if let Some(page) = weak.upgrade() {
                            page.relayout.set(false);
                            page.lay_out(false);
                        }
                    });
                }
            });
        page
    }

    /// Calls `open` with the event whose card is clicked.
    pub fn connect_open(&self, open: impl Fn(EventId) + 'static) {
        self.shared.open.replace(Some(Rc::new(open)));
    }

    /// Shows `events`, newest first, keeping in view the event at the top.
    pub fn show(&self, events: Vec<Event>) {
        if *self.shared.events.borrow() == events {
            return;
        }
        let started = Instant::now();
        let count = events.len();
        self.widget
            .set_visible_child_name(if events.is_empty() { "empty" } else { "events" });
        self.shared.events.replace(events);
        self.lay_out(true);
        glister_profiler::profile!(
            "events: {count} shown in {:.2}ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
    }

    /// Makes the rows again for the events and the width, if they changed
    /// or `changed` says the events did. Rows that stay as they were show
    /// their events again in place; otherwise the event at the top stays
    /// in view.
    fn lay_out(&self, changed: bool) {
        let width = self.width.get();
        let columns = columns_for(width);
        let edge = cover_edge(width, columns, self.list.scale_factor());
        if !changed && columns == self.shared.columns.get() && edge == self.shared.edge.get() {
            return;
        }
        self.shared.columns.set(columns);
        self.shared.edge.set(edge);
        let rows = rows(&self.shared.events.borrow(), columns);
        if *self.shared.rows_made.borrow() == rows {
            let bound: Vec<_> = self.shared.rows.borrow().values().cloned().collect();
            for widgets in bound {
                if let Some(row) = widgets.row.get() {
                    widgets.bind(row, &self.shared);
                }
            }
            return;
        }
        let top = self.top_event();
        let objects: Vec<glib::BoxedAnyObject> = rows
            .iter()
            .copied()
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.shared.rows_made.replace(rows.clone());
        self.store.splice(0, self.store.n_items(), &objects);
        let events = self.shared.events.borrow();
        let index = top.and_then(|top| events.iter().position(|event| event.id == top));
        let row = index.and_then(|index| {
            rows.iter()
                .position(|row| (row.first..row.first + row.len).contains(&index))
        });
        if let Some(row) = row {
            self.list
                .scroll_to(row as u32, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// The first event of the row at the top of the view, if any.
    fn top_event(&self) -> Option<EventId> {
        let picked = self.list.pick(
            f64::from(self.list.width()) / 2.0,
            f64::from(self.top_inset) + 1.0,
            gtk::PickFlags::DEFAULT,
        )?;
        let rows = self.shared.rows.borrow();
        let row = std::iter::successors(Some(picked), WidgetExt::parent)
            .find_map(|widget| rows.get(&widget))?
            .row
            .get()?;
        self.shared
            .events
            .borrow()
            .get(row.first)
            .map(|event| event.id)
    }
}

/// The page's shared state, the row widgets and the list item of `item`.
fn row_of(
    shared: &Weak<Shared>,
    item: &glib::Object,
) -> Option<(Rc<Shared>, Rc<RowWidgets>, gtk::ListItem)> {
    let shared = shared.upgrade()?;
    let item = item.downcast_ref::<gtk::ListItem>()?.clone();
    let widgets = shared.rows.borrow().get(&item.child()?).cloned()?;
    Some((shared, widgets, item))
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
    fn an_unnamed_event_shows_its_date() {
        let mut named = event(1, 2026);
        assert_eq!(event_title(&named), "Mon 1 Jun 2026");
        named.name = Some("Picnic".to_owned());
        assert_eq!(event_title(&named), "Picnic");
    }
}
