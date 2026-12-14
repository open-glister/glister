// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Set place…", for one item or a selection: a dialog that is a map
//! ([`crate::map_view`]), with the town search over it on a frosted
//! panel. Old prints scanned years later, and pictures from cameras
//! without GPS, carry no position: the user types a town and picks it
//! under the field, which drops the map's marker on it and brings the map
//! there; the marker then goes wherever it is dragged, or where the map
//! is clicked. The items get the marker's position, exactly.
//!
//! Which items change is said first. A selection holding items without a
//! place changes only those: the others keep theirs, so a batch never
//! replaces a real position by accident. A selection whose items all have
//! one replaces it, and the dialog says so.
//!
//! Until a name is typed, a selection of both kinds lists the places of
//! its located items: select the pictures without a place with one taken
//! there, and its place is the first choice. Then the list holds the towns
//! whose name starts with what is typed, as "Town, Region, Country", from
//! the offline place index. Up and Down move in the list from the field;
//! Enter, or a click, sets the place.
//!
//! Once the marker was moved by hand, no town is selected in the list and
//! Set stays on. A frosted line under the map names the town of the index
//! nearest to the marker, which the items will be named after, and gives
//! its position, live. Tab goes from the field to the list, the marker
//! and the buttons; on the marker, the arrows move it.
//!
//! On opening, the map shows the place of the one item when it has one,
//! with its marker; else the places of the selection's located items;
//! else where a place was last set; else the world.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use glister_places::map::Names;
use gtk::{gdk, glib, prelude::*};

use crate::{
    format, frame_profile,
    glass::{GlassFrame, Pane},
    map_view::{self, MapView},
    small_dialog,
    source::{
        Atlas, ItemId, LocalFuture, MediaKind, PlaceChoice, Position, SelectionPlaces, TimelineItem,
    },
};

/// The size of the dialog, which its map fills.
const SIZE: (i32, i32) = (940, 600);

/// How far the panel is from the dialog's edges, and how wide it is.
const PANEL_MARGIN: i32 = 10;
const PANEL_WIDTH: i32 = 320;

/// The radii of the frosted panes' corners, which the stylesheet rounds:
/// the panel's, the line under the map's, and the zoom buttons'.
const PANEL_RADIUS: f32 = 12.0;
const READOUT_RADIUS: f32 = 11.0;
const ZOOM_RADIUS: f32 = 9.0;

/// How many places of the selection the dialog offers.
const SAME_PLACES: usize = 5;

/// "128 photos and 2 videos".
fn counted(items: &[TimelineItem]) -> String {
    let videos = items
        .iter()
        .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
        .count() as u32;
    format::photos_and_videos(items.len() as u32 - videos, videos)
}

/// The items of `items` the dialog changes: those without a place, or all
/// of them when each has one.
pub fn targets(items: &[TimelineItem], places: &SelectionPlaces) -> Vec<TimelineItem> {
    if places.unlocated.is_empty() {
        return items.to_vec();
    }
    let unlocated: HashSet<ItemId> = places.unlocated.iter().copied().collect();
    items
        .iter()
        .filter(|item| unlocated.contains(&item.id))
        .cloned()
        .collect()
}

/// "photo" or "video".
fn kind(item: &TimelineItem) -> &'static str {
    if matches!(item.kind, MediaKind::Video { .. }) {
        "video"
    } else {
        "photo"
    }
}

/// Which of `items` change, as the dialog says it.
pub fn scope(items: &[TimelineItem], places: &SelectionPlaces) -> String {
    let changing = targets(items, places);
    if places.unlocated.is_empty() {
        return match items {
            [item] => format!(
                "This {} already has a place: the one chosen replaces it.",
                kind(item)
            ),
            _ => format!(
                "These {} already have a place: the one chosen replaces theirs.",
                counted(items)
            ),
        };
    }
    if places.located == 0 {
        return match &changing[..] {
            [item] => format!("Where this {} was taken.", kind(item)),
            _ => format!("Where these {} were taken.", counted(&changing)),
        };
    }
    let taken = format!(
        "Where {} without a place {} taken.",
        counted(&changing),
        if changing.len() == 1 { "was" } else { "were" }
    );
    match places.located {
        1 => format!("{taken} The other keeps its own."),
        others => format!("{taken} The {others} others keep theirs."),
    }
}

