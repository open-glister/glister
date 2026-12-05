// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates: in the sidebar only while there are groups of copies; its
//! page shows each group's photos with their facts, keeps the one the
//! user chooses and forgets a group that is not duplicates; "Move marked
//! to Trash…" asks first, then moves exactly the copies shown marked, and
//! undo brings them back.

use std::{collections::HashSet, path::PathBuf, rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    SmallLibrary, choose_in_sidebar, descendants, dialog_button, generate_items, header_button,
    header_title, label_shown, press_shortcut, run_for, sidebar_count, small_window,
};
use crate::source::{DuplicateGroup, DuplicateItem, DuplicateRemoval, ItemId, MediaKind};

const MOVE: &str = "Move marked to Trash…";

/// A copy of the item numbered `id`, `width` pixels wide, at 4:3.
fn copy(id: ItemId, width: u32) -> DuplicateItem {
    DuplicateItem {
        id,
        file: PathBuf::from(format!("/home/user/Pictures/2019/IMG_{:04}.JPG", id.0)),
        pixel_size: Some((width, width * 3 / 4)),
        file_size: u64::from(width) * 1000,
        format: "JPEG".to_owned(),
        aspect_ratio: 4.0 / 3.0,
        unmerged: None,
    }
}

/// A library of 30 items with two groups of copies among its photos:
/// three copies, then two. Their ids, group by group.
fn library_with_copies() -> (Rc<SmallLibrary>, Vec<Vec<ItemId>>) {
    let items = generate_items(30, 7);
    let photos: Vec<ItemId> = items
        .iter()
        .filter(|item| item.kind == MediaKind::Photo)
        .map(|item| item.id)
        .collect();
    let groups = vec![photos[0..3].to_vec(), photos[3..5].to_vec()];
    let library = SmallLibrary::new(items);
    library.duplicates.replace(
        groups
            .iter()
            .map(|ids| DuplicateGroup {
                items: ids
                    .iter()
                    .enumerate()
                    .map(|(index, &id)| copy(id, 4000 / (index as u32 + 1)))
                    .collect(),
            })
            .collect(),
    );
    (Rc::new(library), groups)
}

/// The "Keep" or "Remove" button of `id`'s card.
fn card_button(root: &gtk::Widget, which: &str, id: ItemId) -> gtk::CheckButton {
    descendants::<gtk::CheckButton>(root)
        .into_iter()
        .find(|button| button.widget_name() == format!("{which}-{}", id.0))
        .expect("the card's button")
}

/// The "Not duplicates" button of the group showing `id`.
fn not_duplicates(root: &gtk::Widget, id: ItemId) -> gtk::Button {
    let keep = card_button(root, "keep", id);
    descendants::<gtk::Button>(root)
        .into_iter()
        .find(|button| {
            button.label().as_deref() == Some("Not duplicates")
                && button
                    .parent()
                    .and_then(|heading| heading.parent())
                    .is_some_and(|group| keep.is_ancestor(&group))
        })
        .expect("Not duplicates")
}

fn sidebar_shows(root: &gtk::Widget, name: &str) -> bool {
    descendants::<gtk::ListBoxRow>(root).into_iter().any(|row| {
        row.is_visible()
            && descendants::<gtk::Label>(row.upcast_ref())
                .iter()
                .any(|label| label.label() == name)
    })
}

/// The items in the Trash.
fn trashed(library: &SmallLibrary) -> HashSet<ItemId> {
    library
        .trash
        .items(&library.items)
        .into_iter()
        .map(|item| item.id)
        .collect()
}

