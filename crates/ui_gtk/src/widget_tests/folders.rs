// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Folders in the sidebar: albums and tags dragged on each other, into a
//! folder made at once and named in its row, and out of it, and an album
//! or a tag deleted from its row. The same moves from the rows' menus, and
//! an album folder renamed or ungrouped from its own. Files dropped on an
//! album or a tag in a folder, and those dropped among them on no row.

use std::{path::PathBuf, rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use super::{
    SmallLibrary, descendants, dialog_button, drop_on_sidebar_row, header_button, header_title,
    imported_item, items_without_favourites, label_shown, label_starting, pill_button, pill_says,
    press_own_shortcut, press_shortcut, run_for, sidebar_tags, small_window,
};
use crate::source::{FolderScan, ItemId, LibraryChange, LocalDateTime, MediaKind, ScannedFile};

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

/// The field a folder's name is edited in, in its row, if one is.
fn name_field(root: &gtk::Widget) -> Option<gtk::Entry> {
    descendants::<gtk::Entry>(sidebar_list(root).upcast_ref())
        .into_iter()
        .find(|entry| entry.has_css_class("sidebar-name"))
}

/// Types `name` in the field a new folder's name is edited in, which has
/// the focus, the default name selected; then presses Enter.
fn name_new_folder(root: &gtk::Widget, default: &str, name: &str) {
    let field = name_field(root).expect("the folder's name, edited in its row");
    assert_eq!(field.text(), default);
    assert!(
        field
            .root()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is_ancestor(&field))
    );
    assert_eq!(
        field.selection_bounds(),
        Some((0, default.chars().count() as i32))
    );
    field.set_text(name);
    field.emit_activate();
    run_for(Duration::from_millis(100));
    assert!(name_field(root).is_none());
}