/// What setting the place of `items` did, as the undo history says it.
pub fn changed_what(items: &[TimelineItem]) -> String {
    format!("set the place of {}", counted(items))
}

/// The towns whose name starts with a text, once found.
type Found = LocalFuture<Result<Vec<PlaceChoice>, String>>;

/// What the dialog shows and what its handlers share. The Set button's
/// handler owns it; the handlers on its widgets hold it weakly, and it
/// holds the button weakly: a strong reference either way would be a
/// cycle, and the closed dialog never freed.
struct Ui {
    entry: gtk::SearchEntry,
    heading: gtk::Label,
    list: gtk::ListBox,
    scroller: gtk::ScrolledWindow,
    status: gtk::Label,
    confirm: glib::WeakRef<gtk::Button>,
    map: MapView,
    /// The line under the map: the town nearest to the marker, and the
    /// marker's position.
    readout: gtk::Box,
    place_name: gtk::Label,
    place_position: gtk::Label,
    /// The towns of the place index, once the map has them: they name
    /// the marker's place.
    names: RefCell<Option<Arc<Names>>>,
    /// The position Set gives: the town selected in the list, or where
    /// the marker was put by hand.
    chosen: Cell<Option<Position>>,
    /// The marker was put by hand: no town is selected.
    by_hand: Cell<bool>,
    /// The places of the selection's located items, offered until a name
    /// is typed.
    same: Vec<PlaceChoice>,
    /// The places listed, in the list's order.
    listed: RefCell<Vec<PlaceChoice>>,
    /// Counts the searches: an answer to an older one is dropped.
    search: Cell<u64>,
    find: Box<dyn Fn(String) -> Found>,
}