#[gtk::test]
fn duplicates_shows_each_group_and_forgets_one_that_is_not() {
    let (library, groups) = library_with_copies();
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_count(&root, "Duplicates"), "2");

    choose_in_sidebar(&root, "Duplicates");
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "Duplicates");
    assert!(label_shown(
        &root,
        "2 groups of copies · 3 copies marked to remove"
    ));
    // Each photo with its file name, size, file size and format, its
    // folder in a tooltip; the first kept, the others marked.
    let first = groups[0][0];
    assert!(label_shown(&root, &format!("IMG_{:04}.JPG", first.0)));
    let facts = format!(
        "{} · {} · JPEG",
        crate::format::pixel_size(4000, 3000),
        crate::format::file_size(4_000_000)
    );
    assert!(label_shown(&root, &facts));
    let card = card_button(&root, "keep", first)
        .ancestor(gtk::Box::static_type())
        .and_then(|buttons| buttons.parent())
        .expect("the card");
    assert_eq!(
        card.tooltip_text().as_deref(),
        Some("/home/user/Pictures/2019")
    );
    assert!(card_button(&root, "keep", first).is_active());
    assert!(!card_button(&root, "remove", first).is_visible());
    for &copy in &groups[0][1..] {
        assert!(!card_button(&root, "keep", copy).is_active());
        assert!(card_button(&root, "remove", copy).is_active());
    }

    // The second group is not duplicates: it goes, for good.
    not_duplicates(&root, groups[1][0]).emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(library.duplicates.borrow().len(), 1);
    assert_eq!(sidebar_count(&root, "Duplicates"), "1");
    assert!(label_shown(
        &root,
        "1 group of copies · 2 copies marked to remove"
    ));

    // So is the first: Duplicates leaves the sidebar.
    not_duplicates(&root, groups[0][0]).emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.duplicates.borrow().is_empty());
    assert!(!sidebar_shows(&root, "Duplicates"));
    assert!(label_shown(&root, "No duplicates"));
    assert!(trashed(&library).is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_move_takes_exactly_the_copies_shown_marked_and_undo_brings_them_back() {
    let (library, groups) = library_with_copies();
    let (a, b) = (&groups[0], &groups[1]);
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Duplicates");
    run_for(Duration::from_millis(100));

    // The second photo is kept instead, and is stored as kept; the third
    // is unmarked. The groups read again meanwhile keep both.
    card_button(&root, "keep", a[1]).set_active(true);
    run_for(Duration::from_millis(100));
    assert_eq!(library.duplicates.borrow()[0].items[0].id, a[1]);
    assert!(card_button(&root, "keep", a[1]).is_active());
    assert!(card_button(&root, "remove", a[0]).is_active());
    card_button(&root, "remove", a[2]).set_active(false);
    library.reload(library.items.clone());
    run_for(Duration::from_millis(100));
    assert!(card_button(&root, "keep", a[1]).is_active());
    assert!(!card_button(&root, "remove", a[2]).is_active());
    assert!(label_shown(
        &root,
        "2 groups of copies · 2 copies marked to remove"
    ));

    // Cancelled: nothing moves.
    header_button(&root, MOVE).expect(MOVE).emit_clicked();
    run_for(Duration::from_millis(100));
    let question = "Move 2 copies marked in 2 groups to the Trash?";
    dialog_button(question, "Cancel").1.emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(library.removals.borrow().is_empty());
    assert!(trashed(&library).is_empty());

    // Confirmed: exactly the copies marked, each with its kept photo.
    header_button(&root, MOVE).expect(MOVE).emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button(question, "Move to Trash").1.emit_clicked();
    run_for(Duration::from_millis(200));
    assert_eq!(
        *library.removals.borrow(),
        vec![vec![
            DuplicateRemoval {
                keep: a[1],
                remove: vec![a[0]],
            },
            DuplicateRemoval {
                keep: b[0],
                remove: vec![b[1]],
            },
        ]]
    );
    assert_eq!(trashed(&library), HashSet::from([a[0], b[1]]));
    assert!(label_shown(&root, "Moved 2 photos to the Trash."));
    // What is left: the kept photo and the copy unmarked.
    assert_eq!(sidebar_count(&root, "Duplicates"), "1");
    assert!(label_shown(
        &root,
        "1 group of copies · 0 copies marked to remove"
    ));
    assert!(!header_button(&root, MOVE).expect(MOVE).is_sensitive());

    // Undone: back out of the Trash. The list shown stays as it is, so
    // nothing the user has not seen can be moved; a note offers the group
    // found again.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(200));
    assert!(trashed(&library).is_empty());
    assert_eq!(sidebar_count(&root, "Duplicates"), "2");
    assert!(label_shown(
        &root,
        "1 group of copies · 0 copies marked to remove"
    ));
    assert!(label_shown(&root, "1 more group found"));
    assert!(!header_button(&root, MOVE).expect(MOVE).is_sensitive());
    super::button_labelled(&root, "Show")
        .expect("Show")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    assert!(label_shown(
        &root,
        "2 groups of copies · 2 copies marked to remove"
    ));
    assert!(!label_shown(&root, "1 more group found"));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_copy_holding_what_the_merge_leaves_is_not_marked_by_itself() {
    let (library, groups) = library_with_copies();
    let named = groups[0][2];
    library.duplicates.borrow_mut()[0].items[2].unmerged =
        Some("Has a title or comment".to_owned());
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    choose_in_sidebar(&root, "Duplicates");
    run_for(Duration::from_millis(100));

    assert!(label_shown(&root, "Has a title or comment"));
    assert!(!card_button(&root, "remove", named).is_active());
    assert!(card_button(&root, "remove", groups[0][1]).is_active());
    assert!(label_shown(
        &root,
        "2 groups of copies · 2 copies marked to remove"
    ));

    // Marked by hand, it moves with the others.
    card_button(&root, "remove", named).set_active(true);
    assert!(label_shown(
        &root,
        "2 groups of copies · 3 copies marked to remove"
    ));
    header_button(&root, MOVE).expect(MOVE).emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button(
        "Move 3 copies marked in 2 groups to the Trash?",
        "Move to Trash",
    )
    .1
    .emit_clicked();
    run_for(Duration::from_millis(200));
    assert_eq!(
        trashed(&library),
        HashSet::from([groups[0][1], named, groups[1][1]])
    );
    window.close();
    run_for(Duration::from_millis(50));
}