/// Presses Esc in the field a folder's name is edited in.
fn escape_name(root: &gtk::Widget) {
    let field = name_field(root).expect("the folder's name, edited in its row");
    let keys = controller::<gtk::EventControllerKey>(&field, |_| true).expect("its keys");
    assert!(keys.emit_by_name::<bool>(
        "key-pressed",
        &[&gdk::Key::Escape, &0u32, &gdk::ModifierType::empty()]
    ));
    run_for(Duration::from_millis(100));
    assert!(name_field(root).is_none());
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

/// Opens the menu of the sidebar's row showing `name` from the keyboard,
/// the row given the focus: its entries, those of its submenu included,
/// sorted, and the row.
fn menu_by_key(root: &gtk::Widget, name: &str) -> (Vec<String>, gtk::ListBoxRow) {
    let row = sidebar_row(root, name);
    assert!(row.grab_focus());
    assert!(press_own_shortcut(
        sidebar_list(root).upcast_ref(),
        "Menu|<Shift>F10"
    ));
    run_for(Duration::from_millis(50));
    let menu = descendants::<gtk::PopoverMenu>(row.upcast_ref())
        .into_iter()
        .find(|menu| menu.is_visible())
        .expect("the row's menu");
    let mut entries: Vec<String> = descendants::<gtk::Label>(menu.upcast_ref())
        .into_iter()
        .map(|label| label.label().to_string())
        .filter(|label| !label.is_empty())
        .collect();
    entries.sort();
    entries.dedup();
    (entries, row)
}

/// Chooses the entry of the open menu of `row` whose action is `action`,
/// with `target`, as a click on it does: the menu closes.
fn choose(row: &gtk::ListBoxRow, action: &str, target: Option<&glib::Variant>) {
    WidgetExt::activate_action(row, action, target).expect("the entry's action");
    for menu in descendants::<gtk::PopoverMenu>(row.upcast_ref()) {
        menu.popdown();
    }
    run_for(Duration::from_millis(100));
}

#[gtk::test]
fn albums_and_tags_move_from_their_menus_and_an_album_folder_is_renamed_or_ungrouped() {
    let library = SmallLibrary::new(items_without_favourites(20));
    let alps = library.albums.create("Alps".to_owned(), Vec::new());
    let rome = library.albums.create("Rome".to_owned(), Vec::new());
    let zoo = library.albums.create("Zoo".to_owned(), Vec::new());
    library.tags.create("Paris", None, &[]).expect("Paris");
    library.tags.create("Lyon", None, &[]).expect("Lyon");
    library.tags.create("Other", None, &[]).expect("Other");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let view = super::shown_timeline(&root);
    super::click(&view, 0, super::NONE);
    assert!(drag_row(&root, "Rome", "Alps"));
    name_new_folder(&root, "New folder", "Trips");
    assert_eq!(
        sidebar_album_tree(&root),
        ["Trips/", "  Alps", "  Rome", "Zoo"]
    );
    let trips = Some("Trips".to_owned());

    // An album at the top moves into a folder; nothing moves it to the top.
    let (entries, row) = menu_by_key(&root, "Zoo");
    assert_eq!(entries, ["Delete…", "Move to folder", "Trips"]);
    choose(&row, "row.move-into", Some(&0u32.to_variant()));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![(zoo, trips.clone())]))
    );
    assert_eq!(
        sidebar_album_tree(&root),
        ["Trips/", "  Alps", "  Rome", "  Zoo"]
    );
    // In it, the album is offered no folder but the top.
    let (entries, row) = menu_by_key(&root, "Zoo");
    assert_eq!(entries, ["Delete…", "Move to the top"]);
    choose(&row, "row.move-top", None);
    assert_eq!(
        sidebar_album_tree(&root),
        ["Trips/", "  Alps", "  Rome", "Zoo"]
    );

    // The folder's own menu renames it in its row, one change to undo.
    let (entries, row) = menu_by_key(&root, "Trips");
    assert_eq!(entries, ["Rename…", "Ungroup"]);
    choose(&row, "row.rename", None);
    name_new_folder(&root, "Trips", "Journeys");
    let journeys = Some("Journeys".to_owned());
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![
            (alps, journeys.clone()),
            (rome, journeys.clone())
        ]))
    );
    assert_eq!(
        sidebar_album_tree(&root),
        ["Journeys/", "  Alps", "  Rome", "Zoo"]
    );
    // Delete on its row is not about the pictures selected.
    let changes = library.changes.borrow().len();
    assert!(sidebar_row(&root, "Journeys").grab_focus());
    assert!(press_shortcut(&window, "Delete"));
    run_for(Duration::from_millis(100));
    assert_eq!(library.changes.borrow().len(), changes);
    // Ungrouped, its albums go back to the top and it goes; undone, it
    // is back with them.
    let (_, row) = menu_by_key(&root, "Journeys");
    choose(&row, "row.ungroup", None);
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![
            (alps, None),
            (rome, None)
        ]))
    );
    assert_eq!(sidebar_album_tree(&root), ["Alps", "Rome", "Zoo"]);
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        sidebar_album_tree(&root),
        ["Journeys/", "  Alps", "  Rome", "Zoo"]
    );

    // A tag moves into a tag with tags under it, named by its path, and
    // back to the top. A folder is not offered itself, nor a tag under it.
    assert!(drag_row(&root, "Lyon", "Paris"));
    name_new_folder(&root, "New folder", "Places");
    let (entries, _) = menu_by_key(&root, "Places");
    assert_eq!(entries, ["Delete…"]);
    let (entries, row) = menu_by_key(&root, "Other");
    assert_eq!(entries, ["Delete…", "Move to folder", "Places"]);
    choose(&row, "row.move-into", Some(&0u32.to_variant()));
    assert_eq!(
        sidebar_tags(&root),
        [
            ("Places".to_owned(), 0),
            ("Lyon".to_owned(), 14),
            ("Other".to_owned(), 14),
            ("Paris".to_owned(), 14),
        ]
    );
    let (entries, row) = menu_by_key(&root, "Other");
    assert_eq!(entries, ["Delete…", "Move to the top"]);
    choose(&row, "row.move-top", None);
    assert_eq!(sidebar_tags(&root)[0], ("Other".to_owned(), 0));
    window.close();
    run_for(Duration::from_millis(50));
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

    // On another album: a new folder holds both at once, and is named in
    // its row, without a popover.
    assert!(drag_row(&root, "Rome", "Alps"));
    assert!(!popover_open(&root));
    let new = Some("New folder".to_owned());
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![
            (alps, new.clone()),
            (rome, new.clone())
        ]))
    );
    assert_eq!(
        sidebar_album_tree(&root),
        ["New folder/", "  Alps", "  Rome", "Summers", "Zoo"]
    );
    name_new_folder(&root, "New folder", " Trips ");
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

    // On another tag: a new folder holds both at once, and is named in its
    // row. It is a tag above them, on no picture.
    assert!(drag_row(&root, "Rome", "Paris"));
    assert!(!popover_open(&root));
    assert_eq!(
        sidebar_tags(&root),
        [
            ("New folder".to_owned(), 0),
            ("Paris".to_owned(), 14),
            ("Rome".to_owned(), 14),
            ("Other".to_owned(), 0),
        ]
    );
    name_new_folder(&root, "New folder", "Places");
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

    // Undone, the folder has the name it was made with, then is gone;
    // redone, it is back, then named.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root)[0], ("New folder".to_owned(), 0));
    assert!(name_field(&root).is_none());
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), at_first);
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    assert!(press_shortcut(&window, "<Shift><Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_tags(&root), in_places);
    assert!(name_field(&root).is_none());

    // A name with a level in it is refused, as for any tag: the folder
    // keeps the name it was made with.
    assert!(drag_row(&root, "Rome", "Other"));
    name_new_folder(&root, "New folder", "A|B");
    assert!(pill_says(
        &root,
        "A tag name cannot hold “|”, which other programs read as a level."
    ));
    assert_eq!(sidebar_tags(&root)[0], ("New folder".to_owned(), 0));
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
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
fn a_new_folder_keeps_its_name_at_esc_and_the_name_typed_when_the_focus_leaves() {
    let library = SmallLibrary::new(items_without_favourites(20));
    let alps = library.albums.create("Alps".to_owned(), Vec::new());
    let rome = library.albums.create("Rome".to_owned(), Vec::new());
    let york = library.albums.create("York".to_owned(), Vec::new());
    let zoo = library.albums.create("Zoo".to_owned(), Vec::new());
    library.tags.create("Cars", None, &[]).expect("Cars");
    library.tags.create("Boats", None, &[]).expect("Boats");
    library
        .tags
        .create("new folder", None, &[])
        .expect("new folder");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));

    // Esc keeps the name the folder was made with, and goes nowhere.
    assert!(drag_row(&root, "Rome", "Alps"));
    name_field(&root).expect("the field").set_text("Trips");
    escape_name(&root);
    assert_eq!(
        sidebar_album_tree(&root),
        ["New folder/", "  Alps", "  Rome", "York", "Zoo"]
    );
    assert_eq!(library.changes.borrow().len(), 1);

    // The next one takes another name. The focus leaving keeps the name
    // typed: here the folder's albums go to the folder of that name.
    assert!(drag_row(&root, "Zoo", "York"));
    let second = Some("New folder 2".to_owned());
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::PlaceAlbums(vec![
            (york, second.clone()),
            (zoo, second)
        ]))
    );
    let field = name_field(&root).expect("the field");
    assert_eq!(field.text(), "New folder 2");
    field.set_text("Far");
    assert!(sidebar_row(&root, "Alps").grab_focus());
    run_for(Duration::from_millis(100));
    assert!(name_field(&root).is_none());
    assert_eq!(
        sidebar_album_tree(&root),
        ["Far/", "  York", "  Zoo", "New folder/", "  Alps", "  Rome"]
    );
    // Two steps to undo: the name, then the folder.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        sidebar_album_tree(&root),
        [
            "New folder/",
            "  Alps",
            "  Rome",
            "New folder 2/",
            "  York",
            "  Zoo"
        ]
    );
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(
        sidebar_album_tree(&root),
        ["New folder/", "  Alps", "  Rome", "York", "Zoo"]
    );
    // A name left empty is none: the folder keeps its own.
    assert!(drag_row(&root, "Zoo", "York"));
    name_new_folder(&root, "New folder 2", "  ");
    assert_eq!(library.changes.borrow().len(), 6);
    let _ = (alps, rome);

    // A tag's folder takes a name no tag beside it has, whatever the case.
    assert!(drag_row(&root, "Cars", "Boats"));
    assert_eq!(
        sidebar_tags(&root),
        [
            ("new folder".to_owned(), 0),
            ("New folder 2".to_owned(), 0),
            ("Boats".to_owned(), 14),
            ("Cars".to_owned(), 14),
        ]
    );
    escape_name(&root);
    assert_eq!(sidebar_tags(&root)[1], ("New folder 2".to_owned(), 0));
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

