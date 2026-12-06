// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Events: their page lists a card per event, the newest first; a card
//! opens the event's photos, whose page renames it and whose pictures'
//! menu makes one of them its cover. Search finds an event by its name.
//! The pointer across a card's cover skims the event's pictures. Cards
//! selected with Ctrl and Shift merge; pictures selected in an event move
//! to a new one. Both are undone.

use std::{rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use super::{
    CTRL, NONE, SHIFT, SmallLibrary, choose_in_sidebar, click, controller, descendants,
    header_button, header_title, ids_of, items_without_favourites, label_shown, menu_entries,
    press_shortcut, run_for, search_for, shown_timeline, sidebar_count, small_window, tile_centre,
};
use crate::{
    events_page::EventCover,
    format,
    source::{CivilDateTime, EventId, ItemId, LibraryChange, LocalDateTime, TimelineItem},
    timeline_view::TimelineView,
};

/// The cards the Events page shows, in order, by their title.
fn cards(root: &gtk::Widget) -> Vec<(gtk::Button, String)> {
    let mut cards: Vec<_> = descendants::<gtk::Button>(root)
        .into_iter()
        .filter(|button| button.has_css_class("event-card") && button.is_mapped())
        .map(|button| {
            let title = descendants::<gtk::Label>(button.upcast_ref())
                .into_iter()
                .find(|label| label.has_css_class("card-title"))
                .expect("its title")
                .label()
                .to_string();
            (button, title)
        })
        .collect();
    // `descendants` lists siblings last first.
    cards.reverse();
    cards
}

fn titles(root: &gtk::Widget) -> Vec<String> {
    cards(root).into_iter().map(|(_, title)| title).collect()
}

/// The titles of the cards shown selected.
fn selected_titles(root: &gtk::Widget) -> Vec<String> {
    cards(root)
        .into_iter()
        .filter(|(button, _)| button.has_css_class("selected"))
        .map(|(_, title)| title)
        .collect()
}

/// Clicks the card of `event` with `modifiers`, as its press does with
/// Ctrl or Shift held.
fn click_card(root: &gtk::Widget, event: EventId, modifiers: gdk::ModifierType) {
    let (button, _) = cards(root).into_iter().next().expect("a card");
    button
        .activate_action(
            "events.select",
            Some(&(event.0, modifiers.bits()).to_variant()),
        )
        .expect("the page's action");
    run_for(Duration::from_millis(20));
}

/// Opens the card titled `title`.
fn open_card(root: &gtk::Widget, title: &str) {
    let (button, _) = cards(root)
        .into_iter()
        .find(|(_, shown)| shown == title)
        .expect("the card");
    button.emit_clicked();
    run_for(Duration::from_millis(100));
}

/// The entries of the context menu opened on the picture at `index`.
fn menu_on(root: &gtk::Widget, view: &TimelineView, index: usize) -> Vec<String> {
    let secondary =
        controller::<gtk::GestureClick>(view, |gesture| gesture.button() == gdk::BUTTON_SECONDARY);
    let (x, y) = tile_centre(view, index);
    secondary.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
    run_for(Duration::from_millis(100));
    menu_entries(root)
}

#[gtk::test]
fn events_list_open_rename_and_take_a_cover() {
    let items = items_without_favourites(20);
    let older: Vec<&TimelineItem> = items.iter().rev().take(3).collect();
    let newer: Vec<&TimelineItem> = items.iter().take(4).collect();
    let (older_ids, newer_ids): (Vec<ItemId>, Vec<ItemId>) = (
        older.iter().map(|item| item.id).collect(),
        newer.iter().map(|item| item.id).collect(),
    );
    let older_start = older
        .iter()
        .map(|item| item.captured_at)
        .min()
        .expect("an item");
    assert!(
        older_start
            < newer
                .iter()
                .map(|item| item.captured_at)
                .min()
                .expect("an item")
    );
    let unnamed = format::short_date(older_start.civil());
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let beach = library.events.create(Some("Beach"), newer_ids.clone());
    library.events.create(None, older_ids.clone());
    library
        .tags
        .create("Cars", None, &newer_ids[..1])
        .expect("Cars");
    let (window, root) = small_window(Rc::clone(&library));
    assert_eq!(sidebar_count(&root, "Events"), "2");

    // The newest first; an unnamed event shows its date.
    choose_in_sidebar(&root, "Events");
    assert_eq!(header_title(&root), "Events");
    assert_eq!(titles(&root), ["Beach".to_owned(), unnamed.clone()]);

    // A card opens its photos.
    open_card(&root, "Beach");
    assert_eq!(header_title(&root), "Beach");
    let view = shown_timeline(&root);
    let shown = ids_of(&view);
    assert_eq!(shown.len(), newer_ids.len());
    assert!(shown.iter().all(|id| newer_ids.contains(id)));

    // One picture of it becomes its cover, from its menu only.
    assert!(menu_on(&root, &view, 1).contains(&"Set as event cover".to_owned()));
    WidgetExt::activate_action(&window, "selection.set-event-cover", None).expect("cover");
    run_for(Duration::from_millis(100));
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::SetEventKey {
            event: beach,
            item: Some(shown[1])
        })
    );
    assert!(label_shown(&root, "Set the cover of “Beach”."));
    let listed = library
        .events
        .events(&library.current.borrow(), &library.trash);
    assert_eq!(listed[0].cover, shown[1]);
    assert!(header_button(&root, "Set as event cover").is_none());

    // Renamed from its page; undone, the old name comes back.
    header_button(&root, "Rename…")
        .expect("Rename")
        .emit_clicked();
    run_for(Duration::from_millis(50));
    super::answer_popover(&root, "Holiday");
    assert_eq!(
        library.changes.borrow().last(),
        Some(&LibraryChange::RenameEvent {
            event: beach,
            name: Some("Holiday".to_owned())
        })
    );
    assert_eq!(header_title(&root), "Holiday");
    // A tag's page, straight from the event's, renames too, and the
    // event's again.
    choose_in_sidebar(&root, "Cars");
    assert!(header_button(&root, "Rename…").is_some());
    choose_in_sidebar(&root, "Events");
    open_card(&root, "Holiday");
    assert!(header_button(&root, "Rename…").is_some());
    choose_in_sidebar(&root, "Events");
    assert_eq!(titles(&root), ["Holiday".to_owned(), unnamed.clone()]);
    // The keys go to the page, as after a click on it, not to the search
    // field the focus fell to when the popover closed.
    cards(&root)[0].0.grab_focus();
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(titles(&root), ["Beach".to_owned(), unnamed.clone()]);

    // The unnamed event opens on its photos.
    open_card(&root, &unnamed);
    assert_eq!(header_title(&root), unnamed);
    let shown = ids_of(&shown_timeline(&root));
    assert_eq!(shown.len(), older_ids.len());
    assert!(shown.iter().all(|id| older_ids.contains(id)));

    // Search finds the event's photos by its name.
    search_for(&root, "beach");
    let found = ids_of(&shown_timeline(&root));
    assert_eq!(found.len(), newer_ids.len());
    assert!(found.iter().all(|id| newer_ids.contains(id)));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_cover_is_offered_only_inside_an_event() {
    let items = items_without_favourites(10);
    let library = Rc::new(SmallLibrary::new(items.clone()));
    library
        .events
        .create(Some("Beach"), items.iter().map(|item| item.id).collect());
    let (_window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    click(&view, 0, NONE);
    assert!(!menu_on(&root, &view, 0).contains(&"Set as event cover".to_owned()));
}

#[gtk::test]
fn the_pointer_across_a_cover_skims_the_events_pictures() {
    let mut items = items_without_favourites(10);
    let members: Vec<ItemId> = items[..5].iter().map(|item| item.id).collect();
    items[2].hidden = true;
    // The event's page order, without the hidden item.
    // Oldest at the left: the event page's order, reversed.
    let skimmed: Vec<ItemId> = items[..5]
        .iter()
        .rev()
        .filter(|item| !item.hidden)
        .map(|item| item.id)
        .collect();
    let library = Rc::new(SmallLibrary::new(items));
    library.events.create(Some("Beach"), members.clone());
    // A one-pixel picture of its own for each item.
    for (shade, id) in members.iter().enumerate() {
        let texture = gdk::MemoryTexture::new(
            1,
            1,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(vec![shade as u8; 3]),
            3,
        );
        library
            .thumbnails
            .borrow_mut()
            .insert(*id, texture.upcast());
    }
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Events");
    run_for(Duration::from_millis(100));
    let (button, _) = cards(&root).into_iter().next().expect("the card");
    let cover = descendants::<EventCover>(button.upcast_ref())
        .pop()
        .expect("its cover");
    let picture = descendants::<gtk::Picture>(cover.upcast_ref())
        .pop()
        .expect("its picture");
    let showing = || {
        let paintable = picture.paintable()?;
        library
            .thumbnails
            .borrow()
            .iter()
            .find(|(_, texture)| texture.upcast_ref::<gdk::Paintable>() == &paintable)
            .map(|(id, _)| *id)
    };
    let event_cover = library
        .events
        .events(&library.current.borrow(), &library.trash)[0]
        .cover;
    assert_eq!(showing(), Some(event_cover));

    let motion = cover
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::EventControllerMotion>().ok())
        .expect("the cover's motion controller");
    let width = f64::from(cover.width());
    assert!(width > 0.0);
    let point = |signal: &str, x: f64| {
        motion.emit_by_name::<()>(signal, &[&x, &1.0f64]);
        run_for(Duration::from_millis(20));
        showing()
    };
    // The left edge shows the first, the middle the middle one, the right
    // edge the last.
    assert_eq!(point("enter", 0.0), Some(skimmed[0]));
    assert_eq!(point("motion", width / 2.0), Some(skimmed[2]));
    assert_eq!(point("motion", width - 1.0), Some(skimmed[3]));

    // Across the cover, each shown item comes once, in order; the hidden
    // one never does.
    let mut seen: Vec<ItemId> = Vec::new();
    for step in 0..=40 {
        let shown = point("motion", width * f64::from(step) / 40.0).expect("a picture");
        if seen.last() != Some(&shown) {
            seen.push(shown);
        }
    }
    assert_eq!(seen, skimmed);
    assert!(!seen.contains(&members[2]));

    // Left, the cover comes back.
    motion.emit_by_name::<()>("leave", &[]);
    run_for(Duration::from_millis(20));
    assert_eq!(showing(), Some(event_cover));
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn cards_selected_with_ctrl_and_shift_merge_into_the_earliest_and_come_back_undone() {
    // Six pictures a day apart, newest first, in one year: the three
    // events' cards share a row.
    let mut items = items_without_favourites(6);
    for (index, item) in items.iter_mut().enumerate() {
        item.captured_at = LocalDateTime::from_civil(CivilDateTime {
            year: 2025,
            month: 6,
            day: 20 - index as u32,
            hour: 12,
            minute: 0,
            second: 0,
        });
    }
    let ids = |range: std::ops::Range<usize>| -> Vec<ItemId> {
        items[range].iter().map(|item| item.id).collect()
    };
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let beach = library.events.create(Some("Beach"), ids(0..2));
    let picnic = library.events.create(Some("Picnic"), ids(2..4));
    let early = library.events.create(None, ids(4..6));
    let early_title = format::short_date(items[5].captured_at.civil());
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Events");
    let listed = vec!["Beach".to_owned(), "Picnic".to_owned(), early_title.clone()];
    assert_eq!(titles(&root), listed);
    assert!(header_button(&root, "Merge").is_none());

    // A plain press on a card leaves it to open the event.
    let (button, _) = cards(&root).into_iter().next().expect("a card");
    let press = button
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .find(|press| press.propagation_phase() == gtk::PropagationPhase::Capture)
        .expect("the card's press");
    press.emit_by_name::<()>("pressed", &[&1i32, &1.0f64, &1.0f64]);
    run_for(Duration::from_millis(20));
    assert!(selected_titles(&root).is_empty());

    // Ctrl selects one; one alone cannot merge.
    click_card(&root, beach, CTRL);
    assert_eq!(selected_titles(&root), ["Beach"]);
    assert!(label_shown(&root, "1 selected"));
    assert!(header_button(&root, "Merge").is_none());
    // Shift selects the range from it; Ctrl takes one back out.
    click_card(&root, early, SHIFT);
    assert_eq!(selected_titles(&root), listed);
    assert!(label_shown(&root, "3 selected"));
    click_card(&root, picnic, CTRL);
    assert_eq!(
        selected_titles(&root),
        ["Beach".to_owned(), early_title.clone()]
    );

    // Merged into the earliest, which takes the earliest name.
    header_button(&root, "Merge").expect("Merge").emit_clicked();
    run_for(Duration::from_millis(100));
    assert_eq!(titles(&root), ["Picnic", "Beach"]);
    assert!(selected_titles(&root).is_empty());
    assert!(label_shown(&root, "Merged 2 events."));
    let merged = library
        .events
        .items(early, &library.current.borrow(), &library.trash);
    assert_eq!(merged.len(), 4);
    assert_eq!(sidebar_count(&root, "Events"), "2");

    // Undone, each event is as it was.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(titles(&root), listed);
    let beach_items = library
        .events
        .items(beach, &library.current.borrow(), &library.trash);
    assert_eq!(beach_items, ids(0..2));

    // Esc clears a selection.
    click_card(&root, picnic, CTRL);
    assert_eq!(selected_titles(&root), ["Picnic"]);
    assert!(press_shortcut(&window, "Escape"));
    run_for(Duration::from_millis(20));
    assert!(selected_titles(&root).is_empty());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn selected_pictures_move_to_a_new_event_and_back_undone() {
    let items = items_without_favourites(20);
    let members: Vec<ItemId> = items[..6].iter().map(|item| item.id).collect();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    let trip = library.events.create(Some("Trip"), members.clone());
    let (window, root) = small_window(Rc::clone(&library));
    choose_in_sidebar(&root, "Events");
    open_card(&root, "Trip");
    let view = shown_timeline(&root);
    assert_eq!(ids_of(&view).len(), 6);

    // Every picture selected: nothing would stay, so it is not offered.
    click(&view, 0, NONE);
    click(&view, 5, SHIFT);
    assert!(!menu_on(&root, &view, 0).contains(&"Move to new event".to_owned()));
    click(&view, 1, NONE);
    click(&view, 2, CTRL);
    let moving: Vec<ItemId> = ids_of(&view)[1..3].to_vec();
    assert!(menu_on(&root, &view, 1).contains(&"Move to new event".to_owned()));
    // The menu offers it, not the header.
    assert!(header_button(&root, "Move to new event").is_none());
    WidgetExt::activate_action(&window, "selection.move-to-new-event", None).expect("move");
    run_for(Duration::from_millis(100));

    // The rest stays on the page; the moved ones are an event of their own.
    let shown = ids_of(&shown_timeline(&root));
    assert_eq!(shown.len(), 4);
    assert!(moving.iter().all(|id| !shown.contains(id)));
    let events = library
        .events
        .events(&library.current.borrow(), &library.trash);
    assert_eq!(events.len(), 2);
    let new = events
        .iter()
        .find(|event| event.id != trip)
        .expect("the new event");
    assert_eq!(new.name, None);
    let mut moved = library
        .events
        .items(new.id, &library.current.borrow(), &library.trash);
    moved.sort();
    let mut expected = moving.clone();
    expected.sort();
    assert_eq!(moved, expected);
    assert_eq!(sidebar_count(&root, "Events"), "2");

    // Undone, they come back.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert_eq!(ids_of(&shown_timeline(&root)).len(), 6);
    assert_eq!(
        library
            .events
            .events(&library.current.borrow(), &library.trash)
            .len(),
        1
    );
    window.close();
    run_for(Duration::from_millis(50));
}
