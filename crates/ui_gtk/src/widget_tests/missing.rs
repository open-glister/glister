// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing, moved or deleted outside Glister: their
//! tiles say so without being asked again at each layout, until the window
//! comes back to the front or the timeline changes, and a file put back
//! shows; the viewer says where the file was expected, and a slideshow
//! skips them. Missing files lists them, and removes from the library,
//! once confirmed, those still missing.

use std::{path::PathBuf, rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    PAST_INTERVAL, SmallLibrary, choose_in_sidebar, descendants, dialog_button, generate_items,
    header_button, header_title, ids_of, label_shown, press_escape, press_in_viewer,
    press_shortcut, run_for, shown_timeline, sidebar_count, small_window, title_of, viewer_shown,
    viewer_title, viewer_widget,
};
use crate::{
    layout::TileStyle,
    source::{ItemId, MediaKind, TimelineItem},
    tile::Tile,
};

const TOOLTIP: &str = "Original file not found";

/// Where the library expects the original of the item numbered `number`.
fn expected_path(number: u64) -> PathBuf {
    PathBuf::from(format!("/home/user/Pictures/2019/05/IMG_{number:04}.JPG"))
}

/// The shown tile of `id`, if it has one.
fn tile_of(root: &gtk::Widget, id: ItemId) -> Option<Tile> {
    descendants::<Tile>(root)
        .into_iter()
        .find(|tile| tile.is_child_visible() && tile.id() == Some(id))
}

/// The viewer's message, its file name and folder, while it is shown.
fn message_shown(root: &gtk::Widget) -> Option<(String, String)> {
    let labels = descendants::<gtk::Label>(&viewer_widget(root));
    let line = |class: &str| {
        labels
            .iter()
            .find(|label| label.has_css_class(class))
            .filter(|label| label.is_drawable())
            .map(|label| label.label().to_string())
    };
    line("viewer-message-title")?;
    Some((line("viewer-message-name")?, line("viewer-message-folder")?))
}

#[gtk::test]
fn missing_originals_show_on_their_tiles_until_put_back() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let (gone, back, later) = (items[1].id, items[3].id, items[4].id);
    for id in [gone, back, later] {
        library.missing.borrow_mut().insert(id, expected_path(id.0));
    }
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    for id in [gone, back, later] {
        let tile = tile_of(&root, id).expect("a tile");
        assert!(tile.is_missing());
        assert_eq!(tile.tooltip_text().as_deref(), Some(TOOLTIP));
    }
    let other = tile_of(&root, items[0].id).expect("a tile");
    assert!(!other.is_missing() && other.tooltip_text().is_none());

    // Laid out again, in every style: not asked again.
    let asked = library.thumbnails_asked.get();
    for style in [TileStyle::Whole, TileStyle::Mosaic, TileStyle::Square] {
        view.set_style(style);
        run_for(Duration::from_millis(50));
    }
    assert_eq!(library.thumbnails_asked.get(), asked);
    assert!(tile_of(&root, gone).is_some_and(|tile| tile.is_missing()));

    // One is put back, then the window comes back to the front: the
    // missing are asked again, and it shows.
    library.missing.borrow_mut().remove(&back);
    view.ask_again();
    run_for(Duration::from_millis(200));
    assert!(library.thumbnails_asked.get() > asked);
    let tile = tile_of(&root, back).expect("a tile");
    assert!(!tile.is_missing() && tile.tooltip_text().is_none());
    assert!(tile_of(&root, gone).is_some_and(|tile| tile.is_missing()));

    // Another, then the timeline changes: the same.
    library.missing.borrow_mut().remove(&later);
    library.reload(items);
    run_for(Duration::from_millis(200));
    assert!(!tile_of(&root, later).expect("a tile").is_missing());
    assert!(tile_of(&root, gone).is_some_and(|tile| tile.is_missing()));
    window.close();
    run_for(Duration::from_millis(50));
}

/// Three photos in a row whose titles differ, from the start of `items`.
fn three_photos(items: &[TimelineItem]) -> usize {
    (0..items.len() - 2)
        .find(|&start| {
            let three = &items[start..start + 3];
            three.iter().all(|item| item.kind == MediaKind::Photo)
                && title_of(&three[0]) != title_of(&three[1])
                && title_of(&three[1]) != title_of(&three[2])
                && title_of(&three[0]) != title_of(&three[2])
        })
        .expect("three photos in a row")
}