impl Ui {
    /// Lists `places` under `heading`, the first selected, or says
    /// `status` in their place.
    fn list(&self, heading: Option<&str>, places: Vec<PlaceChoice>, status: Option<&str>) {
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        for place in &places {
            // The town stands out; its region and country tell it from
            // its namesakes.
            let (town, rest) = match place.label.split_once(", ") {
                Some((town, rest)) => (town, Some(rest)),
                None => (place.label.as_str(), None),
            };
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let name = gtk::Label::new(Some(town));
            name.set_xalign(0.0);
            content.append(&name);
            if let Some(rest) = rest {
                let rest = gtk::Label::new(Some(rest));
                rest.add_css_class("dim-label");
                rest.set_xalign(0.0);
                rest.set_hexpand(true);
                rest.set_ellipsize(gtk::pango::EllipsizeMode::End);
                content.append(&rest);
            }
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&content));
            row.set_tooltip_text(Some(&place.label));
            self.list.append(&row);
        }
        self.heading.set_visible(heading.is_some());
        self.heading.set_label(heading.unwrap_or_default());
        self.status.set_visible(status.is_some());
        self.status.set_label(status.unwrap_or_default());
        self.scroller.set_visible(status.is_none());
        self.listed.replace(places);
        self.list.select_row(self.list.row_at_index(0).as_ref());
        self.scroller.vadjustment().set_value(0.0);
    }

    /// The list selects a town, or none any more: the marker goes on the
    /// town, and the map there. With none selected, the marker a town had
    /// goes; the one put by hand stays.
    fn selected(&self, row: Option<&gtk::ListBoxRow>) {
        let place = row.and_then(|row| self.listed.borrow().get(row.index() as usize).cloned());
        match place {
            Some(place) => {
                self.by_hand.set(false);
                self.map.set_marker(Some(place.position));
                self.map.show_place(place.position);
                self.choose(Some(place.position));
            }
            None if !self.by_hand.get() && self.chosen.get().is_some() => {
                self.map.set_marker(None);
                self.choose(None);
            }
            None => {}
        }
    }

    /// The marker was put at `position` by hand: no town is selected,
    /// and Set gives that position.
    fn placed_by_hand(&self, position: Position) {
        self.by_hand.set(true);
        self.list.unselect_all();
        self.choose(Some(position));
    }

    /// Set gives `position`, and works while there is one; the line
    /// under the map says where the marker is.
    fn choose(&self, position: Option<Position>) {
        self.chosen.set(position);
        if let Some(confirm) = self.confirm.upgrade() {
            confirm.set_sensitive(position.is_some());
        }
        self.read_out(position);
    }

    /// Says where the marker is, at `position`, under the map: the town
    /// of the index nearest to it, when one is near, and the position.
    fn read_out(&self, position: Option<Position>) {
        self.readout.set_visible(position.is_some());
        let Some(position) = position else {
            return;
        };
        let names = self.names.borrow();
        let nearest = names.as_ref().and_then(|names| {
            names
                .places()
                .nearest(position.latitude, position.longitude)
        });
        let name = nearest.map(|place| match place.region {
            Some(region) => format!("{}, {region}, {}", place.name, place.country),
            None => format!("{}, {}", place.name, place.country),
        });
        self.place_name.set_visible(name.is_some());
        self.place_name
            .set_label(name.as_deref().unwrap_or_default());
        self.place_position
            .set_label(&format::coordinates(position));
    }

    /// Selects the row `delta` after the one selected, and scrolls to it.
    fn move_selection(&self, delta: i32) {
        let current = self.list.selected_row().map_or(-1, |row| row.index());
        let last = self.listed.borrow().len() as i32 - 1;
        let Some(row) = self
            .list
            .row_at_index((current + delta).clamp(0, last.max(0)))
        else {
            return;
        };
        self.list.select_row(Some(&row));
        if let Some(bounds) = row.compute_bounds(&self.list) {
            let adjustment = self.scroller.vadjustment();
            let (top, bottom) = (
                f64::from(bounds.y()),
                f64::from(bounds.y() + bounds.height()),
            );
            if top < adjustment.value() {
                adjustment.set_value(top);
            } else if bottom > adjustment.value() + adjustment.page_size() {
                adjustment.set_value(bottom - adjustment.page_size());
            }
        }
    }

    /// Lists what the field asks for: the selection's places while it is
    /// empty, else the towns of that name, once found.
    fn search(self: &Rc<Self>) {
        let search = self.search.get() + 1;
        self.search.set(search);
        let text = self.entry.text().trim().to_owned();
        if text.is_empty() {
            let heading = (!self.same.is_empty()).then_some("Same place as a selected picture");
            let status = self
                .same
                .is_empty()
                .then_some("Type the first letters of a town.");
            self.list(heading, self.same.clone(), status);
            return;
        }
        // Nothing can be set until the answer comes: Enter would set a
        // town listed for another name, or the marker put by hand, which
        // the first town found replaces.
        self.by_hand.set(false);
        self.list.unselect_all();
        // Without a row selected before, the list said nothing.
        self.selected(None);
        let found = (self.find)(text);
        let ui = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = found.await;
            let Some(ui) = ui.upgrade() else {
                return;
            };
            if ui.search.get() != search {
                return;
            }
            match found {
                Ok(places) if places.is_empty() => {
                    ui.list(None, Vec::new(), Some("No town of that name."));
                }
                Ok(places) => ui.list(None, places, None),
                Err(error) => ui.list(None, Vec::new(), Some(&error)),
            }
        });
    }
}