/// One new photo to import, and none the library holds.
fn one_new_photo() -> FolderScan {
    FolderScan {
        files: vec![ScannedFile {
            kind: MediaKind::Photo,
            modified: Some(LocalDateTime(1_700_000_000)),
            bytes: 2_000_000,
        }],
        ..FolderScan::default()
    }
}

/// Clicks the button importing the one new photo.
fn import_the_photo(root: &gtk::Widget) {
    let import = format!(
        "Import All (1 photo, {})",
        crate::format::file_size(2_000_000)
    );
    header_button(root, &import)
        .expect("the import button")
        .emit_clicked();
    run_for(Duration::from_millis(100));
}

#[gtk::test]
fn files_dropped_on_a_tag_or_an_album_in_a_folder_just_made_go_to_it() {
    let mut library = SmallLibrary::new(items_without_favourites(20));
    library.folder_scan = one_new_photo();
    library.albums.create("Alps".to_owned(), Vec::new());
    let rome = library.albums.create("Rome".to_owned(), Vec::new());
    library.tags.create("Cars", None, &[]).expect("Cars");
    let nature = library.tags.create("Nature", None, &[]).expect("Nature");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let dropped = [PathBuf::from("/home/user/Downloads/IMG_1.jpg")];
    let new = vec![imported_item(0)];

    // A tag put in a folder a moment ago, the folder's name still edited
    // in its row: the one new photo dropped on it is imported, and tagged.
    assert!(drag_row(&root, "Nature", "Cars"));
    assert!(name_field(&root).is_some());
    assert!(drop_on_sidebar_row(&root, "Nature", &dropped));
    assert_eq!(
        header_title(&root),
        "For the tag “Nature” (1 photo or video)"
    );
    import_the_photo(&root);
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddTag {
            tag: nature,
            items: new.clone()
        })
    );
    let report = label_starting(&root, "1 photo or video imported").expect("the report");
    assert!(
        report.contains("Tagged 1 photo or video with “Nature”."),
        "{report}"
    );

    // An album in a folder made and named: the same.
    assert!(drag_row(&root, "Rome", "Alps"));
    name_new_folder(&root, "New folder", "Trips");
    assert!(drop_on_sidebar_row(&root, "Rome", &dropped));
    assert_eq!(
        header_title(&root),
        "For the album “Rome” (1 photo or video)"
    );
    import_the_photo(&root);
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::AddToAlbum {
            album: rome,
            items: new
        })
    );
    // Not the first label of a report: the tag's still fades behind it.
    assert!(descendants::<gtk::Label>(&root).iter().any(|label| {
        label.is_drawable() && label.label().contains("Added 1 photo or video to “Rome”.")
    }));
    window.close();
}

