// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Rotating photos (#15): two buttons at the right of the header turn
//! the selected photos, and two in the viewer's header the photo shown;
//! Ctrl+R and Shift+Ctrl+R do the same. A rotation is undone and redone.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    CTRL, NONE, SmallLibrary, click, descendants, generate_items, label_shown, open_first_photo,
    press_shortcut, run_for, shown_timeline, small_window,
};
use crate::source::{ItemId, MediaKind, Turn};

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
    let (left, right) = rotate_buttons(&root);
    // Named for the pointer and for a screen reader, keys included.
    assert_eq!(
        right.tooltip_text().as_deref(),
        Some("Rotate right (Ctrl+R)")
    );
    assert_eq!(
        left.tooltip_text().as_deref(),
        Some("Rotate left (Shift+Ctrl+R)")
    );
    // As large as the header's other icon buttons.
    let sidebar = descendants::<gtk::ToggleButton>(&root)
        .into_iter()
        .find(|toggle| toggle.is_drawable() && toggle.tooltip_text().as_deref() == Some("Sidebar"))
        .expect("the sidebar toggle");
    for button in [&left, &right] {
        assert!(button.has_css_class("flat"));
        assert_eq!(
            (button.width(), button.height()),
            (sidebar.width(), sidebar.height())
        );
    }
    // Nothing selected: nothing to rotate.
    assert!(!left.is_sensitive() && !right.is_sensitive());
    assert!(!press_shortcut(&window, "<Control>r"));

    let shown = view.items();
    let photo = shown
        .iter()
        .position(|item| item.kind == MediaKind::Photo && item.aspect_ratio != 1.0)
        .expect("a photo");
    let video = shown
        .iter()
        .position(|item| matches!(item.kind, MediaKind::Video { .. }))
        .expect("a video");
    // A video alone plays as its file says.
    click(&view, video, NONE);
    assert!(!right.is_sensitive());
    click(&view, photo, CTRL);
    assert!(left.is_sensitive() && right.is_sensitive());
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

    // The photo alone was asked for, and shows turned; the selection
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

    // The other way, from the keyboard.
    assert!(press_shortcut(&window, "<Shift><Control>r"));
    assert_eq!(
        library.rotations.borrow().last(),
        Some(&(vec![photo.id], Turn::Left))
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
    // The viewer's own buttons: the window's header is under it.
    let (left, right) = rotate_buttons(&root);
    assert!(left.is_sensitive() && right.is_sensitive());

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
