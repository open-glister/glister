// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Set place…": Ctrl+Shift+P on a selection or on the picture viewed
//! opens the dialog, which changes only the items without a place when
//! there are some, offers them the places of the others, lists the towns
//! of the name typed, and sets the one chosen; the note's Undo puts back
//! what each item held.

use std::{rc::Rc, time::Duration};

use gtk::{gdk, glib, glib::translate::IntoGlib, prelude::*};

use super::{
    NONE, SHIFT, SmallLibrary, button_labelled, click, click_button, descendants, generate_items,
    label_shown, open_first_photo, press_shortcut, run_for, shown_timeline, small_window,
    undo_button,
};
use crate::source::{ItemId, PlaceChoice, Position};

/// The towns the test library's place index holds, with their latitude
/// and longitude.
pub(super) const TOWNS: [(&str, f64, f64); 3] = [
    ("Lyon, Auvergne-Rhône-Alpes, France", 45.76, 4.84),
    ("Paris, Île-de-France, France", 48.86, 2.35),
    ("Paris, Texas, United States", 33.66, -95.55),
];

pub(super) fn town((label, latitude, longitude): (&str, f64, f64)) -> PlaceChoice {
    PlaceChoice {
        label: label.to_owned(),
        position: Position {
            latitude,
            longitude,
        },
    }
}

/// The "Set place…" dialog shown over `parent`.
fn place_dialog(parent: &gtk::ApplicationWindow) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast::<gtk::Window>().ok())
        .find(|window| {
            window.is_visible()
                && window.title().as_deref() == Some("Set Place")
                && window.transient_for().as_ref() == Some(parent.upcast_ref())
        })
}

fn field(dialog: &gtk::Widget) -> gtk::SearchEntry {
    descendants::<gtk::SearchEntry>(dialog)
        .pop()
        .expect("the field")
}

/// Types `text` into the dialog's field, as the keyboard would.
fn type_town(dialog: &gtk::Widget, text: &str) {
    field(dialog).set_text(text);
    run_for(Duration::from_millis(50));
}

/// The places the dialog lists, in its order, and the index of the one
/// selected.
fn listed(dialog: &gtk::Widget) -> (Vec<String>, Option<i32>) {
    let list = descendants::<gtk::ListBox>(dialog).pop().expect("the list");
    let mut rows = Vec::new();
    while let Some(row) = list.row_at_index(rows.len() as i32) {
        rows.push(row.tooltip_text().expect("a place").to_string());
    }
    let rows = if list.is_drawable() { rows } else { Vec::new() };
    (rows, list.selected_row().map(|row| row.index()))
}

/// Down in the dialog's field.
fn press_down(dialog: &gtk::Widget) {
    let entry = field(dialog);
    let keys = entry
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .expect("the field's keys");
    keys.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk::Key::Down.into_glib(),
            &0u32,
            &gdk::ModifierType::empty(),
        ],
    );
    run_for(Duration::from_millis(20));
}

/// Enter in the dialog's field.
fn press_enter(dialog: &gtk::Widget) {
    field(dialog).emit_by_name::<()>("activate", &[]);
    run_for(Duration::from_millis(100));
}

