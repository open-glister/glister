// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Set place…": Ctrl+Shift+P on a selection or on the picture viewed
//! opens the dialog, which changes only the items without a place when
//! there are some, offers them the places of the others, lists the towns
//! of the name typed, and sets the one chosen; the note's Undo puts back
//! what each item held. Its map: a town chosen drops the marker on it, a
//! click or a drag puts it anywhere, the keyboard moves it, and the
//! position set is the marker's own.

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use glister_places::{
    Entry, Places, build_index,
    map::{GRID, Layer, Names, Outlines, build, project},
};
use gtk::{gdk, glib, glib::translate::IntoGlib, prelude::*};

use super::{
    NONE, SHIFT, SmallLibrary, button_labelled, click, click_button, descendants, generate_items,
    label_shown, open_first_photo, press_shortcut, run_for, shown_timeline, small_window,
    undo_button,
};
use crate::{
    format,
    map_view::MapView,
    source::{Atlas, ItemId, PlaceChoice, Position},
};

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

/// What the test library's map draws: the towns of [`TOWNS`], and land
/// around those of France.
pub(super) fn atlas() -> Atlas {
    let entries: Vec<Entry> = TOWNS
        .iter()
        .map(|&(label, latitude, longitude)| {
            let mut names = label.split(", ").map(str::to_owned);
            Entry {
                latitude,
                longitude,
                name: names.next().expect("a town"),
                region: names.next(),
                country: names.next().expect("a country"),
                population: 500_000,
            }
        })
        .collect();
    let places = Places::from_bytes(&build_index(&entries)).expect("an index");
    let corner = |latitude: f64, longitude: f64| {
        let (x, y) = project(latitude, longitude);
        [(x * GRID) as i32, (y * GRID) as i32]
    };
    let mut level = build::LevelSource::new(0.0, 2);
    level.shapes[Layer::Land as usize].push(vec![
        corner(51.0, -5.0),
        corner(51.0, 8.0),
        corner(42.0, 8.0),
        corner(42.0, -5.0),
    ]);
    let outlines =
        Outlines::from_bytes(&build::encode(&[level], &[]).expect("a map")).expect("it reads");
    Atlas {
        outlines: Some(Arc::new(outlines)),
        names: Some(Arc::new(Names::new(Arc::new(places), &[]))),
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

/// The dialog's map.
fn map_of(dialog: &gtk::Widget) -> MapView {
    descendants::<MapView>(dialog).pop().expect("the map")
}

/// Opens the dialog on what is selected or viewed.
fn open_dialog(window: &gtk::ApplicationWindow) -> gtk::Widget {
    assert!(press_shortcut(window, "<Shift><Control>p"));
    run_for(Duration::from_millis(100));
    place_dialog(window)
        .expect("the dialog")
        .upcast::<gtk::Widget>()
}

/// The gesture that pans the map and moves its marker.
fn drag_gesture(map: &MapView) -> gtk::GestureDrag {
    map.observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::GestureDrag>().ok())
        .expect("the map's drag")
}

/// Presses at `from` on the map, moves by `by`, and releases.
fn drag_on_map(map: &MapView, from: (f64, f64), by: (f64, f64)) {
    let drag = drag_gesture(map);
    drag.emit_by_name::<()>("drag-begin", &[&from.0, &from.1]);
    if by != (0.0, 0.0) {
        drag.emit_by_name::<()>("drag-update", &[&(by.0 / 2.0), &(by.1 / 2.0)]);
        drag.emit_by_name::<()>("drag-update", &[&by.0, &by.1]);
    }
    drag.emit_by_name::<()>("drag-end", &[&by.0, &by.1]);
    run_for(Duration::from_millis(20));
}

/// Presses `key` on `widget`, as the keyboard would with the focus on
/// it: whether one of its handlers took it.
pub(super) fn press_key(
    widget: &impl IsA<gtk::Widget>,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
) -> bool {
    let taken = widget
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::EventControllerKey>().ok())
        .any(|keys| {
            keys.emit_by_name::<bool>("key-pressed", &[&key.into_glib(), &0u32, &modifiers])
        });
    run_for(Duration::from_millis(20));
    taken
}

/// Whether two positions are the same to about a metre.
fn same_place(a: Position, b: Position) -> bool {
    (a.latitude - b.latitude).abs() < 1e-5 && (a.longitude - b.longitude).abs() < 1e-5
}

