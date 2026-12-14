// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Set place…", for one item or a selection: one small dialog. Old prints
//! scanned years later, and pictures from cameras without GPS, carry no
//! position: the user types a town, picks it under the field, and the
//! items get that town's position. No map.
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

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

use gtk::{gdk, glib, prelude::*};

use crate::{
    format, small_dialog,
    source::{ItemId, LocalFuture, MediaKind, PlaceChoice, SelectionPlaces, TimelineItem},
};

/// How many places of the selection the dialog offers.
const SAME_PLACES: usize = 5;

/// The height of what is under the field, heading, list or status alike:
/// the buttons never move as it changes.
const LIST_HEIGHT: i32 = 232;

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
        self.selected();
    }

    /// The Set button works while a place is selected.
    fn selected(&self) {
        if let Some(confirm) = self.confirm.upgrade() {
            confirm.set_sensitive(self.chosen().is_some());
        }
    }

    /// The place selected in the list.
    fn chosen(&self) -> Option<PlaceChoice> {
        let row = self.list.selected_row()?;
        self.listed.borrow().get(row.index() as usize).cloned()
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
        // place listed for another name.
        self.list.unselect_all();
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

/// Opens the dialog over `parent` for `items`, in timeline order, taken
/// where `places` says. `find` gives the towns whose name starts with a
/// text. `on_set` gets the ids of the items to change ([`targets`]) and
/// the place chosen once the user confirms it.
pub fn open(
    parent: &gtk::Window,
    items: Vec<TimelineItem>,
    places: SelectionPlaces,
    find: impl Fn(String) -> Found + 'static,
    on_set: impl Fn(Vec<ItemId>, PlaceChoice) + 'static,
) {
    if items.is_empty() {
        return;
    }
    let dialog = gtk::Window::builder()
        .title("Set Place")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .build();
    let cancel = gtk::Button::with_label("Cancel");
    let confirm = gtk::Button::with_label("Set");
    confirm.add_css_class("suggested-action");

    let scope_line = gtk::Label::new(Some(&scope(&items, &places)));
    scope_line.set_wrap(true);
    scope_line.set_max_width_chars(44);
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
    status.set_max_width_chars(44);
    status.set_valign(gtk::Align::Start);
    let results = gtk::Box::new(gtk::Orientation::Vertical, 6);
    results.set_size_request(-1, LIST_HEIGHT);
    results.append(&heading);
    results.append(&scroller);
    results.append(&status);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_size_request(400, -1);
    content.append(&scope_line);
    content.append(&entry);
    content.append(&results);
    small_dialog::frame(&dialog, &content, &[&cancel, &confirm]);

    let changing: Vec<ItemId> = targets(&items, &places)
        .iter()
        .map(|item| item.id)
        .collect();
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
        same,
        listed: RefCell::default(),
        search: Cell::new(0),
        find: Box::new(find),
    });
    ui.search();

    let weak = Rc::downgrade(&ui);
    entry.connect_changed(move |_| {
        if let Some(ui) = weak.upgrade() {
            ui.search();
        }
    });
    let weak = Rc::downgrade(&ui);
    list.connect_row_selected(move |_, _| {
        if let Some(ui) = weak.upgrade() {
            ui.selected();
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
    // Enter in the field sets the place selected; a click on a place, or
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
        let Some(place) = ui.chosen() else {
            return;
        };
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
        on_set(changing.clone(), place);
    });

    dialog.present();
    entry.grab_focus();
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
