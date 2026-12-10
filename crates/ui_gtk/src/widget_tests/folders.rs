// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Folders in the sidebar: albums and tags dragged on each other, into a
//! folder and out of it, and an album or a tag deleted from its row.

use std::{rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use super::{
    SmallLibrary, answer_popover, descendants, dialog_button, items_without_favourites,
    label_shown, pill_button, pill_says, press_shortcut, run_for, sidebar_tags, small_window,
};
use crate::source::{ItemId, LibraryChange};

/// The sidebar's row showing `name`.
fn sidebar_row(root: &gtk::Widget, name: &str) -> gtk::ListBoxRow {
    descendants::<gtk::ListBoxRow>(root)
        .into_iter()
        .find(|row| {
            row.is_visible()
                && descendants::<gtk::Label>(row.upcast_ref())
                    .iter()
                    .any(|label| label.label() == name)
        })
        .expect("the row")
}

/// The sidebar's list.
fn sidebar_list(root: &gtk::Widget) -> gtk::ListBox {
    descendants::<gtk::ListBox>(root)
        .into_iter()
        .find(|list| list.has_css_class("sidebar-list"))
        .expect("the sidebar")
}

/// The controller of `widget` that is a `T` and that `wanted` picks.
fn controller<T: IsA<glib::Object>>(
    widget: &impl IsA<gtk::Widget>,
    wanted: impl Fn(&T) -> bool,
) -> Option<T> {
    widget
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<T>().ok())
        .find(wanted)
}

/// The middle of `row`, in the sidebar's list.
fn middle(list: &gtk::ListBox, row: &gtk::ListBoxRow) -> (f64, f64) {
    let bounds = row.compute_bounds(list).expect("the row's place");
    (
        f64::from(bounds.x() + bounds.width() / 2.0),
        f64::from(bounds.y() + bounds.height() / 2.0),
    )
}

/// Drags the sidebar's row showing `dragged` and drops it on the row
/// showing `onto`: whether the drop was taken. As GTK does, a drop is
/// offered only to a row that takes what is dragged.
fn drag_row(root: &gtk::Widget, dragged: &str, onto: &str) -> bool {
    let list = sidebar_list(root);
    let source = controller::<gtk::DragSource>(&list, |_| true).expect("the list's drag source");
    let (x, y) = middle(&list, &sidebar_row(root, dragged));
    let content = source
        .emit_by_name::<Option<gdk::ContentProvider>>("prepare", &[&x, &y])
        .expect("what the row drags");
    let kind = content.formats().types()[0];
    let value = content.value(kind).expect("its value");
    let Some(target) = controller::<gtk::DropTarget>(&sidebar_row(root, onto), |target| {
        target.types().contains(&kind)
    }) else {
        return false;
    };
    let taken = target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(value), &10.0, &10.0]);
    run_for(Duration::from_millis(100));
    taken
}

/// Whether a popover is open in `root`.
fn popover_open(root: &gtk::Widget) -> bool {
    descendants::<gtk::Popover>(root)
        .iter()
        .any(|popover| popover.is_visible())
}

/// The sidebar's albums and their folders, in order: a folder ends in
/// "/", and an album in a folder is indented.
fn sidebar_album_tree(root: &gtk::Widget) -> Vec<String> {
    let list = sidebar_list(root);
    (0..)
        .map_while(|index| list.row_at_index(index))
        .filter_map(|row| {
            let icon = descendants::<gtk::Image>(row.upcast_ref())
                .first()
                .and_then(|image| image.icon_name())?;
            let name = descendants::<gtk::Label>(row.upcast_ref())
                .into_iter()
                .find(|label| !label.has_css_class("sidebar-count"))
                .map(|label| label.label())?;
            let indented = row
                .child()
                .is_some_and(|content| content.margin_start() > 0);
            match icon.as_str() {
                "folder-symbolic" if row.has_css_class("sidebar-folder") => {
                    Some(format!("{name}/"))
                }
                "folder-pictures-symbolic" | "folder-saved-search-symbolic" if indented => {
                    Some(format!("  {name}"))
                }
                "folder-pictures-symbolic" | "folder-saved-search-symbolic" => {
                    Some(name.to_string())
                }
                _ => None,
            }
        })
        .collect()
}

/// Asks for the menu of the sidebar's row showing `name`, with a secondary
/// click, and chooses Delete in it.
fn delete_from_menu(root: &gtk::Widget, name: &str) {
    let (list, row) = (sidebar_list(root), sidebar_row(root, name));
    let click =
        controller::<gtk::GestureClick>(&list, |click| click.button() == gdk::BUTTON_SECONDARY)
            .expect("the menu's click");
    let (x, y) = middle(&list, &row);
    click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
    run_for(Duration::from_millis(50));
    let menu = descendants::<gtk::PopoverMenu>(row.upcast_ref())
        .into_iter()
        .next()
        .expect("the row's menu");
    assert!(label_shown(menu.upcast_ref(), "Delete…"));
    WidgetExt::activate_action(&row, "row.delete", None).expect("delete");
    menu.popdown();
    run_for(Duration::from_millis(100));
}

