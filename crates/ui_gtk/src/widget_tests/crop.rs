// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The crop mode: the ⌗ button beside the rotate buttons opens it, in the
//! viewer or on the one photo selected in the timeline. Its header keeps
//! only its title. Apply stores the crop as one step to undo; Cancel, Esc
//! and an Apply that changes nothing store nothing, and the Edit card, if
//! open, comes back. Shift and the wheel over the photo move the
//! straightening's slider. Shift+Ctrl+C runs Auto, opening the mode first.

use std::{cell::Cell, rc::Rc, time::Duration};

use gtk::{glib, prelude::*};

use super::{
    AUTO_CROP, CTRL, EDITED_SIZE, NONE, SHIFT, SmallLibrary, button_labelled, click, descendants,
    generate_items, header_button, label_shown, open_first_photo, press_escape, press_shortcut,
    run_for, shown_timeline, small_window, viewer_shown,
};
use crate::{
    crop_mode::straighten_by_notches,
    source::{MediaKind, TimelineItem},
};

const TITLE: &str = "Crop and straighten";

/// Only photos, so that every item may be cropped.
fn photos() -> Vec<TimelineItem> {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    items
}

/// The crop mode's control of type `T`, shown.
fn control<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> T {
    descendants::<T>(root)
        .into_iter()
        .find(|widget| widget.is_drawable())
        .expect("a control of the crop mode")
}