#[gtk::test]
fn ctrl_shift_p_sets_the_place_of_the_items_without_one_and_undo_takes_it_back() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let lyon = town(TOWNS[0]).position;
    library.positions.borrow_mut().insert(items[1].id, lyon);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    // Nothing selected: nothing to place.
    assert!(!press_shortcut(&window, "<Shift><Control>p"));
    assert!(place_dialog(&window).is_none());
    click(&view, 0, NONE);
    click(&view, 2, SHIFT);
    let without: Vec<ItemId> = vec![items[0].id, items[2].id];

    assert!(press_shortcut(&window, "<Shift><Control>p"));
    run_for(Duration::from_millis(100));
    let dialog = place_dialog(&window)
        .expect("the dialog")
        .upcast::<gtk::Widget>();
    // The field has the focus; the two without a place are to change, and
    // the third one's place is offered first.
    let focus = dialog
        .downcast_ref::<gtk::Window>()
        .and_then(GtkWindowExt::focus)
        .expect("a focus");
    assert!(focus.is_ancestor(&field(&dialog)), "{focus:?}");
    assert!(label_shown(
        &dialog,
        "Where 2 photos without a place were taken. The other keeps its own."
    ));
    assert!(label_shown(&dialog, "Same place as a selected picture"));
    assert_eq!(
        listed(&dialog),
        (
            vec!["Lyon, Auvergne-Rhône-Alpes, France".to_owned()],
            Some(0)
        )
    );

    // Enter before the towns of the name typed are found does not set the
    // place still listed.
    field(&dialog).set_text("z");
    field(&dialog).emit_by_name::<()>("activate", &[]);
    assert!(library.places_set.borrow().is_empty());

    // A name nothing has: nothing to set, and Enter does nothing.
    type_town(&dialog, "zz");
    assert!(label_shown(&dialog, "No town of that name."));
    let set = button_labelled(&dialog, "Set").expect("Set");
    assert!(!set.is_sensitive());
    press_enter(&dialog);
    assert!(place_dialog(&window).is_some());
    assert!(library.places_set.borrow().is_empty());

    // The towns of the name typed, the first selected; Down moves on.
    type_town(&dialog, "par");
    assert_eq!(
        listed(&dialog),
        (
            vec![
                "Paris, Île-de-France, France".to_owned(),
                "Paris, Texas, United States".to_owned()
            ],
            Some(0)
        )
    );
    assert!(set.is_sensitive());
    press_down(&dialog);
    assert_eq!(listed(&dialog).1, Some(1));
    press_down(&dialog);
    assert_eq!(listed(&dialog).1, Some(1), "the last one");
    drop(set);
    press_enter(&dialog);

    assert!(place_dialog(&window).is_none());
    let texas = town(TOWNS[2]).position;
    assert_eq!(*library.places_set.borrow(), [(without.clone(), texas)]);
    assert_eq!(library.positions.borrow()[&items[1].id], lyon);
    assert!(label_shown(&root, "Set the place of 2 photos."));

    // Undo: none again, from what the change reported.
    undo_button(&root).expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));
    let restored: Vec<_> = library
        .restored_places
        .borrow()
        .last()
        .expect("put back")
        .iter()
        .map(|place| (place.id, place.position))
        .collect();
    assert_eq!(restored, [(without[0], None), (without[1], None)]);
    assert_eq!(library.positions.borrow().len(), 1);
    assert!(label_shown(&root, "Undid: set the place of 2 photos."));

    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert_eq!(library.positions.borrow()[&without[0]], texas);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn items_that_all_have_a_place_get_the_one_clicked_and_the_same_place_changes_nothing() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let lyon = town(TOWNS[0]).position;
    for item in &items[..2] {
        library.positions.borrow_mut().insert(item.id, lyon);
    }
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    click(&view, 1, SHIFT);
    let ids: Vec<ItemId> = vec![items[0].id, items[1].id];
    let open = || {
        assert!(press_shortcut(&window, "<Shift><Control>p"));
        run_for(Duration::from_millis(100));
        place_dialog(&window)
            .expect("the dialog")
            .upcast::<gtk::Widget>()
    };
    let click_row = |dialog: &gtk::Widget, index: i32| {
        let list = descendants::<gtk::ListBox>(dialog).pop().expect("the list");
        let row = list.row_at_index(index).expect("the row");
        list.emit_by_name::<()>("row-activated", &[&row]);
        run_for(Duration::from_millis(100));
    };

    let dialog = open();
    // Their place is replaced, and said so; nothing is offered yet.
    assert!(label_shown(
        &dialog,
        "These 2 photos already have a place: the one chosen replaces theirs."
    ));
    assert!(label_shown(&dialog, "Type the first letters of a town."));
    assert!(!button_labelled(&dialog, "Set").expect("Set").is_sensitive());
    type_town(&dialog, "PARIS");
    click_row(&dialog, 0);
    assert!(place_dialog(&window).is_none());
    let paris = town(TOWNS[1]).position;
    assert_eq!(*library.places_set.borrow(), [(ids.clone(), paris)]);
    assert!(label_shown(&root, "Set the place of 2 photos."));

    // The same place again: nothing to undo, and the history stays.
    let dialog = open();
    type_town(&dialog, "paris");
    click_row(&dialog, 0);
    assert!(label_shown(&root, "Already at that place."));
    assert!(press_shortcut(&window, "<Control>z"));
    assert_eq!(library.positions.borrow()[&ids[0]], lyon);

    // Cancel and Esc change nothing.
    let dialog = open();
    click_button(&dialog, "Cancel");
    assert!(place_dialog(&window).is_none());
    let dialog = open();
    field(&dialog).emit_by_name::<()>("stop-search", &[]);
    run_for(Duration::from_millis(100));
    assert!(place_dialog(&window).is_none());
    assert_eq!(library.places_set.borrow().len(), 2);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_sets_the_place_of_its_picture_and_a_closed_dialog_is_freed() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    let photo = items
        .iter()
        .find(|item| item.kind == crate::source::MediaKind::Photo)
        .expect("a photo")
        .id;

    // Closed by Cancel, then by Enter setting the place.
    for confirm in [false, true] {
        assert!(press_shortcut(&window, "<Shift><Control>p"));
        run_for(Duration::from_millis(100));
        let dialog = place_dialog(&window).expect("the dialog");
        assert!(label_shown(
            dialog.upcast_ref(),
            "Where this photo was taken."
        ));
        let entry = field(dialog.upcast_ref());
        let (dialog_ref, entry_ref): (glib::WeakRef<_>, glib::WeakRef<_>) =
            (dialog.downgrade(), entry.downgrade());
        drop(entry);
        if confirm {
            type_town(dialog.upcast_ref(), "lyon");
            press_enter(dialog.upcast_ref());
        } else {
            click_button(dialog.upcast_ref(), "Cancel");
        }
        drop(dialog);
        run_for(Duration::from_millis(100));
        assert!(dialog_ref.upgrade().is_none(), "confirm: {confirm}");
        assert!(entry_ref.upgrade().is_none(), "confirm: {confirm}");
    }
    assert_eq!(
        *library.places_set.borrow(),
        [(vec![photo], town(TOWNS[0]).position)]
    );
    window.close();
    run_for(Duration::from_millis(50));
}