#[gtk::test]
fn files_held_among_the_albums_and_tags_on_no_row_are_refused() {
    let mut library = SmallLibrary::new(items_without_favourites(20));
    library.folder_scan = one_new_photo();
    library.albums.create("Trip".to_owned(), Vec::new());
    library.tags.create("Cars", None, &[]).expect("Cars");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let target = controller::<gtk::DropTarget>(&window, |_| true).expect("the window's target");
    // The action the window offers files held at a point of it.
    let offered = |(x, y): (f64, f64)| target.emit_by_name::<gdk::DragAction>("motion", &[&x, &y]);
    // A point of the window in the sidebar's row showing `name`, `below`
    // its top.
    let in_row = |name: &str, below: f32| {
        let bounds = sidebar_row(&root, name)
            .compute_bounds(&window)
            .expect("the row's place");
        (
            f64::from(bounds.x() + bounds.width() / 2.0),
            f64::from(bounds.y() + below),
        )
    };
    let height = |name: &str| sidebar_row(&root, name).height() as f32;

    // On the pictures, and on the library's rows: offered for import.
    assert_eq!(offered((600.0, 400.0)), gdk::DragAction::COPY);
    assert_eq!(offered(in_row("Photos", 5.0)), gdk::DragAction::COPY);
    assert_eq!(offered(in_row("Trash", 5.0)), gdk::DragAction::COPY);
    // Among the albums and the tags, the rows of an album and of a tag
    // take them, before the window. Anywhere else there, a heading, the
    // space under a row, the room under the last tag, they are refused:
    // no import leaves out the album or the tag that was just missed.
    let none = gdk::DragAction::empty();
    assert_eq!(offered(in_row("Albums", 5.0)), none);
    assert_eq!(offered(in_row("New album", 5.0)), none);
    assert_eq!(offered(in_row("Tags", 5.0)), none);
    assert_eq!(offered(in_row("Trip", height("Trip") + 0.5)), none);
    assert_eq!(offered(in_row("Cars", height("Cars") + 0.5)), none);
    assert_eq!(offered(in_row("Cars", 200.0)), none);
    // Beside the sidebar, at the height of a tag: the pictures again.
    let (_, y) = in_row("Cars", 5.0);
    assert_eq!(offered((600.0, y)), gdk::DragAction::COPY);

    // Dropped there all the same, they go nowhere.
    let files = gdk::FileList::from_array(&[gtk::gio::File::for_path("/home/user/IMG_1.jpg")]);
    let (x, y) = in_row("Tags", 5.0);
    assert!(!target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &x, &y]));
    run_for(Duration::from_millis(100));
    assert!(library.scanned.borrow().is_empty());
    assert_eq!(header_title(&root), "Photos");
    window.close();
}

