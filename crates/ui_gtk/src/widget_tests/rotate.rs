// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Rotating photos (#15) and videos (#109): two buttons centred in the
//! header, before the heart, turn the selected photos and videos, and two
//! in the viewer's header the item shown; Ctrl+R and Shift+Ctrl+R do the
//! same, under the Edit card too, where Alt and the wheel also turn the
//! photo. Two fingers turning on the viewer's picture turn it too (#143).
//! A photo's rotation is undone and redone; a video's asks first, as its
//! file is written again.

use std::{cell::Cell, rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use super::{
    CTRL, FakePeople, NONE, SHRUNK_FILES, SmallLibrary, button_labelled, click, descendants,
    dialog_button, generate_items, label_shown, open_first_photo, open_people, people_window_with,
    press_escape, press_shortcut, run_for, select_adas_second_face, shown_timeline, small_window,
    viewer_shown,
};
use crate::{
    people_source::FaceId,
    picture_view::PictureView,
    source::{ItemId, LibraryChange, MediaKind, Turn, VideoEdit},
    viewer::turn_by_notches,
};

/// The drawable buttons that rotate left and right, in that order.
fn rotate_buttons(root: &gtk::Widget) -> (gtk::Button, gtk::Button) {
    let button = |text: &str| {
        descendants::<gtk::Button>(root)
            .into_iter()
            .find(|button| {
                button.is_drawable()
                    && button
                        .tooltip_text()
                        .is_some_and(|tooltip| tooltip.starts_with(text))
            })
            .expect(text)
    };
    (button("Rotate left"), button("Rotate right"))
}

#[gtk::test]
fn the_header_rotates_the_selected_photos_and_undo_turns_them_back() {
    let mut items = generate_items(60, 7);
    items[1].kind = MediaKind::Video {
        duration: Duration::from_secs(5),
    };
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    // Nothing selected: nothing to rotate, and no buttons for it.
    let shown = || {
        descendants::<gtk::Button>(&root).iter().any(|button| {
            button.is_drawable()
                && button
                    .tooltip_text()
                    .is_some_and(|tooltip| tooltip.starts_with("Rotate"))
        })
    };
    assert!(!shown());
    assert!(!press_shortcut(&window, "<Control>r"));

    let shown_items = view.items();
    let photo = shown_items
        .iter()
        .position(|item| item.kind == MediaKind::Photo && item.aspect_ratio != 1.0)
        .expect("a photo");
    let video = shown_items
        .iter()
        .position(|item| matches!(item.kind, MediaKind::Video { .. }))
        .expect("a video");
    // A video alone turns too.
    click(&view, video, NONE);
    run_for(Duration::from_millis(50));
    assert!(shown());
    click(&view, photo, CTRL);
    run_for(Duration::from_millis(50));
    let (left, right) = rotate_buttons(&root);
    assert!(left.is_sensitive() && right.is_sensitive());
    // Named for the pointer and for a screen reader, keys included.
    assert_eq!(
        right.tooltip_text().as_deref(),
        Some("Rotate right (Ctrl+R)")
    );
    assert_eq!(
        left.tooltip_text().as_deref(),
        Some("Rotate left (Shift+Ctrl+R)")
    );
    // Centred just before the faces and the heart, as large as the other
    // icons there.
    let heart = descendants::<gtk::Button>(&root)
        .into_iter()
        .find(|button| {
            button.is_drawable() && button.tooltip_text().as_deref() == Some("Add to favourites")
        })
        .expect("the heart");
    for button in [&left, &right] {
        assert!(button.has_css_class("flat"));
        assert_eq!(button.height(), heart.height());
    }
    let x = |button: &gtk::Button| {
        button
            .compute_point(&root, &gtk::graphene::Point::zero())
            .expect("in the window")
            .x()
    };
    assert!(x(&right) < x(&heart));
    let shown = shown_items;
    let aspect = |id: ItemId| {
        view.items()
            .iter()
            .find(|item| item.id == id)
            .expect("shown")
            .aspect_ratio
    };
    let (photo, video) = (shown[photo].clone(), shown[video].clone());

    right.emit_clicked();
    run_for(Duration::from_millis(100));
    // The video asks first, as its file is written again; cancelled, it
    // stays as it is.
    let (message, detail, _) =
        crate::main_window::video_confirmation(1, &VideoEdit::Turn(Turn::Right));
    assert_eq!(message, "Rotate 1 video right?");
    let (dialog, cancel) = dialog_button(&message, "Cancel");
    assert!(label_shown(dialog.upcast_ref(), &detail));
    assert!(detail.contains("The originals go to the Trash and can be restored for 30 days."));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.video_edits.borrow().is_empty());

    // The photo alone turned at once, and shows turned; the selection
    // stays, to turn it again.
    assert_eq!(*library.rotations.borrow(), [(vec![photo.id], Turn::Right)]);
    assert!((aspect(photo.id) - 1.0 / photo.aspect_ratio).abs() < 1e-6);
    assert_eq!(aspect(video.id), video.aspect_ratio);
    assert_eq!(view.selection_count(), 2);

    assert!(press_shortcut(&window, "<Control>z"));
    assert!(label_shown(&root, "Undid: rotated 1 photo right."));
    let restored = library.restored_orientations.borrow().clone();
    assert_eq!(restored.len(), 1);
    assert_eq!(
        restored[0]
            .iter()
            .map(|photo| (photo.id, photo.orientation, photo.marks))
            .collect::<Vec<_>>(),
        [(photo.id, 1, 0)]
    );
    assert_eq!(aspect(photo.id), photo.aspect_ratio);

    // The other way, from the keyboard; the video too, once agreed. Its
    // original goes to the Trash, which undo puts back.
    assert!(press_shortcut(&window, "<Shift><Control>r"));
    assert_eq!(
        library.rotations.borrow().last(),
        Some(&(vec![photo.id], Turn::Left))
    );
    run_for(Duration::from_millis(100));
    let (message, ..) = crate::main_window::video_confirmation(1, &VideoEdit::Turn(Turn::Left));
    dialog_button(&message, "Rotate").1.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        *library.video_edits.borrow(),
        [(vec![video.id], VideoEdit::Turn(Turn::Left))]
    );
    assert!(label_shown(&root, "Rotated 1 video left."));
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert!(label_shown(&root, "Undid: rotated 1 video left."));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PutBack(vec![ItemId(
            SHRUNK_FILES + video.id.0
        )]))
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_rotates_the_photo_it_shows_and_stays_open() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    let photo = items
        .iter()
        .find(|item| item.kind == MediaKind::Photo)
        .expect("a photo")
        .id;
    // The viewer's own buttons: the window's header is under it. Centred,
    // as the grid's, not among the view's controls at the right.
    let (left, right) = rotate_buttons(&root);
    assert!(left.is_sensitive() && right.is_sensitive());
    assert!(
        left.ancestor(crate::header_actions::HeaderActions::static_type())
            .is_some()
    );

    left.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(*library.rotations.borrow(), [(vec![photo], Turn::Left)]);

    assert!(press_shortcut(&window, "<Control>r"));
    assert_eq!(
        library.rotations.borrow().last(),
        Some(&(vec![photo], Turn::Right))
    );
    // Still open, on the same photo.
    let (left, _) = rotate_buttons(&root);
    assert!(left.is_drawable());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_viewer_rotates_the_video_it_shows_once_agreed() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Video {
            duration: Duration::from_secs(5),
        };
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let video = view.items()[0].id;
    view.emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    let (left, right) = rotate_buttons(&root);
    assert!(left.is_sensitive() && right.is_sensitive());
    // Only a photo crops.
    let crop = descendants::<gtk::Button>(&root)
        .into_iter()
        .find(|button| {
            button.is_drawable() && button.tooltip_text().as_deref() == Some("Crop and straighten")
        })
        .expect("crop");
    assert!(!crop.is_sensitive());

    right.emit_clicked();
    run_for(Duration::from_millis(100));
    let (message, ..) = crate::main_window::video_confirmation(1, &VideoEdit::Turn(Turn::Right));
    dialog_button(&message, "Rotate").1.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        *library.video_edits.borrow(),
        [(vec![video], VideoEdit::Turn(Turn::Right))]
    );
    assert!(library.rotations.borrow().is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_persons_faces_are_cut_again_once_one_of_their_photos_was_rotated() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let people = Rc::new(FakePeople::new(&items));
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = people_window_with(Rc::clone(&people), Rc::clone(&library), None);
    open_people(&root);
    select_adas_second_face(&root);
    // Her photos, in place of her faces: the second is turned there.
    let toggle = |label: &str| {
        descendants::<gtk::ToggleButton>(&root)
            .into_iter()
            .find(|button| button.is_drawable() && button.label().as_deref() == Some(label))
            .expect(label)
    };
    toggle("Photos").set_active(true);
    run_for(Duration::from_millis(100));
    click(&shown_timeline(&root), 1, NONE);
    people.crops.borrow_mut().clear();
    assert!(press_shortcut(&window, "<Control>r"));
    run_for(Duration::from_millis(200));
    assert_eq!(library.rotations.borrow().len(), 1);

    // Back on her faces, which are the same: their crops, cut from the
    // photo as it was shown, are asked for again all the same.
    toggle("Faces").set_active(true);
    run_for(Duration::from_millis(200));
    let asked = people.crops.borrow().clone();
    assert!(asked.contains(&FaceId(2)), "the face of the photo turned");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_keys_turn_in_the_grid_the_viewer_and_the_edit_card_and_the_wheel_in_the_card() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let photo = view.items()[0].id;
    let last = || library.rotations.borrow().last().cloned();
    let count = || library.rotations.borrow().len();

    // The grid, on its selection.
    click(&view, 0, NONE);
    assert!(press_shortcut(&window, "<Control>r"));
    run_for(Duration::from_millis(100));
    assert_eq!(last(), Some((vec![photo], Turn::Right)));
    assert!(press_shortcut(&window, "<Shift><Control>r"));
    run_for(Duration::from_millis(100));
    assert_eq!(last(), Some((vec![photo], Turn::Left)));
    assert_eq!(count(), 2);

    // The viewer, on the photo it shows.
    view.emit_by_name::<()>("item-activated", &[&0u32]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    // Its buttons, before its header hides.
    let (left, right) = rotate_buttons(&root);
    assert!(press_shortcut(&window, "<Shift><Control>r"));
    run_for(Duration::from_millis(100));
    assert_eq!(count(), 3);

    // Under the Edit card, which stays, on the photo turned.
    assert!(press_shortcut(&window, "<Control>e"));
    run_for(Duration::from_millis(100));
    for (keys, turn) in [
        ("<Control>r", Turn::Right),
        ("<Shift><Control>r", Turn::Left),
    ] {
        assert!(press_shortcut(&window, keys));
        run_for(Duration::from_millis(100));
        assert_eq!(last(), Some((vec![photo], turn)));
        assert!(button_labelled(&root, "Done").is_some());
    }
    assert_eq!(count(), 5);

    // Alt and the wheel over the photo, there: before the picture pans.
    let picture = descendants::<PictureView>(&root)
        .into_iter()
        .find(|picture| picture.is_drawable())
        .expect("the viewer's picture");
    let scroll = picture
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::EventControllerScroll>().ok())
        .find(|scroll| scroll.propagation_phase() == gtk::PropagationPhase::Capture)
        .expect("the wheel's turns");
    assert!(
        !scroll.emit_by_name::<bool>("scroll", &[&0.0f64, &1.0f64]),
        "without Alt, nothing"
    );
    assert_eq!(
        right.tooltip_text().as_deref(),
        Some(
            "Rotate right (Ctrl+R), or turn two fingers on the picture – Alt+scroll while editing"
        )
    );
    let alt = gdk::ModifierType::ALT_MASK;
    let pending = Cell::new(0.0);
    for (notches, turn) in [(1.0, Turn::Right), (-1.0, Turn::Left)] {
        assert_eq!(
            turn_by_notches(&left, &right, &pending, true, alt, notches),
            glib::Propagation::Stop
        );
        run_for(Duration::from_millis(100));
        assert_eq!(last(), Some((vec![photo], turn)));
        assert!(button_labelled(&root, "Done").is_some());
    }
    assert_eq!(count(), 7);
    // Not with Ctrl, the zoom's, nor outside the card.
    for (editing, held) in [(true, alt | CTRL), (true, NONE), (false, alt)] {
        assert_eq!(
            turn_by_notches(&left, &right, &pending, editing, held, 1.0),
            glib::Propagation::Proceed
        );
    }
    run_for(Duration::from_millis(100));
    assert_eq!(count(), 7);
    // A touchpad's scrolling adds up to a notch before it turns.
    for (notches, turns) in [(0.6, 7), (0.6, 8)] {
        turn_by_notches(&left, &right, &pending, true, alt, notches);
        run_for(Duration::from_millis(100));
        assert_eq!(count(), turns);
    }

    // The crop mode has no turning: its box maps the photo as it is.
    // Its button is beside them, in the header, hidden by now.
    left.next_sibling()
        .and_then(|right| right.next_sibling())
        .and_downcast::<gtk::Button>()
        .expect("⌗")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(button_labelled(&root, "Apply").is_some());
    assert!(!press_shortcut(&window, "<Control>r"));
    run_for(Duration::from_millis(100));
    assert_eq!(count(), 8);
    assert!(button_labelled(&root, "Apply").is_some());
    window.close();
    run_for(Duration::from_millis(50));
}

