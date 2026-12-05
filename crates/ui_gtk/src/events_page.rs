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
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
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
/// Space at either side of the rows: the CSS's `.events-list` padding.
const SIDE_PADDING: i32 = 24;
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

/// A card: the cover, the title and the count, in a slot of its row that
/// keeps its place while it shows no event.
struct Card {
    slot: gtk::Box,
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

    /// Shows `event`, or nothing, keeping the card's place. A skim ends.
    fn show(&self, event: Option<&Event>, shared: &Rc<Shared>) {
        self.skim.take();
        self.button.set_visible(event.is_some());
        let shown = event.map(|event| (event.id, event.cover));
        let previous = self.event.replace(shown);
        self.show_selected(shared);
        if previous.map(|(id, _)| id) != shown.map(|(id, _)| id) {
            // Another event's picture never stands for this one.
            self.shown.set(None);
            if let Some(request) = self.request.take() {
                request.abort();
            }
            self.cover.set_texture(None);
        }
        let Some(event) = event else {
            return;
        };
        self.title.set_label(&event_title(event));
        self.subtitle
            .set_label(&format::photos_and_videos(event.photos, event.videos));
        self.show_cover(event.cover, shared.edge.get(), shared);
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
    /// The header's: how many cards are selected, what clears them, and
    /// what merges them, which the main window does.
    count: gtk::Label,
    clear: gtk::Button,
    pub merge: gtk::Button,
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
            selected: RefCell::default(),
            anchor: Cell::default(),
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
        list.update_property(&[gtk::accessible::Property::Label("Events")]);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.vscrollbar().set_margin_top(top_inset as i32);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));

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
            list,
            store,
            shared,
            top_inset,
            width: Cell::new(0),
            relayout: Cell::new(false),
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
        let bound: Vec<_> = self.shared.rows.borrow().values().cloned().collect();
        for widgets in bound {
            for card in widgets.slots.borrow().iter() {
                card.show_selected(&self.shared);
            }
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