#[gtk::test]
fn an_import_for_a_tag_deleted_meanwhile_says_nothing_was_tagged() {
    let (open_gate, gate) = async_channel::bounded(1);
    let mut library = SmallLibrary::new(items_without_favourites(20));
    library.folder_scan = one_new_photo();
    library.folder_gate = Some(gate);
    library.tags.create("Cars", None, &[]).expect("Cars");
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));

    assert!(drop_on_sidebar_row(
        &root,
        "Cars",
        &[PathBuf::from("/home/user/Downloads/IMG_1.jpg")]
    ));
    import_the_photo(&root);
    // While the photo is copied, the tag is deleted.
    delete_from_menu(&root, "Cars");
    let (_, delete) = dialog_button("Delete the tag “Cars”?", "Delete");
    delete.emit_clicked();
    run_for(Duration::from_millis(100));
    let changes = library.changes.borrow().len();
    open_gate.send_blocking(()).expect("open the gate");
    run_for(Duration::from_millis(100));

    // The report does not read as if the import did all it was for.
    let report = label_starting(&root, "1 photo or video imported").expect("the report");
    assert!(
        report.contains("The tag is gone: nothing was tagged with it."),
        "{report}"
    );
    assert_eq!(library.changes.borrow().len(), changes);
    window.close();
}
