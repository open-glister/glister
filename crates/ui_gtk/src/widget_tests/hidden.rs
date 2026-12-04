// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Hidden items: "Hide", in the pictures' menu, takes them off the
//! timeline and the views made from it into Hidden, whose sidebar row
//! shows while something is hidden; search and their albums still show
//! them, and "Unhide" brings them back.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    CTRL, NONE, SmallLibrary, button_labelled, choose_in_sidebar, click, ids_of,
    items_without_favourites, label_shown, on_this_day::row_shown, press_shortcut, run_for,
    search_for, shown_timeline, sidebar_count, small_window,
};
use crate::source::{ItemId, LibraryChange, MediaKind};

#[gtk::test]
fn hidden_photos_leave_the_timeline_for_hidden_and_come_back() {
    let mut items = items_without_favourites(20);
    let indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.kind == MediaKind::Photo)
        .map(|(index, _)| index)
        .take(2)
        .collect();
    let photos: Vec<ItemId> = indices.iter().map(|&index| items[index].id).collect();
    let photo_count = items
        .iter()
        .filter(|item| item.kind == MediaKind::Photo)
        .count();
    items[indices[1]].favourite = true;
    let library = Rc::new(SmallLibrary::new(items));
    library.albums.create("Trip".to_owned(), vec![photos[0]]);
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    assert!(!row_shown(&root, "Hidden"));

    // Two hidden at once, from the menu: the header does not offer it.
    click(&view, indices[0], NONE);
    click(&view, indices[1], CTRL);
    assert!(button_labelled(&root, "Hide").is_none());
    WidgetExt::activate_action(&window, "selection.hide", None).expect("hide");
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Hidden {
            items: photos.clone(),
            hidden: true
        })
    );
    assert!(label_shown(&root, "Hid 2 photos."));
    assert_eq!(view.item_count(), 18);
    assert!(!ids_of(&view).contains(&photos[0]) && !ids_of(&view).contains(&photos[1]));
    assert_eq!(
        sidebar_count(&root, "Photos"),
        (photo_count - 2).to_string()
    );
    assert!(row_shown(&root, "Hidden"));
    assert_eq!(sidebar_count(&root, "Hidden"), "2");

    // Out of Favourites, as of the timeline; still in their album and
    // found by search.
    choose_in_sidebar(&root, "Favourites");
    assert!(label_shown(&root, "No favourites yet"));
    choose_in_sidebar(&root, "Trip");
    assert_eq!(ids_of(&shown_timeline(&root)), [photos[0]]);
    search_for(&root, "trip");
    assert_eq!(ids_of(&shown_timeline(&root)), [photos[0]]);

    // Hidden shows them; Unhide brings one back.
    choose_in_sidebar(&root, "Hidden");
    let hidden = shown_timeline(&root);
    assert_eq!(ids_of(&hidden), photos);
    click(&hidden, 0, NONE);
    WidgetExt::activate_action(&window, "selection.unhide", None).expect("unhide");
    run_for(Duration::from_millis(50));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::Hidden {
            items: vec![photos[0]],
            hidden: false
        })
    );
    assert!(label_shown(&root, "Unhid 1 photo."));
    assert_eq!(ids_of(&hidden), [photos[1]]);
    assert_eq!(sidebar_count(&root, "Hidden"), "1");
    choose_in_sidebar(&root, "Photos");
    assert_eq!(view.item_count(), 19);
    assert_eq!(view.items()[indices[0]].id, photos[0]);

    // Undone, it is hidden again; the last one back, the row goes.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(50));
    assert_eq!(view.item_count(), 18);
    assert_eq!(sidebar_count(&root, "Hidden"), "2");
    choose_in_sidebar(&root, "Hidden");
    let hidden = shown_timeline(&root);
    click(&hidden, 0, NONE);
    click(&hidden, 1, CTRL);
    WidgetExt::activate_action(&window, "selection.unhide", None).expect("unhide");
    run_for(Duration::from_millis(50));
    assert!(!row_shown(&root, "Hidden"));
    assert_eq!(sidebar_count(&root, "Photos"), photo_count.to_string());
    window.close();
    run_for(Duration::from_millis(50));
}
