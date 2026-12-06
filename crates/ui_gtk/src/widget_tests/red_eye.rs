// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The red-eye mode: the Edit card's ◉ Red-eye opens it, its header keeps
//! only its title. A click fixes the eye under it, a click on a mark takes
//! it back, Clear takes back every fix. Apply stores the fixes as one step
//! to undo; Cancel, Esc and an Apply that changes nothing store nothing,
//! and the card comes back.

use std::{rc::Rc, time::Duration};

use gtk::{gdk, glib, graphene, prelude::*};

use super::{
    SmallLibrary, button_labelled, descendants, generate_items, header_button, label_shown,
    open_first_photo, press_escape, press_shortcut, run_for, small_window,
};
use crate::{
    picture_view::PictureView,
    source::{MediaKind, StoredEye, TimelineItem},
};

const TITLE: &str = "Red-eye";

/// Only photos, so that every item may be edited.
fn photos() -> Vec<TimelineItem> {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    items
}

/// Opens the first photo, its Edit card, then the red-eye mode.
fn open_mode(root: &gtk::Widget) {
    open_first_photo(root);
    header_button(root, "Edit").expect("Edit").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(root, "◉ Red-eye")
        .expect("◉ Red-eye")
        .emit_clicked();
    run_for(Duration::from_millis(100));
}

/// Clicks the middle of the photo, as the mode shows it above its bar.
fn click_middle(root: &gtk::Widget) {
    let area = descendants::<gtk::DrawingArea>(root)
        .into_iter()
        .find(|area| {
            area.is_drawable()
                && area.cursor().and_then(|cursor| cursor.name()).as_deref() == Some("crosshair")
        })
        .expect("the red-eye mode's area");
    let picture = descendants::<PictureView>(root)
        .into_iter()
        .find(|picture| picture.is_drawable())
        .expect("the viewer's picture");
    let photo = picture.picture_rect();
    let middle = picture
        .compute_point(
            &area,
            &graphene::Point::new(
                photo.x() + photo.width() / 2.0,
                photo.y() + photo.height() / 2.0,
            ),
        )
        .expect("the picture under the area");
    let click = area
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .expect("the mode's click");
    assert_eq!(click.button(), gdk::BUTTON_PRIMARY);
    click.emit_by_name::<()>(
        "released",
        &[&1i32, &f64::from(middle.x()), &f64::from(middle.y())],
    );
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_click_fixes_an_eye_and_apply_is_one_step() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_mode(&root);
    let photo = library.editors.borrow()[0];
    assert_eq!(library.editors.borrow().len(), 1, "the card's editor");
    assert!(label_shown(&root, TITLE));
    assert!(label_shown(&root, "Click each red eye."));
    assert!(button_labelled(&root, "Done").is_none());
    assert!(button_labelled(&root, "Back").is_none());

    click_middle(&root);
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let stored = library.eyes_stored.borrow().clone();
    assert_eq!(stored.len(), 1);
    let (id, eyes) = &stored[0];
    assert_eq!(*id, photo);
    // The middle of the 400 × 300 test photo; 44 pixels across on the
    // screen, as the photo is shown.
    assert_eq!(eyes.len(), 1, "one eye: {eyes:?}");
    let eye = eyes[0];
    assert!(
        (eye.x - 200).abs() <= 2 && (eye.y - 150).abs() <= 2,
        "{eye:?}"
    );
    assert!(eye.radius >= 1);
    assert!(!label_shown(&root, TITLE));
    assert!(button_labelled(&root, "Done").is_some(), "the card is back");

    assert!(press_shortcut(&window, "<Control>z"));
    assert!(label_shown(&root, "Undid: fixed a photo's red eyes."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_mark_clicked_again_esc_and_nothing_changed_store_nothing() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_mode(&root);
    // Fixed, then taken back: nothing changed.
    click_middle(&root);
    click_middle(&root);
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.eyes_stored.borrow().is_empty());
    assert!(button_labelled(&root, "Done").is_some());

    button_labelled(&root, "◉ Red-eye")
        .expect("◉ Red-eye")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    click_middle(&root);
    press_escape(&window);
    assert!(library.eyes_stored.borrow().is_empty());
    assert!(!label_shown(&root, TITLE));
    assert!(button_labelled(&root, "Done").is_some());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn clear_takes_back_the_photos_own_fixes() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let own = StoredEye {
        x: 40,
        y: 50,
        radius: 6,
    };
    for item in &library.items {
        library.eyes.borrow_mut().insert(item.id, vec![own]);
    }
    let (window, root) = small_window(Rc::clone(&library));
    open_mode(&root);
    let photo = library.editors.borrow()[0];
    let clear = button_labelled(&root, "Clear").expect("Clear");
    assert!(clear.is_sensitive());
    clear.emit_clicked();
    run_for(Duration::from_millis(50));
    assert!(!clear.is_sensitive());
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.eyes_stored.borrow(), [(photo, Vec::new())]);
    window.close();
    run_for(Duration::from_millis(50));
}
