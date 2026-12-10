// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The viewer's Edit card: each change shows at once and is stored once
//! the slider rests, as one step that Ctrl+Z undoes; ✦ Auto is a step
//! too. Esc closes the card before the viewer, and the card follows the
//! viewer to the next photo, showing nothing of the one before while it
//! opens (#146). Ctrl+E opens and closes it, as the header's Edit does, in
//! the viewer or on the one item selected in the timeline.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    AUTO_COLOURS, CTRL, NONE, SmallLibrary, button_labelled, click, descendants, generate_items,
    header_button, label_shown, open_first_photo, own_shortcuts, press_escape, press_own_shortcut,
    press_shortcut, run_for, shown_timeline, small_window, viewer_shown,
};
use crate::source::{Colours, MediaKind};

/// The card's slider named `name`.
fn slider(root: &gtk::Widget, name: &str) -> gtk::Scale {
    let label = descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.label() == name && label.is_drawable())
        .expect(name);
    let grid = label.parent().and_downcast::<gtk::Grid>().expect("a row");
    let (_, row, _, _) = grid.query_child(&label);
    grid.child_at(1, row)
        .and_downcast::<gtk::Scale>()
        .expect("its slider")
}

/// Opens the viewer on the first photo, then the Edit card on it.
fn open_card(root: &gtk::Widget) {
    open_first_photo(root);
    header_button(root, "Edit").expect("Edit").emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(button_labelled(root, "Done").is_some());
}

#[gtk::test]
fn a_drag_is_one_step_stored_once_the_slider_rests() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    open_card(&root);
    let photo = library.editors.borrow()[0];

    let exposure = slider(&root, "Exposure");
    exposure.set_value(3.0);
    run_for(Duration::from_millis(100));
    exposure.set_value(5.0);
    run_for(Duration::from_millis(100));
    // Still moving: nothing stored yet.
    assert!(library.edits_stored.borrow().is_empty());
    run_for(Duration::from_millis(600));
    let five = Colours {
        exposure: 5.0,
        ..Colours::default()
    };
    assert_eq!(*library.edits_stored.borrow(), [(photo, Some(five))]);

    assert!(press_shortcut(&window, "<Control>z"));
    assert!(label_shown(&root, "Undid: edited a photo."));
    assert_eq!(library.restored_edits.borrow().len(), 1);
    // The card shows the photo as it is again.
    assert_eq!(exposure.value(), 0.0);
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert_eq!(exposure.value(), 5.0);
    // Redone, not stored again.
    assert_eq!(library.edits_stored.borrow().len(), 1);

    // Esc closes the card, then the viewer.
    press_escape(&window);
    assert!(button_labelled(&root, "Done").is_none());
    assert!(viewer_shown(&root));
    press_escape(&window);
    assert!(!viewer_shown(&root));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn auto_is_a_step_and_an_undo_stores_the_change_still_moving_first() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    open_card(&root);
    let photo = library.editors.borrow()[0];

    button_labelled(&root, "✦ Auto")
        .expect("Auto")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    assert_eq!(
        *library.edits_stored.borrow(),
        [(photo, Some(AUTO_COLOURS))]
    );
    assert_eq!(slider(&root, "Shadows").value(), 6.0);

    // Ctrl+Z right after a change undoes that change, stored first.
    let contrast = slider(&root, "Contrast");
    contrast.set_value(-4.0);
    assert!(press_shortcut(&window, "<Control>z"));
    let stored = library.edits_stored.borrow().clone();
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[1].1.map(|colours| colours.contrast), Some(-4.0));
    assert_eq!(contrast.value(), 0.0);
    assert_eq!(slider(&root, "Shadows").value(), 6.0);
    // Nothing left to store once the slider rests.
    run_for(Duration::from_millis(600));
    assert_eq!(library.edits_stored.borrow().len(), 2);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_card_follows_to_the_next_photo() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    open_card(&root);
    let frame = viewer_frame(&root);
    // A change still moving is stored for its photo before moving on.
    slider(&root, "Contrast").set_value(2.0);
    assert!(press_own_shortcut(&frame, "Right|Page_Down"));
    run_for(Duration::from_millis(100));
    let editors = library.editors.borrow().clone();
    assert_eq!(editors.len(), 2);
    assert_ne!(editors[0], editors[1]);
    assert_eq!(
        library.edits_stored.borrow().first().map(|(id, _)| *id),
        Some(editors[0])
    );
    // The next photo's own colours.
    assert_eq!(slider(&root, "Contrast").value(), 0.0);
    assert!(button_labelled(&root, "Done").is_some());
    window.close();
    run_for(Duration::from_millis(50));
}

/// The viewer's frame, which takes its keys.
fn viewer_frame(root: &gtk::Widget) -> gtk::Widget {
    descendants::<crate::glass::GlassFrame>(root)
        .into_iter()
        .find(|frame| !own_shortcuts(frame.upcast_ref()).is_empty())
        .expect("the viewer")
        .upcast()
}