/// The controller of type `T` on `picture`.
fn gesture<T: IsA<gtk::EventController> + IsA<glib::Object>>(picture: &PictureView) -> T {
    picture
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<T>().ok())
        .expect("the gesture")
}

#[gtk::test]
fn two_fingers_turning_on_the_picture_turn_it_by_quarter_turns() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    open_first_photo(&root);
    let photo = shown_timeline(&root).items()[0].id;
    // The crop mode's button, beside those that turn, before the header
    // hides.
    let crop = rotate_buttons(&root)
        .1
        .next_sibling()
        .and_downcast::<gtk::Button>()
        .expect("⌗");
    let turns = || {
        run_for(Duration::from_millis(100));
        library
            .rotations
            .borrow()
            .iter()
            .map(|(items, turn)| {
                assert_eq!(*items, [photo]);
                *turn
            })
            .collect::<Vec<_>>()
    };
    let picture = descendants::<PictureView>(&root)
        .into_iter()
        .find(|picture| picture.is_drawable())
        .expect("the viewer's picture");
    let pinch = gesture::<gtk::GestureZoom>(&picture);
    let turn = gesture::<gtk::GestureRotate>(&picture);
    // Two fingers come down, then turn by so many degrees in all: GTK
    // tells the angle from 0 to a whole turn.
    let down = || pinch.emit_by_name::<()>("begin", &[&None::<gdk::EventSequence>]);
    let turned = |degrees: f64| {
        let angle = degrees.rem_euclid(360.0).to_radians();
        turn.emit_by_name::<()>("angle-changed", &[&angle, &angle]);
    };

    // A pinch's wobble turns nothing; 30° does, once, to the right.
    down();
    turned(12.0);
    turned(-8.0);
    assert!(turns().is_empty());
    turned(31.0);
    turned(45.0);
    turned(100.0);
    assert_eq!(turns(), [Turn::Right]);
    // A further 90° turns again; coming back turns nothing back.
    turned(125.0);
    turned(20.0);
    turned(-40.0);
    assert_eq!(turns(), [Turn::Right; 2]);
    // The next gesture, to the left.
    down();
    turned(-33.0);
    assert_eq!(turns(), [Turn::Right, Turn::Right, Turn::Left]);

    // Fingers that spread first are zooming: they turn nothing.
    down();
    pinch.emit_by_name::<()>("scale-changed", &[&1.4f64]);
    turned(50.0);
    assert_eq!(turns().len(), 3);
    // Fingers that turn first go on turning, however they spread.
    down();
    turned(35.0);
    pinch.emit_by_name::<()>("scale-changed", &[&3.0f64]);
    turned(125.0);
    assert_eq!(turns().len(), 5);

    // Not in the crop mode, whose box maps the photo as it is.
    crop.emit_clicked();
    run_for(Duration::from_millis(100));
    down();
    turned(60.0);
    assert_eq!(turns().len(), 5);
    press_escape(&window);
    // Nor in the red-eye mode; under the Edit card it came from, again.
    assert!(press_shortcut(&window, "<Control>e"));
    run_for(Duration::from_millis(100));
    button_labelled(&root, "◉ Red-eye")
        .expect("◉ Red-eye")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    down();
    turned(60.0);
    assert_eq!(turns().len(), 5);
    press_escape(&window);
    assert!(button_labelled(&root, "Done").is_some());
    assert!(viewer_shown(&root));
    down();
    turned(60.0);
    assert_eq!(turns().len(), 6);
    window.close();
    run_for(Duration::from_millis(50));
}