#[gtk::test]
fn the_viewer_says_where_the_original_was_and_a_slideshow_skips_it() {
    let library = Rc::new(SmallLibrary::new(generate_items(40, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let items = shown_timeline(&root).items();
    let start = three_photos(&items);
    let gone = items[start + 1].id;
    library
        .missing
        .borrow_mut()
        .insert(gone, expected_path(gone.0));
    let titles: Vec<String> = items[start..start + 3].iter().map(title_of).collect();

    shown_timeline(&root).emit_by_name::<()>("item-activated", &[&(start as u32)]);
    run_for(Duration::from_millis(100));
    assert!(viewer_shown(&root));
    assert_eq!(message_shown(&root), None);

    // In place of the picture: the file's name and its folder, which can
    // be selected and copied without taking the arrows away.
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert_eq!(viewer_title(&root), titles[1]);
    let (name, folder) = message_shown(&root).expect("the message");
    assert_eq!(name, format!("IMG_{:04}.JPG", gone.0));
    assert_eq!(folder, "/home/user/Pictures/2019/05");
    for label in descendants::<gtk::Label>(&viewer_widget(&root))
        .into_iter()
        .filter(|label| label.has_css_class("viewer-message-folder"))
    {
        assert!(label.is_selectable() && !label.is_focusable());
    }
    assert!(press_in_viewer(&root, "Right|Page_Down"));
    assert_eq!(viewer_title(&root), titles[2]);
    assert_eq!(message_shown(&root), None);
    assert!(press_in_viewer(&root, "Left|Page_Up"));
    assert!(message_shown(&root).is_some(), "known at once");

    // From the picture before it, a slideshow goes straight past it.
    assert!(press_in_viewer(&root, "Left|Page_Up"));
    assert_eq!(viewer_title(&root), titles[0]);
    assert!(press_shortcut(&window, "F5"));
    run_for(PAST_INTERVAL);
    assert_eq!(viewer_title(&root), titles[2]);
    assert!(press_in_viewer(&root, "Left|Page_Up"));
    assert_eq!(viewer_title(&root), titles[0]);

    press_escape(&window);
    press_escape(&window);
    assert!(!viewer_shown(&root));
    assert_eq!(message_shown(&root), None);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_missing_video_shows_the_message_without_its_controls() {
    let library = Rc::new(SmallLibrary::new(generate_items(40, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let items = shown_timeline(&root).items();
    let index = items
        .iter()
        .position(|item| matches!(item.kind, MediaKind::Video { .. }))
        .expect("a video");
    let gone = items[index].id;
    library
        .missing
        .borrow_mut()
        .insert(gone, expected_path(gone.0));
    library
        .video_files
        .borrow_mut()
        .insert(gone, expected_path(gone.0));

    shown_timeline(&root).emit_by_name::<()>("item-activated", &[&(index as u32)]);
    run_for(Duration::from_millis(200));
    assert!(viewer_shown(&root));
    assert!(message_shown(&root).is_some());
    let controls_shown = descendants::<gtk::Box>(&viewer_widget(&root))
        .into_iter()
        .any(|widget| widget.has_css_class("video-controls") && widget.is_drawable());
    assert!(!controls_shown);
    let failure_shown = descendants::<gtk::Label>(&root)
        .into_iter()
        .any(|label| label.label().starts_with("Cannot play this video") && label.is_drawable());
    assert!(!failure_shown);
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_slideshow_opened_on_a_missing_original_moves_on_at_once() {
    let library = Rc::new(SmallLibrary::new(generate_items(40, 7)));
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let items = view.items();
    let start = three_photos(&items);
    let gone = items[start].id;
    library
        .missing
        .borrow_mut()
        .insert(gone, expected_path(gone.0));

    super::click(&view, start, super::NONE);
    assert!(press_shortcut(&window, "F5"));
    run_for(Duration::from_millis(200));
    assert_eq!(viewer_title(&root), title_of(&items[start + 1]));
    assert_eq!(message_shown(&root), None);
    press_escape(&window);
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn missing_files_lists_them_and_removes_from_the_library_only_those_still_missing() {
    let items = generate_items(20, 7);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let mut lost = vec![items[2].id, items[5].id, items[9].id];
    lost.sort();
    for &id in &lost {
        library.missing.borrow_mut().insert(id, expected_path(id.0));
    }
    let (window, root) = small_window(Rc::clone(&library));
    run_for(Duration::from_millis(100));
    assert_eq!(sidebar_count(&root, "Missing files"), "3");

    // Photos never offers to remove from the library.
    assert!(press_shortcut(&window, "<Control>a"));
    assert!(header_button(&root, "Remove from library…").is_none());

    choose_in_sidebar(&root, "Missing files");
    assert_eq!(header_title(&root), "Missing files");
    let view = shown_timeline(&root);
    let mut shown = ids_of(&view);
    shown.sort();
    assert_eq!(shown, lost);

    // One is put back meanwhile: it stays, with its file.
    library.missing.borrow_mut().remove(&lost[1]);
    assert!(press_shortcut(&window, "<Control>a"));
    let selected = view.selected_items();
    let what = crate::albums::items_text(&selected);
    header_button(&root, "Remove from library…")
        .expect("Remove from library")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    let (dialog, cancel) = dialog_button(&format!("Remove {what} from the library?"), "Cancel");
    assert!(label_shown(
        dialog.upcast_ref(),
        "Glister forgets them, with their tags, albums, faces and edits. This cannot be \
         undone. No file is touched: any found on disk now stays in the library."
    ));
    cancel.emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(view.item_count(), 3);

    header_button(&root, "Remove from library…")
        .expect("Remove from library")
        .emit_clicked();
    run_for(Duration::from_millis(100));
    dialog_button(
        &format!("Remove {what} from the library?"),
        "Remove from Library",
    )
    .1
    .emit_clicked();
    run_for(Duration::from_millis(200));
    let kept = selected
        .iter()
        .find(|item| item.id == lost[1])
        .expect("kept")
        .clone();
    let gone: Vec<TimelineItem> = selected
        .into_iter()
        .filter(|item| item.id != lost[1])
        .collect();
    assert!(label_shown(
        &root,
        &format!(
            "Removed {} from the library. {} stays in the library: found on disk.",
            crate::albums::items_text(&gone),
            crate::albums::items_text(&[kept]),
        )
    ));
    assert!(ids_of(&view).is_empty());
    assert!(label_shown(&root, "No missing files"));
    choose_in_sidebar(&root, "Photos");
    let photos = ids_of(&shown_timeline(&root));
    assert_eq!(photos.len(), 18);
    assert!(photos.contains(&lost[1]));
    window.close();
    run_for(Duration::from_millis(50));
}