#[gtk::test]
fn the_card_shows_nothing_of_the_photo_before_while_the_next_one_opens() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    open_card(&root);
    let frame = viewer_frame(&root);
    let auto = button_labelled(&root, "✦ Auto").expect("Auto");
    auto.emit_clicked();
    run_for(Duration::from_millis(50));
    let first = library.editors.borrow()[0];
    assert_eq!(
        *library.edits_stored.borrow(),
        [(first, Some(AUTO_COLOURS))]
    );
    assert_eq!(slider(&root, "Shadows").value(), 6.0);

    // Every key that moves, each to a photo that takes a while to decode.
    for (moved, key) in [
        "Right|Page_Down",
        "Right|Page_Down",
        "Left|Page_Up",
        "End",
        "Home",
        "Right|Page_Down",
    ]
    .into_iter()
    .enumerate()
    {
        let (open, gate) = async_channel::bounded(1);
        library.edit_gate.replace(Some(gate));
        assert!(press_own_shortcut(&frame, key), "{key}");
        run_for(Duration::from_millis(100));
        let shown = *library.editors.borrow().last().expect("a photo");
        assert_eq!(library.editors.borrow().len(), moved + 2, "{key}");
        // Not open yet: the photo before left nothing, and nothing takes
        // a change, which could only be that photo's.
        assert_eq!(slider(&root, "Shadows").value(), 0.0, "{key}");
        assert!(!auto.is_sensitive(), "{key}");
        assert!(!slider(&root, "Shadows").is_sensitive(), "{key}");
        auto.emit_clicked();
        run_for(Duration::from_millis(600));
        assert_eq!(library.edits_stored.borrow().len(), moved + 1, "{key}");

        // Open: Auto edits the photo shown, and no other.
        open.send_blocking(()).expect("the card waits");
        run_for(Duration::from_millis(100));
        assert!(auto.is_sensitive(), "{key}");
        let stored = library.colours.borrow().get(&shown).copied();
        assert_eq!(
            slider(&root, "Shadows").value(),
            f64::from(stored.unwrap_or_default().shadows),
            "{key}"
        );
        // Auto, or a slider on a photo Auto edited already, edits it.
        let expected = if stored.is_none() {
            auto.emit_clicked();
            AUTO_COLOURS
        } else {
            slider(&root, "Contrast").set_value(moved as f64 + 1.0);
            Colours {
                contrast: moved as f32 + 1.0,
                ..AUTO_COLOURS
            }
        };
        run_for(Duration::from_millis(600));
        let last = *library.edits_stored.borrow().last().expect("an edit");
        assert_eq!(last, (shown, Some(expected)), "{key}");
        assert_eq!(library.edits_stored.borrow().len(), moved + 2, "{key}");
    }
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn ctrl_e_edits_the_photo_shown_or_the_one_selected() {
    let mut items = generate_items(20, 7);
    for item in &mut items {
        item.kind = MediaKind::Photo;
    }
    let library = Rc::new(SmallLibrary::new(items));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let shown = view.items();
    let (first, second) = (0, 1);

    // Nothing to edit without a selection, nor with several items.
    assert!(!press_shortcut(&window, "<Control>e"));
    click(&view, first, NONE);
    click(&view, second, CTRL);
    assert!(!press_shortcut(&window, "<Control>e"));
    assert!(!viewer_shown(&root));

    // The one photo selected opens in the viewer, under the card.
    click(&view, second, NONE);
    assert!(press_shortcut(&window, "<Control>e"));
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    assert!(button_labelled(&root, "Done").is_some());
    assert_eq!(*library.editors.borrow(), [shown[second].id]);
    // Before the header hides.
    let crop = button_labelled(&root, "Crop and straighten").expect("⌗");
    assert_eq!(
        header_button(&root, "Edit")
            .expect("Edit")
            .tooltip_text()
            .as_deref(),
        Some("Edit (Ctrl+E)")
    );
    // In the viewer, it closes the card, and opens it again.
    assert!(press_shortcut(&window, "<Control>e"));
    assert!(button_labelled(&root, "Done").is_none());
    assert!(viewer_shown(&root));
    assert!(press_shortcut(&window, "<Control>e"));
    run_for(Duration::from_millis(100));
    assert!(button_labelled(&root, "Done").is_some());
    // Not under the crop mode, which gives the card back, nor during a
    // slideshow: the header's Edit is hidden then.
    crop.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(!press_shortcut(&window, "<Control>e"));
    press_escape(&window);
    assert!(button_labelled(&root, "Done").is_some());
    press_escape(&window);
    assert!(press_shortcut(&window, "F5"));
    assert!(!press_shortcut(&window, "<Control>e"));
    assert!(button_labelled(&root, "Done").is_none());
    press_escape(&window);
    press_escape(&window);
    assert!(!viewer_shown(&root));
    window.close();
    run_for(Duration::from_millis(50));
}
