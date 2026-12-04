// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Smart albums: a search saved from its page, listed among the albums
//! with an icon of its own, showing what the search finds each time it
//! opens, renamed and deleted as an album, never edited by hand.

use std::{rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    NONE, SmallLibrary, answer_popover, choose_in_sidebar, click, descendants, dialog_button,
    header_button, header_title, ids_of, items_without_favourites, label_shown, press_shortcut,
    run_for, search_field, search_for, shown_timeline, sidebar_albums, sidebar_rows_with_icon,
    small_window,
};
use crate::source::{Album, AlbumId, ItemId, LibraryChange};

/// The labels of the sidebar's smart album rows, in order.
fn sidebar_smart_albums(root: &gtk::Widget) -> Vec<String> {
    sidebar_rows_with_icon(root, "folder-saved-search-symbolic")
}

/// The popover open.
fn open_popover(root: &gtk::Widget) -> gtk::Popover {
    descendants::<gtk::Popover>(root)
        .into_iter()
        .find(|popover| popover.is_visible())
        .expect("a popover")
}

#[gtk::test]
fn a_search_is_saved_as_a_smart_album_that_shows_what_it_finds_now() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(40)));
    let mut in_paris: Vec<ItemId> = library
        .items
        .iter()
        .step_by(5)
        .map(|item| item.id)
        .collect();
    let paris = library
        .tags
        .create("Paris", None, &in_paris)
        .expect("Paris");
    library.albums.create("Trip".to_owned(), Vec::new());
    let (window, root) = small_window(Rc::clone(&library));

    // Saved from the search's page, named from the query by default.
    search_for(&root, "paris");
    header_button(&root, "Save as smart album…")
        .expect("Save as smart album")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    let entry = descendants::<gtk::Text>(open_popover(&root).upcast_ref())
        .into_iter()
        .next()
        .expect("the name's entry");
    assert_eq!(entry.text(), "paris");
    answer_popover(&root, "Paris trips");
    let smart = AlbumId(2);
    assert!(library.albums.albums().contains(&Album {
        id: smart,
        name: "Paris trips".to_owned(),
        query: Some("paris".to_owned()),
    }));
    assert_eq!(library.albums.items(smart), Vec::new(), "no item stored");

    // It opens at once, listed apart from the albums made by hand.
    assert_eq!(sidebar_smart_albums(&root), ["Paris trips"]);
    assert_eq!(sidebar_albums(&root), ["Trip"]);
    assert_eq!(header_title(&root), "Paris trips");
    assert_eq!(search_field(&root).text(), "");
    assert_eq!(ids_of(&shown_timeline(&root)), in_paris);

    // Opened again, it shows what the search finds then.
    let added = library.items[1].id;
    library
        .tags
        .change(LibraryChange::AddTag {
            tag: paris,
            items: vec![added],
        })
        .expect("tagged");
    in_paris.insert(1, added);
    choose_in_sidebar(&root, "Photos");
    library.searches.borrow_mut().clear();
    choose_in_sidebar(&root, "Paris trips");
    assert_eq!(ids_of(&shown_timeline(&root)), in_paris);
    assert_eq!(*library.searches.borrow(), ["paris"]);

    // Nothing leaves it or goes into it by hand.
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    assert!(header_button(&root, "Remove from album").is_none());
    header_button(&root, "Add to album…")
        .expect("Add to another album")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    let chooser = open_popover(&root);
    assert!(label_shown(chooser.upcast_ref(), "Trip"));
    assert!(!label_shown(chooser.upcast_ref(), "Paris trips"));
    chooser.popdown();
    run_for(Duration::from_millis(50));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_smart_album_is_renamed_and_deleted_without_its_pictures() {
    let library = Rc::new(SmallLibrary::new(items_without_favourites(20)));
    let smart = library
        .albums
        .create_smart("Photos only".to_owned(), "photo".to_owned());
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Photos only");

    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    answer_popover(&root, "Stills");
    assert_eq!(sidebar_smart_albums(&root), ["Stills"]);
    assert_eq!(header_title(&root), "Stills");
    assert_eq!(library.albums.query(smart).as_deref(), Some("photo"));

    header_button(&root, "Delete album…")
        .expect("Delete")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let (_, delete) = dialog_button("Delete the album “Stills”?", "Delete");
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::DeleteAlbum(smart))
    );
    assert!(sidebar_smart_albums(&root).is_empty());
    assert_eq!(header_title(&root), "Photos");
    assert_eq!(shown_timeline(&root).item_count(), 20);

    // Undone, it comes back still saving its search.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_smart_albums(&root), ["Stills"]);
    assert_eq!(library.albums.query(smart).as_deref(), Some("photo"));
    window.close();
    run_for(Duration::from_millis(50));
}