/// Whether two points of the map's widget are the same to a tenth of a
/// pixel.
fn same_point(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1
}

#[gtk::test]
fn the_marker_sets_an_exact_position_by_pointer_and_keyboard_and_undo_takes_it_back() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    let set = button_labelled(&dialog, "Set").expect("Set");
    // No place anywhere: the whole world, no marker, nothing to set.
    assert!(map.marker().is_none());
    assert!(!set.is_sensitive());
    assert!(map.metres_per_pixel() > 20_000.0);
    assert!(label_shown(
        &dialog,
        "Drag the marker, or click the map, to place it exactly."
    ));

    // A town chosen: the marker is on it, the map there, in the middle
    // of what the panel leaves of it, and the line names it.
    type_town(&dialog, "lyon");
    let lyon = town(TOWNS[0]).position;
    assert!(same_place(map.marker().expect("a marker"), lyon));
    assert!(same_place(map.centre(), lyon));
    assert!((map.metres_per_pixel() - 120.0).abs() < 0.01);
    let (x, y) = map.pixels_of(lyon);
    assert!(same_point((x, y), (640.0, 300.0)), "{x} {y}");
    assert!(label_shown(&dialog, "Lyon, Auvergne-Rhône-Alpes, France"));
    assert!(label_shown(&dialog, "45.7600° N, 4.8400° E"));
    assert_eq!(listed(&dialog).1, Some(0));
    assert!(set.is_sensitive());

    // A click on the map drops the marker there: 50 pixels east are
    // 6 km, 30 north 3.6 km. No town is selected any more, Set stays on,
    // and the line gives the nearest town and the new position.
    drag_on_map(&map, (x + 50.0, y - 30.0), (0.0, 0.0));
    let clicked = map.marker().expect("a marker");
    let km = |to: Position| {
        glister_places::distance_km((lyon.latitude, lyon.longitude), (to.latitude, to.longitude))
    };
    let east = Position {
        latitude: lyon.latitude,
        ..clicked
    };
    let north = Position {
        longitude: lyon.longitude,
        ..clicked
    };
    assert!((km(east) - 6.0).abs() < 0.05, "{}", km(east));
    assert!((km(north) - 3.6).abs() < 0.05, "{}", km(north));
    assert!(clicked.longitude > lyon.longitude && clicked.latitude > lyon.latitude);
    assert_eq!(listed(&dialog).1, None);
    assert!(set.is_sensitive());
    assert!(label_shown(&dialog, "Lyon, Auvergne-Rhône-Alpes, France"));
    assert!(label_shown(&dialog, &format::coordinates(clicked)));
    assert!(same_place(map.centre(), lyon), "the map stays");

    // A name typed again: nothing to set until a town is found, which
    // replaces the marker put by hand. Dropped there again.
    field(&dialog).set_text("ly");
    assert!(!set.is_sensitive());
    assert!(map.marker().is_none());
    run_for(Duration::from_millis(50));
    assert!(same_place(map.marker().expect("a marker"), lyon));
    drag_on_map(&map, (x + 50.0, y - 30.0), (0.0, 0.0));
    assert_eq!(map.marker(), Some(clicked));

    // Dragging the marker, held by its head, moves it as far; dragging
    // the map pans it under the marker.
    drag_on_map(&map, (x + 53.0, y - 50.0), (20.0, 10.0));
    let dragged = map.marker().expect("a marker");
    assert!(same_point(map.pixels_of(dragged), (x + 70.0, y - 20.0)));
    drag_on_map(&map, (x - 200.0, y + 100.0), (-30.0, 12.0));
    assert_eq!(map.marker(), Some(dragged));
    assert!(same_point(map.pixels_of(lyon), (x - 30.0, y + 12.0)));
    assert!(same_point(map.pixels_of(dragged), (x + 40.0, y - 8.0)));

    // The arrows move the marker 10 pixels, and 1 with Shift.
    assert!(press_key(&map, gdk::Key::Right, NONE));
    assert!(press_key(&map, gdk::Key::Down, SHIFT));
    assert!(press_key(&map, gdk::Key::Up, NONE));
    assert!(press_key(&map, gdk::Key::Left, SHIFT));
    let moved = map.marker().expect("a marker");
    assert!(same_point(map.pixels_of(moved), (x + 49.0, y - 17.0)));
    // + and - zoom on the marker, easing there in a moment, no closer
    // than 60 m a pixel.
    let eased = |key| {
        assert!(press_key(&map, key, NONE));
        run_for(Duration::from_millis(300));
    };
    eased(gdk::Key::plus);
    assert!((map.metres_per_pixel() - 60.0).abs() < 0.5);
    assert!(same_point(map.pixels_of(moved), (x + 49.0, y - 17.0)));
    eased(gdk::Key::plus);
    assert!((map.metres_per_pixel() - 60.0).abs() < 0.5);
    eased(gdk::Key::minus);
    assert!((map.metres_per_pixel() - 120.0).abs() < 1.0);
    assert_eq!(map.marker(), Some(moved));
    assert!(label_shown(&dialog, &format::coordinates(moved)));

    // Enter on the marker sets its exact position.
    drop(set);
    assert!(press_key(&map, gdk::Key::Return, NONE));
    drop(map);
    drop(dialog);
    run_for(Duration::from_millis(100));
    assert!(place_dialog(&window).is_none());
    assert_eq!(*library.places_set.borrow(), [(vec![items[0].id], moved)]);
    assert_eq!(library.positions.borrow()[&items[0].id], moved);
    assert!(label_shown(&root, "Set the place of 1 photo."));

    // Undo: no place again.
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
    assert_eq!(restored, [(items[0].id, None)]);
    assert!(library.positions.borrow().is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_map_opens_on_the_places_the_selection_has_or_where_one_was_last_set() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (lyon, paris) = (town(TOWNS[0]).position, town(TOWNS[1]).position);
    library.positions.borrow_mut().insert(items[0].id, lyon);
    library.positions.borrow_mut().insert(items[1].id, paris);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let in_view = |map: &MapView, place: Position| {
        let (x, y) = map.pixels_of(place);
        (340.0..940.0).contains(&x) && (0.0..600.0).contains(&y)
    };

    // One item with a place: its marker shows it, named under the map,
    // and there is nothing to set yet.
    click(&view, 0, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    assert!(same_place(map.marker().expect("a marker"), lyon));
    assert!(same_place(map.centre(), lyon));
    assert!((map.metres_per_pixel() - 120.0).abs() < 0.01);
    assert!(label_shown(&dialog, "Lyon, Auvergne-Rhône-Alpes, France"));
    assert!(!button_labelled(&dialog, "Set").expect("Set").is_sensitive());
    // A name no town has leaves that marker, and nothing to set.
    type_town(&dialog, "zz");
    assert!(same_place(map.marker().expect("a marker"), lyon));
    assert!(!button_labelled(&dialog, "Set").expect("Set").is_sensitive());
    click_button(&dialog, "Cancel");

    // Items with places and one without: the map holds their places,
    // and the marker is on the first offered.
    click(&view, 0, NONE);
    click(&view, 2, SHIFT);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    assert!(in_view(&map, lyon) && in_view(&map, paris));
    assert!(map.metres_per_pixel() > 500.0);
    assert!(same_place(map.marker().expect("a marker"), lyon));
    assert!(button_labelled(&dialog, "Set").expect("Set").is_sensitive());
    click_button(&dialog, "Cancel");

    // An item without a place, and none set before: the world.
    click(&view, 5, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    assert!(map.metres_per_pixel() > 20_000.0);
    assert!(map.marker().is_none());
    type_town(&dialog, "par");
    press_enter(&dialog);
    assert_eq!(library.positions.borrow()[&items[5].id], paris);

    // The next one opens where that was set, without a marker.
    click(&view, 6, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    assert!(same_place(map.centre(), paris));
    assert!((map.metres_per_pixel() - 120.0).abs() < 0.01);
    assert!(map.marker().is_none());
    assert!(!button_labelled(&dialog, "Set").expect("Set").is_sensitive());
    click_button(&dialog, "Cancel");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn tab_reaches_the_marker_between_the_list_and_the_buttons_and_the_map_follows_it() {
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    click(&shown_timeline(&root), 0, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    type_town(&dialog, "lyon");
    let focus = || {
        dialog
            .downcast_ref::<gtk::Window>()
            .and_then(GtkWindowExt::focus)
            .expect("a focus")
    };
    let list = descendants::<gtk::ListBox>(&dialog)
        .pop()
        .expect("the list");
    let cancel = button_labelled(&dialog, "Cancel").expect("Cancel");

    assert!(press_key(&list, gdk::Key::Tab, NONE));
    assert_eq!(focus(), *map.upcast_ref::<gtk::Widget>());
    assert!(press_key(&map, gdk::Key::Tab, NONE));
    assert_eq!(focus(), *cancel.upcast_ref::<gtk::Widget>());
    assert!(press_key(&cancel, gdk::Key::ISO_Left_Tab, SHIFT));
    assert_eq!(focus(), *map.upcast_ref::<gtk::Widget>());
    assert!(press_key(&map, gdk::Key::ISO_Left_Tab, SHIFT));
    assert!(focus().is_ancestor(&list) || focus() == *list.upcast_ref::<gtk::Widget>());
    // Tab from the buttons, and back from the list, go where they did.
    assert!(!press_key(&cancel, gdk::Key::Tab, NONE));
    assert!(!press_key(&list, gdk::Key::ISO_Left_Tab, SHIFT));

    // The marker is in the middle; 40 steps to the right would take it
    // 100 pixels past the edge. The map follows: it stays 48 pixels
    // inside, and the map shows what is further east.
    let lyon = town(TOWNS[0]).position;
    for _ in 0..40 {
        assert!(press_key(&map, gdk::Key::Right, NONE));
    }
    let marker = map.marker().expect("a marker");
    let (x, y) = map.pixels_of(marker);
    assert!(same_point((x, y), (940.0 - 48.0, 300.0)), "{x} {y}");
    assert!(same_point(map.pixels_of(lyon), (492.0, 300.0)));
    assert!(map.centre().longitude > lyon.longitude);
    // 400 pixels east at 120 m a pixel.
    let km = glister_places::distance_km(
        (lyon.latitude, lyon.longitude),
        (marker.latitude, marker.longitude),
    );
    assert!((km - 48.0).abs() < 0.2, "{km}");
    click_button(&dialog, "Cancel");
    window.close();
    run_for(Duration::from_millis(50));
}

/// What the map draws, from the files `cargo xtask fetch-places` and
/// `cargo xtask fetch-map` write.
pub(super) fn installed_atlas() -> Atlas {
    let places = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../places");
    let index = Places::load(&places.join("places.bin")).expect("the place index");
    let outlines = Outlines::load(&places.join("map.bin")).expect("the map");
    let names = Names::new(Arc::new(index), outlines.labels());
    Atlas {
        names: Some(Arc::new(names)),
        outlines: Some(Arc::new(outlines)),
    }
}

/// The dialog's first paint, three times, then frame times while its map
/// pans at 1,250 px/s, back and forth, at the zooms of the mockups and the
/// widest: the `--profile` lines. Run alone, on an idle machine:
/// `tools/isolated cargo test --release -p glister-ui-gtk -- --ignored
/// --nocapture panning_the_map`.
#[gtk::test]
#[ignore = "a measurement; needs `cargo xtask fetch-places` and `fetch-map`"]
fn panning_the_map_frame_times() {
    const SPEED: f64 = 1250.0;
    glister_profiler::enable();
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items));
    library.atlas.replace(installed_atlas());
    let (window, root) = small_window(Rc::clone(&library));
    click(&shown_timeline(&root), 0, NONE);
    for _ in 0..3 {
        let dialog = open_dialog(&window);
        run_for(Duration::from_millis(400));
        click_button(&dialog, "Cancel");
        run_for(Duration::from_millis(200));
    }
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    type_town(&dialog, "lyon");
    for metres_per_pixel in [120.0, 538.0, 2_200.0, 9_000.0, 1e9] {
        let zoom = glister_places::map::zoom_for(metres_per_pixel, 45.76);
        map.zoom_by(zoom - map.zoom());
        run_for(Duration::from_millis(500));
        eprintln!("{:.0} m a pixel:", map.metres_per_pixel());
        let last = std::cell::Cell::new(None::<i64>);
        let panning = map.add_tick_callback(move |map, clock| {
            let now = clock.frame_time();
            if let Some(last) = last.replace(Some(now)) {
                // East for a second, then west.
                let east = (now / 1_000_000) % 2 == 0;
                let step = SPEED * (now - last) as f64 / 1e6;
                map.pan_by(if east { -step } else { step }, 0.0);
            }
            glib::ControlFlow::Continue
        });
        run_for(Duration::from_secs(4));
        panning.remove();
    }
    window.close();
    run_for(Duration::from_millis(50));
}

/// Frame times while the map zooms between a country (2.2 km a pixel)
/// and a town (120 m a pixel) about Lyon: for 8 s smoothly, two zooms a
/// second in then out, as a pinch or a touchpad does; for 8 s by notches
/// of the wheel, four a second; then for 4 s by a wheel spun, a notch each
/// 30 ms. The `--profile` lines. Run alone,
/// on an idle machine: `tools/isolated cargo test --release -p
/// glister-ui-gtk -- --ignored --nocapture zooming_the_map`.
#[gtk::test]
#[ignore = "a measurement; needs `cargo xtask fetch-places` and `fetch-map`"]
fn zooming_the_map_frame_times() {
    const ZOOMS_PER_SECOND: f64 = 2.0;
    const NOTCH: Duration = Duration::from_millis(250);
    // A wheel spun: notches faster than the zoom eases.
    const SPUN: Duration = Duration::from_millis(30);
    glister_profiler::enable();
    let items = generate_items(60, 7);
    let library = Rc::new(SmallLibrary::new(items));
    library.atlas.replace(installed_atlas());
    let (window, root) = small_window(Rc::clone(&library));
    click(&shown_timeline(&root), 0, NONE);
    let dialog = open_dialog(&window);
    let map = map_of(&dialog);
    type_town(&dialog, "lyon");
    let town = glister_places::map::zoom_for(120.0, 45.76);
    let country = glister_places::map::zoom_for(2_200.0, 45.76);
    map.zoom_by(country - map.zoom());
    run_for(Duration::from_millis(800));

    eprintln!("smoothly, {ZOOMS_PER_SECOND} zooms a second:");
    // A pinch: its fingers spread apart, then closer, again and again.
    let pinch = map
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::GestureZoom>().ok())
        .expect("the map's pinch");
    pinch.emit_by_name::<()>("begin", &[&None::<gdk::EventSequence>]);
    let inwards = Rc::new(Cell::new(true));
    let spread = Cell::new(0.0_f64);
    let last = Cell::new(None::<i64>);
    let turning = Rc::clone(&inwards);
    let fingers = pinch.clone();
    let zooming = map.add_tick_callback(move |map, clock| {
        let now = clock.frame_time();
        if let Some(last) = last.replace(Some(now)) {
            let step = ZOOMS_PER_SECOND * (now - last) as f64 / 1e6;
            if map.zoom() >= town {
                turning.set(false);
            } else if map.zoom() <= country {
                turning.set(true);
            }
            spread.set(spread.get() + if turning.get() { step } else { -step });
            fingers.emit_by_name::<()>("scale-changed", &[&spread.get().exp2()]);
        }
        glib::ControlFlow::Continue
    });
    run_for(Duration::from_secs(8));
    zooming.remove();
    pinch.emit_by_name::<()>("end", &[&None::<gdk::EventSequence>]);
    run_for(Duration::from_millis(800));

    let scroll = map
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerScroll>().ok())
        .expect("the map's scroll");
    for (notch, lasting) in [(NOTCH, 8), (SPUN, 4)] {
        eprintln!("by notches of the wheel, one each {notch:?}:");
        inwards.set(true);
        let weak = map.downgrade();
        let scroll = scroll.clone();
        let inwards = Rc::clone(&inwards);
        let notches = glib::timeout_add_local(notch, move || {
            let Some(map) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if map.zoom() >= town - 0.01 {
                inwards.set(false);
            } else if map.zoom() <= country + 0.01 {
                inwards.set(true);
            }
            // A notch of the wheel: down zooms out.
            let dy: f64 = if inwards.get() { -1.0 } else { 1.0 };
            scroll.emit_by_name::<bool>("scroll", &[&0.0_f64, &dy]);
            glib::ControlFlow::Continue
        });
        run_for(Duration::from_secs(lasting));
        notches.remove();
        run_for(Duration::from_millis(800));
    }
    window.close();
    run_for(Duration::from_millis(50));
}