#[gtk::test]
fn the_viewers_crop_button_opens_the_mode_and_apply_is_one_step() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    let photo = library.editors.borrow()[0];

    // The header keeps its title alone.
    assert!(label_shown(&root, TITLE));
    assert!(button_labelled(&root, "Edit").is_none());
    assert!(button_labelled(&root, "Back").is_none());
    // Unconstrained until a ratio is chosen.
    assert_eq!(control::<gtk::DropDown>(&root).selected(), 0);

    control::<gtk::Scale>(&root).set_value(5.0);
    run_for(Duration::from_millis(50));
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));

    let stored = library.crops_stored.borrow().clone();
    assert_eq!(stored.len(), 1);
    let (id, crop) = stored[0];
    assert_eq!(id, photo);
    assert_eq!(crop.degrees, 5.0);
    assert_eq!(crop.stored, EDITED_SIZE);
    // The test photo does not turn: all of it, of its own shape.
    let rect = crop.rect.expect("a box");
    for (got, wanted) in [
        (rect.x, 0.0),
        (rect.y, 0.0),
        (rect.width, 1.0),
        (rect.height, 1.0),
    ] {
        assert!((got - wanted).abs() < 1e-6);
    }
    assert!(!label_shown(&root, TITLE));
    assert!(button_labelled(&root, "Apply").is_none());

    assert!(press_shortcut(&window, "<Control>z"));
    assert!(label_shown(&root, "Undid: cropped a photo."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn esc_and_an_unchanged_apply_store_nothing_and_the_card_comes_back() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    header_button(&root, "Edit").expect("Edit").emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(button_labelled(&root, "Done").is_some());

    // The crop mode uses the card's photo, decoded once.
    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(library.editors.borrow().len(), 1);
    assert!(button_labelled(&root, "Done").is_none());
    control::<gtk::DropDown>(&root).set_selected(2);
    run_for(Duration::from_millis(50));
    press_escape(&window);
    assert!(library.crops_stored.borrow().is_empty());
    assert!(!label_shown(&root, TITLE));
    assert!(button_labelled(&root, "Done").is_some());

    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.crops_stored.borrow().is_empty());
    assert!(button_labelled(&root, "Done").is_some());

    // Esc then closes the card, then the viewer.
    press_escape(&window);
    assert!(button_labelled(&root, "Done").is_none());
    assert!(viewer_shown(&root));
    press_escape(&window);
    assert!(!viewer_shown(&root));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_timelines_crop_button_crops_the_one_photo_selected() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    // Shown with the selection, before the heart.
    assert!(button_labelled(&root, TITLE).is_none());
    click(&view, 0, NONE);
    let crop = button_labelled(&root, TITLE).expect("⌗");
    assert!(crop.is_sensitive());
    click(&view, 1, CTRL);
    assert!(!crop.is_sensitive());
    click(&view, 1, NONE);
    assert!(crop.is_sensitive());

    let photo = view.items()[1].id;
    crop.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    assert!(label_shown(&root, TITLE));
    assert_eq!(*library.editors.borrow(), [photo]);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn undoing_a_rotation_under_the_mode_closes_it_storing_nothing() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    assert!(press_shortcut(&window, "<Control>r"));
    run_for(Duration::from_millis(100));
    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, TITLE));

    // Its box is in the photo's previous orientation.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert!(!label_shown(&root, TITLE));
    assert!(viewer_shown(&root));
    assert!(library.crops_stored.borrow().is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn auto_shows_its_proposal_and_apply_stores_it() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    control::<gtk::DropDown>(&root).set_selected(2);
    run_for(Duration::from_millis(50));

    button_labelled(&root, "Auto").expect("Auto").emit_clicked();
    run_for(Duration::from_millis(100));
    // The print's own shape: no ratio constrains it. Nothing is stored
    // until Apply.
    assert_eq!(control::<gtk::DropDown>(&root).selected(), 0);
    assert_eq!(control::<gtk::Scale>(&root).value(), AUTO_CROP.degrees);
    assert!(library.crops_stored.borrow().is_empty());

    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let stored = library.crops_stored.borrow().clone();
    assert_eq!(stored.len(), 1);
    let (_, crop) = stored[0];
    assert_eq!(crop.degrees, AUTO_CROP.degrees);
    let (rect, wanted) = (crop.rect.expect("a box"), AUTO_CROP.rect.expect("a box"));
    for (got, wanted) in [
        (rect.x, wanted.x),
        (rect.y, wanted.y),
        (rect.width, wanted.width),
        (rect.height, wanted.height),
    ] {
        assert!((got - wanted).abs() < 1e-6);
    }
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn shift_and_the_wheel_straighten_by_the_sliders_step() {
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    button_labelled(&root, TITLE).expect("⌗").emit_clicked();
    run_for(Duration::from_millis(100));
    let angle = control::<gtk::Scale>(&root);
    assert_eq!(
        angle.tooltip_text().as_deref(),
        Some("Straighten (Shift+scroll over the photo)")
    );
    // Over the photo, which the crop box covers.
    let scroll = control::<gtk::DrawingArea>(&root)
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerScroll>().ok())
        .expect("the box's scrolling");
    assert!(
        !scroll.emit_by_name::<bool>("scroll", &[&0.0f64, &-1.0f64]),
        "without Shift, nothing"
    );
    assert_eq!(angle.value(), 0.0);

    let near = |wanted: f64| (angle.value() - wanted).abs() < 1e-9;
    let pending = Cell::new(0.0);
    assert_eq!(
        straighten_by_notches(&angle, &pending, SHIFT, -1.0),
        glib::Propagation::Stop
    );
    assert!(near(0.1), "up, a step to the right");
    for _ in 0..2 {
        straighten_by_notches(&angle, &pending, SHIFT, -1.0);
    }
    assert!(near(0.3));
    assert!(label_shown(&root, "0.3°"));
    straighten_by_notches(&angle, &pending, SHIFT, 5.0);
    assert!(near(-0.2), "down, to the left");
    straighten_by_notches(&angle, &pending, SHIFT, 1000.0);
    assert_eq!(angle.value(), -15.0, "no further than the slider");
    straighten_by_notches(&angle, &pending, SHIFT, -152.0);
    assert!(near(0.2));
    // Ctrl is the viewer's zoom, with Shift or without.
    assert_eq!(
        straighten_by_notches(&angle, &pending, SHIFT | CTRL, -1.0),
        glib::Propagation::Proceed
    );
    assert!(near(0.2));
    // A touchpad's scrolling adds up to a notch; what was scrolled
    // without Shift does not count.
    straighten_by_notches(&angle, &pending, SHIFT, -0.6);
    assert!(near(0.2));
    straighten_by_notches(&angle, &pending, SHIFT, -0.6);
    assert!(near(0.3));
    straighten_by_notches(&angle, &pending, NONE, -0.9);
    straighten_by_notches(&angle, &pending, SHIFT, 0.5);
    assert!(near(0.3));
    straighten_by_notches(&angle, &pending, SHIFT, 0.5);
    assert!(near(0.2));

    // The slider's own change: Apply stores it as one step.
    run_for(Duration::from_millis(50));
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let stored = library.crops_stored.borrow().clone();
    assert_eq!(stored.len(), 1);
    assert!((stored[0].1.degrees - 0.2).abs() < 1e-9);
    assert!(press_shortcut(&window, "<Control>z"));
    assert!(label_shown(&root, "Undid: cropped a photo."));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_auto_key_opens_the_mode_on_its_proposal_and_runs_auto_in_it() {
    const KEY: &str = "<Shift><Control>c";
    let library = Rc::new(SmallLibrary::new(photos()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let shown = view.items();

    // Nothing to crop without a selection, nor with several photos.
    assert!(!press_shortcut(&window, KEY));
    click(&view, 0, NONE);
    click(&view, 1, CTRL);
    assert!(!press_shortcut(&window, KEY));
    assert!(!viewer_shown(&root));

    // The one photo selected opens in the mode, on what Auto proposes.
    // Nothing is stored until Apply.
    click(&view, 1, NONE);
    assert!(press_shortcut(&window, KEY));
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    assert!(label_shown(&root, TITLE));
    assert_eq!(*library.editors.borrow(), [shown[1].id]);
    assert_eq!(control::<gtk::Scale>(&root).value(), AUTO_CROP.degrees);
    assert!(library.crops_stored.borrow().is_empty());
    assert!(
        button_labelled(&root, "Auto")
            .expect("Auto")
            .tooltip_text()
            .is_some_and(|text| text.ends_with("(Shift+Ctrl+C)"))
    );

    // In the mode, the key is its Auto.
    button_labelled(&root, "Reset")
        .expect("Reset")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(control::<gtk::Scale>(&root).value(), 0.0);
    assert!(press_shortcut(&window, KEY));
    run_for(Duration::from_millis(100));
    assert_eq!(control::<gtk::Scale>(&root).value(), AUTO_CROP.degrees);
    button_labelled(&root, "Apply")
        .expect("Apply")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let stored = library.crops_stored.borrow().clone();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].1.degrees, AUTO_CROP.degrees);
    assert_eq!(
        stored[0].1.rect.map(|rect| rect.x),
        AUTO_CROP.rect.map(|rect| rect.x)
    );

    // From the viewer too; not during a slideshow.
    assert!(viewer_shown(&root));
    assert!(press_shortcut(&window, KEY));
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, TITLE));
    assert_eq!(control::<gtk::Scale>(&root).value(), AUTO_CROP.degrees);
    press_escape(&window);
    assert!(!label_shown(&root, TITLE));
    assert!(press_shortcut(&window, "F5"));
    assert!(!press_shortcut(&window, KEY));
    assert!(!label_shown(&root, TITLE));
    window.close();
    run_for(Duration::from_millis(50));
}
