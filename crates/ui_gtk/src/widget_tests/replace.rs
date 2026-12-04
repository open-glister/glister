// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Replace with…": in a single photo's menu only, never in the header;
//! the picture chosen replaces its file once confirmed, the note's Undo
//! puts the original back, and so does Restore on it in the Trash.

use std::{path::PathBuf, rc::Rc, time::Duration};

use gtk::{gdk, prelude::*};

use super::{
    CTRL, NONE, REPLACED_FILE, SmallLibrary, choose_in_sidebar, click, controller, dialog_button,
    generate_items, header_button, label_shown, menu_entries, photos, run_for, share::share_window,
    shown_timeline, tile_centre, undo_button,
};
use crate::source::{LibraryChange, MediaKind};

const QUESTION: &str = "Replace the photo's file with new.png?";

#[gtk::test]
fn replace_with_is_in_a_single_photos_menu_and_its_note_undoes_it() {
    let mut items = generate_items(20, 7);
    let video = items[5].id;
    items[5].kind = MediaKind::Video {
        duration: Duration::from_secs(3),
    };
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root, desktop) = share_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let secondary =
        controller::<gtk::GestureClick>(&view, |gesture| gesture.button() == gdk::BUTTON_SECONDARY);
    let right_click = |index: usize| {
        let (x, y) = tile_centre(&view, index);
        secondary.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
        run_for(Duration::from_millis(100));
    };
    let offered = || menu_entries(&root).contains(&"Replace with…".to_owned());
    let photos = photos(&view);
    let (first, second) = (photos[0] as usize, photos[1] as usize);
    let video = view
        .items()
        .iter()
        .position(|item| item.id == video)
        .expect("the video");

    // Two photos, or a video: not offered.
    click(&view, first, NONE);
    click(&view, second, CTRL);
    right_click(second);
    assert!(!offered(), "two photos");
    right_click(video);
    assert!(!offered(), "a video");
    // One photo: in its menu, not in the header.
    right_click(first);
    assert!(offered());
    assert!(header_button(&root, "Replace with…").is_none());
    let item = view.items()[first].clone();
    let replace_with = || {
        WidgetExt::activate_action(&window, "selection.replace-with", None).expect("replace");
        run_for(Duration::from_millis(100));
    };

    // No picture chosen, or not confirmed: nothing replaced.
    replace_with();
    let chosen = PathBuf::from("/nowhere/new.png");
    desktop.chosen.replace(Some(chosen.clone()));
    replace_with();
    let (dialog, cancel) = dialog_button(QUESTION, "Cancel");
    assert!(label_shown(
        dialog.upcast_ref(),
        "The photo keeps its albums, tags, date and people. The original goes to the Trash \
         and can be restored for 30 days."
    ));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.replacements.borrow().is_empty());

    // Confirmed: replaced, and the note undoes it.
    desktop.chosen.replace(Some(chosen.clone()));
    replace_with();
    dialog_button(QUESTION, "Replace").1.emit_clicked();
    run_for(Duration::from_millis(200));
    assert_eq!(*library.replacements.borrow(), [(item.id, chosen)]);
    assert!(label_shown(&root, "Replaced the photo's file."));
    undo_button(&root).expect("Undo").emit_clicked();
    run_for(Duration::from_millis(200));
    let put_back = LibraryChange::PutBack(vec![REPLACED_FILE]);
    assert_eq!(library.changes.borrow().last(), Some(&put_back));
    assert!(label_shown(&root, "Undid: replaced the photo's file."));

    // In the Trash, Restore puts it back too, instead of restoring it.
    choose_in_sidebar(&root, "Trash");
    let trash = shown_timeline(&root);
    let index = trash
        .items()
        .iter()
        .position(|item| item.id == REPLACED_FILE)
        .expect("the replaced file");
    click(&trash, index, NONE);
    header_button(&root, "Restore")
        .expect("Restore")
        .emit_clicked();
    run_for(Duration::from_millis(200));
    let changes = library.changes.borrow().clone();
    assert_eq!(changes, [put_back.clone(), put_back]);
    assert!(label_shown(&root, "Put back the photo's original file."));
    assert!(undo_button(&root).is_some());
    window.close();
    run_for(Duration::from_millis(50));
}