#[gtk::test]
fn albums_go_in_a_folder_by_drag_and_drop_and_out_again() {
    let library = SmallLibrary::new(items_without_favourites(20));
    let held: Vec<ItemId> = library.items[..2].iter().map(|item| item.id).collect();
    let alps = library.albums.create("Alps".to_owned(), held.clone());
    let rome = library.albums.create("Rome".to_owned(), Vec::new());
    let zoo = library.albums.create("Zoo".to_owned(), Vec::new());
    let summers = library
        .albums
        .create_smart("Summers".to_owned(), "summer".to_owned());
    library.tags.create("Cars", None, &[]).expect("Cars");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Alps", "Rome", "Summers", "Zoo"]
    );

    // An album stays an album: it takes no tag, and a tag takes no album.
    assert!(!drag_row(&root, "Cars", "Alps"));
    assert!(!drag_row(&root, "Alps", "Cars"));
    assert!(!drag_row(&root, "Alps", "Tags"));
    // Dropped on itself, it stays, and nothing is asked.
    assert!(!drag_row(&root, "Alps", "Alps"));
    assert!(!popover_open(&root));
    assert!(library.changes.borrow().is_empty());

    // On another album: a new folder, once named, holds both.
    assert!(drag_row(&root, "Rome", "Alps"));
    assert!(
        library.changes.borrow().is_empty(),
        "not before it is named"
    );
    answer_popover(&root, "Trips");
    let trips = Some("Trips".to_owned());
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![
            (alps, trips.clone()),
            (rome, trips.clone())
        ]))
    );
    assert_eq!(
        sidebar_album_tree(&root),
        ["Summers", "Trips/", "  Alps", "  Rome", "Zoo"]
    );
    // The folder holds no picture: its albums keep theirs.
    assert_eq!(library.albums.items(alps), held);

    // On the folder, or on an album in it: into the folder. A smart album
    // goes in one as any album.
    assert!(drag_row(&root, "Zoo", "Trips"));
    assert!(drag_row(&root, "Summers", "Rome"));
    assert!(!popover_open(&root));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![(summers, trips.clone())]))
    );
    assert_eq!(
        sidebar_album_tree(&root),
        ["Trips/", "  Alps", "  Rome", "  Summers", "  Zoo"]
    );

    // On the heading, or on "New album": out of it. Undone, it is back.
    assert!(drag_row(&root, "Zoo", "Albums"));
    assert!(drag_row(&root, "Summers", "New album"));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Summers", "Trips/", "  Alps", "  Rome", "Zoo"]
    );
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![(summers, trips.clone())]))
    );
    assert!(drag_row(&root, "Summers", "Albums"));

    // The folder goes with its last album; undoing brings both back.
    assert!(drag_row(&root, "Alps", "Albums"));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Alps", "Summers", "Trips/", "  Rome", "Zoo"]
    );
    assert!(drag_row(&root, "Rome", "New album"));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Alps", "Rome", "Summers", "Zoo"]
    );
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Alps", "Summers", "Trips/", "  Rome", "Zoo"]
    );

    // Deleted from its menu, the last album takes the folder with it, and
    // comes back in it.
    delete_from_menu(&root, "Rome");
    let (dialog, delete) = dialog_button("Delete the album “Rome”?", "Delete");
    assert!(label_shown(
        dialog.upcast_ref(),
        "No photo or video is deleted: they stay in your library and in their other \
         albums. Only the album itself is lost."
    ));
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::DeleteAlbum(rome))
    );
    assert_eq!(sidebar_album_tree(&root), ["Alps", "Summers", "Zoo"]);
    pill_button(&root, "Undo").expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Alps", "Summers", "Trips/", "  Rome", "Zoo"]
    );
    let _ = zoo;
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn tags_go_in_a_folder_by_drag_and_drop_and_a_folder_left_empty_goes() {
    let library = SmallLibrary::new(items_without_favourites(20));
    let tagged: Vec<ItemId> = library.items[..2].iter().map(|item| item.id).collect();
    let paris = library.tags.create("Paris", None, &tagged).expect("Paris");
    let rome = library.tags.create("Rome", None, &[]).expect("Rome");
    library.tags.create("Other", None, &[]).expect("Other");
    library.albums.create("Trip".to_owned(), Vec::new());
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let at_first = [
        ("Other".to_owned(), 0),
        ("Paris".to_owned(), 0),
        ("Rome".to_owned(), 0),
    ];
    assert_eq!(sidebar_tags(&root), at_first);

    // On another tag: a new folder, once named, holds both. It is a tag
    // above them, on no picture.
    assert!(drag_row(&root, "Rome", "Paris"));
    assert!(
        library.changes.borrow().is_empty(),
        "not before it is named"
    );
    answer_popover(&root, "Places");
    let in_places = [
        ("Other".to_owned(), 0),
        ("Places".to_owned(), 0),
        ("Paris".to_owned(), 14),
        ("Rome".to_owned(), 14),
    ];
    assert_eq!(sidebar_tags(&root), in_places);
    let places = library
        .tags
        .tags()
        .into_iter()
        .find(|tag| tag.name == "Places")
        .expect("Places");
    assert_eq!((places.parent, places.count), (None, 0));
    assert_eq!(library.tags.items(paris), tagged);
    let folder_icon = descendants::<gtk::Image>(sidebar_row(&root, "Places").upcast_ref())
        .first()
        .and_then(|image| image.icon_name());
    assert_eq!(folder_icon.as_deref(), Some("folder-symbolic"));

    // Undone, the folder is gone; redone, it is back.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), at_first);
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), in_places);

    // A name with a level in it is refused, as for any tag.
    assert!(drag_row(&root, "Rome", "Other"));
    answer_popover(&root, "A|B");
    assert!(!popover_open(&root));
    assert_eq!(sidebar_tags(&root), in_places);

    // On a folder: into it. A folder dropped on a tag under it stays.
    assert!(drag_row(&root, "Other", "Places"));
    assert!(!popover_open(&root));
    let all_in = [
        ("Places".to_owned(), 0),
        ("Other".to_owned(), 14),
        ("Paris".to_owned(), 14),
        ("Rome".to_owned(), 14),
    ];
    assert_eq!(sidebar_tags(&root), all_in);
    drag_row(&root, "Places", "Paris");
    assert!(!popover_open(&root));
    assert_eq!(sidebar_tags(&root), all_in);

    // On the heading: out of it, without a note while the folder stays.
    assert!(drag_row(&root, "Other", "Tags"));
    assert!(drag_row(&root, "Rome", "Tags"));
    assert!(pill_button(&root, "Undo").is_none());
    assert_eq!(
        sidebar_tags(&root),
        [
            ("Other".to_owned(), 0),
            ("Places".to_owned(), 0),
            ("Paris".to_owned(), 14),
            ("Rome".to_owned(), 0),
        ]
    );
    // The folder goes with the last tag in it, which a note says; Undo
    // brings it back.
    assert!(drag_row(&root, "Paris", "Tags"));
    assert_eq!(sidebar_tags(&root), at_first);
    assert!(pill_says(
        &root,
        "Moved the tag “Paris” to the top; “Places”, left empty, went away."
    ));
    pill_button(&root, "Undo").expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root).len(), 4);
    assert_eq!(sidebar_tags(&root)[2], ("Paris".to_owned(), 14));

    // Delete, on the row with the focus, deletes the tag once confirmed.
    assert!(sidebar_row(&root, "Rome").grab_focus());
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    let (dialog, delete) = dialog_button("Delete the tag “Rome”?", "Delete");
    assert!(label_shown(
        dialog.upcast_ref(),
        "No photo or video is deleted: only the tag itself is lost, and the tags under \
         it. Photos and videos with it, or with a tag under it: 0."
    ));
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::DeleteTag(rome))
    );
    assert_eq!(sidebar_tags(&root).len(), 3);

    // From its menu, a folder goes with the tags under it; Undo brings
    // them back.
    delete_from_menu(&root, "Places");
    let (_, delete) = dialog_button("Delete the tag “Places”?", "Delete");
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), [("Other".to_owned(), 0)]);
    pill_button(&root, "Undo").expect("Undo").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root).len(), 3);
    assert_eq!(library.tags.items(paris), tagged);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn delete_in_the_sidebar_is_about_the_album_not_the_pictures_selected() {
    let library = SmallLibrary::new(items_without_favourites(20));
    let trip = library.albums.create("Trip".to_owned(), Vec::new());
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let view = super::shown_timeline(&root);
    super::click(&view, 0, super::NONE);

    assert!(sidebar_row(&root, "Trip").grab_focus());
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    // Nothing went to the Trash; the album is asked about.
    assert!(library.changes.borrow().is_empty());
    let (_, cancel) = dialog_button("Delete the album “Trip”?", "Cancel");
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.changes.borrow().is_empty());

    assert!(sidebar_row(&root, "Trip").grab_focus());
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    let (_, delete) = dialog_button("Delete the album “Trip”?", "Delete");
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(
        *library.changes.borrow(),
        [LibraryChange::DeleteAlbum(trip)]
    );
    window.close();
    run_for(Duration::from_millis(50));
}