/// Tab on `from` takes the focus to `next`, and Shift+Tab to `previous`,
/// where the widgets' own order would not: the map is under the panel,
/// and its place for the keyboard is between the list and the buttons.
fn tab_order(
    from: &impl IsA<gtk::Widget>,
    previous: Option<&gtk::Widget>,
    next: Option<&gtk::Widget>,
) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (previous, next) = (
        previous.map(ObjectExt::downgrade),
        next.map(ObjectExt::downgrade),
    );
    keys.connect_key_pressed(move |_, key, _, _| {
        let to = match key {
            gdk::Key::Tab | gdk::Key::KP_Tab => &next,
            gdk::Key::ISO_Left_Tab => &previous,
            _ => return glib::Propagation::Proceed,
        };
        match to.as_ref().and_then(glib::WeakRef::upgrade) {
            Some(to) => {
                to.grab_focus();
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    from.add_controller(keys);
}

/// Opens the dialog over `parent` for `items`, in timeline order, taken
/// where `places` says. Its map opens on their places, or without any
/// where a place was `last` set, and draws `atlas` once it is read.
/// `find` gives the towns whose name starts with a text. `on_set` gets
/// the ids of the items to change ([`targets`]) and the position chosen
/// once the user confirms it.
pub fn open(
    parent: &gtk::Window,
    items: Vec<TimelineItem>,
    places: SelectionPlaces,
    last: Option<Position>,
    atlas: LocalFuture<Atlas>,
    find: impl Fn(String) -> Found + 'static,
    on_set: impl Fn(Vec<ItemId>, Position) + 'static,
) {
    if items.is_empty() {
        return;
    }
    let started = Instant::now();
    let dialog = gtk::Window::builder()
        .title("Set Place")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .build();
    small_dialog::no_title_bar(&dialog);
    frame_profile::install(&dialog);
    let cancel = gtk::Button::with_label("Cancel");
    let confirm = gtk::Button::with_label("Set");
    confirm.add_css_class("suggested-action");

    let scope_line = gtk::Label::new(Some(&scope(&items, &places)));
    scope_line.set_wrap(true);
    scope_line.set_max_width_chars(36);
    scope_line.set_justify(gtk::Justification::Center);
    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some("Town"));
    let heading = gtk::Label::new(None);
    heading.add_css_class("dim-label");
    heading.set_xalign(0.0);
    let list = gtk::ListBox::new();
    list.add_css_class("place-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&list));
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_vexpand(true);
    let status = gtk::Label::new(None);
    status.add_css_class("dim-label");
    status.set_wrap(true);
    status.set_max_width_chars(36);
    status.set_valign(gtk::Align::Start);
    let results = gtk::Box::new(gtk::Orientation::Vertical, 6);
    results.set_vexpand(true);
    results.append(&heading);
    results.append(&scroller);
    results.append(&status);
    let hint = gtk::Label::new(Some(
        "Drag the marker, or click the map, to place it exactly.",
    ));
    hint.add_css_class("dim-label");
    hint.set_wrap(true);
    hint.set_max_width_chars(36);
    hint.set_justify(gtk::Justification::Center);

    // The panel over the map: today's dialog, and what moves the window.
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
    panel.add_css_class("place-panel");
    panel.add_css_class("small-dialog");
    panel.set_size_request(PANEL_WIDTH, -1);
    panel.append(&small_dialog::heading(&dialog));
    panel.append(&scope_line);
    panel.append(&entry);
    panel.append(&results);
    panel.append(&hint);
    panel.append(&small_dialog::buttons(&[&cancel, &confirm]));
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&panel));
    handle.set_halign(gtk::Align::Start);
    handle.set_margin_top(PANEL_MARGIN);
    handle.set_margin_bottom(PANEL_MARGIN);
    handle.set_margin_start(PANEL_MARGIN);

    let map = MapView::new();
    let covered = PANEL_WIDTH + 2 * PANEL_MARGIN;
    map.set_insets(covered, 0, 0, 0);
    let place_name = gtk::Label::new(None);
    place_name.add_css_class("place-name");
    let place_position = gtk::Label::new(None);
    place_position.add_css_class("place-position");
    let readout = gtk::Box::new(gtk::Orientation::Vertical, 0);
    readout.add_css_class("map-readout");
    readout.append(&place_name);
    readout.append(&place_position);
    readout.set_can_target(false);
    readout.set_visible(false);
    // In the middle of what the panel leaves of the map.
    readout.set_halign(gtk::Align::Center);
    readout.set_valign(gtk::Align::End);
    readout.set_margin_start(covered);
    readout.set_margin_bottom(14);
    let zoom = map_view::zoom_buttons(&map);
    zoom.set_halign(gtk::Align::End);
    zoom.set_valign(gtk::Align::End);
    zoom.set_margin_end(12);
    zoom.set_margin_bottom(14);
    let scale = map_view::scale_bar(&map);
    scale.set_halign(gtk::Align::End);
    scale.set_valign(gtk::Align::End);
    scale.set_margin_end(58);
    scale.set_margin_bottom(16);

    let frame = GlassFrame::new(&map);
    frame.add_css_class("place-map");
    frame.set_overflow(gtk::Overflow::Hidden);
    frame.set_size_request(SIZE.0, SIZE.1);
    frame.add_pane(&scale, Pane::Clear);
    frame.add_pane(
        &readout,
        Pane::Frosted {
            corner_radius: READOUT_RADIUS,
        },
    );
    frame.add_pane(
        &zoom,
        Pane::Frosted {
            corner_radius: ZOOM_RADIUS,
        },
    );
    frame.add_pane(
        &handle,
        Pane::Frosted {
            corner_radius: PANEL_RADIUS,
        },
    );
    dialog.set_child(Some(&frame));

    let changing: Vec<ItemId> = targets(&items, &places)
        .iter()
        .map(|item| item.id)
        .collect();
    // The place of the one item that has one: its marker shows it.
    let own = match (&items[..], &places.places[..]) {
        ([_], [place]) if places.unlocated.is_empty() => Some(place.position),
        _ => None,
    };
    let located: Vec<Position> = places.places.iter().map(|place| place.position).collect();
    // The places of the located items are offered to the others.
    let same = if places.unlocated.is_empty() {
        Vec::new()
    } else {
        places.places.into_iter().take(SAME_PLACES).collect()
    };
    let ui = Rc::new(Ui {
        entry: entry.clone(),
        heading,
        list: list.clone(),
        scroller,
        status,
        confirm: confirm.downgrade(),
        map: map.clone(),
        readout,
        place_name,
        place_position,
        names: RefCell::default(),
        chosen: Cell::new(None),
        by_hand: Cell::new(false),
        same,
        listed: RefCell::default(),
        search: Cell::new(0),
        find: Box::new(find),
    });
    confirm.set_sensitive(false);

    let weak = Rc::downgrade(&ui);
    list.connect_row_selected(move |_, row| {
        if let Some(ui) = weak.upgrade() {
            ui.selected(row);
        }
    });
    ui.search();
    // What the map opens on, whatever the list selected first.
    if let Some(own) = own {
        map.set_marker(Some(own));
        map.show_place(own);
        ui.read_out(Some(own));
    } else if !located.is_empty() {
        map.show_places(&located);
    } else if let Some(last) = last {
        map.show_place(last);
    } else {
        map.show_world();
    }

    let weak = Rc::downgrade(&ui);
    glib::spawn_future_local(async move {
        let atlas = atlas.await;
        if let Some(ui) = weak.upgrade() {
            ui.names.replace(atlas.names.clone());
            ui.map.set_atlas(atlas.outlines, atlas.names);
            // Now with the town's name.
            ui.read_out(ui.map.marker());
        }
    });
    let weak = Rc::downgrade(&ui);
    map.connect_marker_moved(move |position| {
        if let Some(ui) = weak.upgrade() {
            ui.placed_by_hand(position);
        }
    });
    let button = confirm.downgrade();
    map.connect_activated(move || {
        if let Some(confirm) = button.upgrade() {
            confirm.emit_clicked();
        }
    });
    // Tab: the field, the list, the marker, the buttons.
    tab_order(&list, None, Some(map.upcast_ref()));
    tab_order(&map, Some(list.upcast_ref()), Some(cancel.upcast_ref()));
    tab_order(&cancel, Some(map.upcast_ref()), None);

    let weak = Rc::downgrade(&ui);
    entry.connect_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.search();
        }
    });
    // Up and Down, in the field, move in the list.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(&ui);
    keys.connect_key_pressed(move |_, key, _, _| {
        let delta = match key {
            gdk::Key::Down | gdk::Key::KP_Down => 1,
            gdk::Key::Up | gdk::Key::KP_Up => -1,
            _ => return glib::Propagation::Proceed,
        };
        if let Some(ui) = weak.upgrade() {
            ui.move_selection(delta);
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);
    // Enter in the field sets the place chosen; a click on a town, or
    // Enter on it, sets that one.
    let button = confirm.downgrade();
    entry.connect_activate(move |_| {
        if let Some(confirm) = button.upgrade() {
            confirm.emit_clicked();
        }
    });
    let button = confirm.downgrade();
    list.connect_row_activated(move |list, row| {
        list.select_row(Some(row));
        if let Some(confirm) = button.upgrade() {
            confirm.emit_clicked();
        }
    });
    // The search field takes Esc for itself: it closes the dialog.
    let weak = dialog.downgrade();
    entry.connect_stop_search(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    dialog.add_controller(escape);

    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    let weak = dialog.downgrade();
    confirm.connect_clicked(move |_| {
        let Some(position) = ui.chosen.get() else {
            return;
        };
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
        on_set(changing.clone(), position);
    });

    dialog.present();
    entry.grab_focus();
    frame_profile::next_paint(&dialog, started, "place dialog: opened".to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{ImportBatch, LocalDateTime};

    fn item(id: u64, video: bool) -> TimelineItem {
        TimelineItem {
            id: ItemId(id),
            captured_at: LocalDateTime(0),
            aspect_ratio: 1.5,
            kind: if video {
                MediaKind::Video {
                    duration: std::time::Duration::from_secs(3),
                }
            } else {
                MediaKind::Photo
            },
            favourite: false,
            hidden: false,
            dated: true,
            located: false,
            import: ImportBatch(0),
            replaced: false,
        }
    }

    fn places(unlocated: &[u64], located: usize) -> SelectionPlaces {
        SelectionPlaces {
            unlocated: unlocated.iter().copied().map(ItemId).collect(),
            located,
            places: Vec::new(),
        }
    }

    #[test]
    fn only_the_items_without_a_place_change_unless_all_have_one() {
        let items = [item(1, false), item(2, false), item(3, true)];
        let ids =
            |items: Vec<TimelineItem>| -> Vec<u64> { items.iter().map(|item| item.id.0).collect() };
        assert_eq!(ids(targets(&items, &places(&[1, 2, 3], 0))), [1, 2, 3]);
        assert_eq!(ids(targets(&items, &places(&[1, 3], 1))), [1, 3]);
        // Each has a place: it is replaced.
        assert_eq!(ids(targets(&items, &places(&[], 3))), [1, 2, 3]);
    }

    #[test]
    fn the_dialog_says_which_items_change() {
        let items = [item(1, false), item(2, false), item(3, true)];
        assert_eq!(
            scope(&items, &places(&[1, 2, 3], 0)),
            "Where these 2 photos and 1 video were taken."
        );
        assert_eq!(
            scope(&items[..1], &places(&[1], 0)),
            "Where this photo was taken."
        );
        assert_eq!(
            scope(&items[2..], &places(&[3], 0)),
            "Where this video was taken."
        );
        assert_eq!(
            scope(&items, &places(&[1, 2], 1)),
            "Where 2 photos without a place were taken. The other keeps its own."
        );
        assert_eq!(
            scope(&items, &places(&[3], 2)),
            "Where 1 video without a place was taken. The 2 others keep theirs."
        );
        assert_eq!(
            scope(&items, &places(&[], 3)),
            "These 2 photos and 1 video already have a place: the one chosen replaces theirs."
        );
        assert_eq!(
            scope(&items[..1], &places(&[], 1)),
            "This photo already has a place: the one chosen replaces it."
        );
    }

    #[test]
    fn the_note_counts_photos_and_videos() {
        let items = [item(1, false), item(2, false), item(3, true)];
        assert_eq!(
            changed_what(&items),
            "set the place of 2 photos and 1 video"
        );
        assert_eq!(changed_what(&items[..1]), "set the place of 1 photo");
    }
}
