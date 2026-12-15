// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Files changed outside Glister: a note counts them once the library
//! opens. "Rebuild thumbnails", in the pictures' menu only, makes the
//! selected items' thumbnails again, which the timeline asks for again.

use std::{path::PathBuf, rc::Rc, time::Duration};

use gtk::{gdk, prelude::*};

use super::{
    CTRL, NONE, SmallLibrary, click, controller, generate_items, header_button, label_shown,
    menu_entries, run_for, settle, shown_timeline, small_window, tile_centre,
};

#[gtk::test]
fn the_files_changed_outside_glister_are_counted_once_the_library_opens() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    library
        .changed_files
        .replace(vec![items[0].id, items[1].id]);

    let (window, root) = small_window(Rc::clone(&library));

    assert!(label_shown(
        &root,
        "2 files changed outside Glister: their details and thumbnails were read again."
    ));
    window.close();
    settle();
}

#[gtk::test]
fn rebuild_thumbnails_is_in_the_menu_and_the_timeline_asks_for_them_again() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let secondary =
        controller::<gtk::GestureClick>(&view, |gesture| gesture.button() == gdk::BUTTON_SECONDARY);
    click(&view, 0, NONE);
    click(&view, 1, CTRL);
    let (x, y) = tile_centre(&view, 1);
    secondary.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(100));
    assert!(menu_entries(&root).contains(&"Rebuild thumbnails".to_owned()));
    assert!(header_button(&root, "Rebuild thumbnails").is_none());
    let selected = vec![view.items()[0].id, view.items()[1].id];
    let asked = library.thumbnails_asked.get();

    WidgetExt::activate_action(&window, "selection.rebuild-thumbnails", None).expect("rebuild");
    run_for(Duration::from_millis(200));

    assert_eq!(*library.rebuilt.borrow(), vec![selected]);
    assert!(library.thumbnails_asked.get() > asked, "asked again");
    window.close();
    settle();
}

#[gtk::test]
fn rebuilding_keeps_the_thumbnail_of_a_missing_original() {
    let items = generate_items(20, 7);
    let (there, missing) = (items[0].id, items[1].id);
    let library = Rc::new(SmallLibrary::new(items));
    library
        .missing
        .borrow_mut()
        .insert(missing, PathBuf::from("/home/user/Pictures/gone.jpg"));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let index = |id| {
        view.items()
            .iter()
            .position(|item| item.id == id)
            .expect("shown")
    };
    click(&view, index(there), NONE);
    click(&view, index(missing), CTRL);

    WidgetExt::activate_action(&window, "selection.rebuild-thumbnails", None).expect("rebuild");
    run_for(Duration::from_millis(200));

    assert_eq!(*library.rebuilt.borrow(), vec![vec![there]]);
    window.close();
    settle();
}

#[gtk::test]
fn a_timeline_shows_thumbnails_made_again_without_being_set_again() {
    // As a person's photos, or a timeline under another page, when a photo
    // turned or thumbnails were rebuilt elsewhere (#78).
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    run_for(Duration::from_millis(100));
    let asked = library.thumbnails_asked.get();

    crate::thumbnails::forget_all();
    view.queue_allocate();
    run_for(Duration::from_millis(100));

    assert!(library.thumbnails_asked.get() > asked, "asked again");
    window.close();
    settle();
}
