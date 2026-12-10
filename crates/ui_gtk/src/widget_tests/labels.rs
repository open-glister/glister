// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tags and places over the grid's thumbnails: none unless the header's
//! two options ask for them, which the library remembers; read for the
//! tiles in view all at once, and again when a tag changes; none on
//! thumbnails too small for them.

use std::{collections::HashSet, rc::Rc, time::Duration};

use gtk::prelude::*;

use super::{
    NONE, SmallLibrary, answer_popover, button_labelled, click, descendants, details_for,
    generate_items, photos, press_shortcut, run_for, shown_timeline, small_window,
};
use crate::{
    source::{GridLabels, ItemId, TimelineItem},
    tile::Tile,
    timeline_view::TimelineView,
};

const SHOW_TAGS: &str = "win.show-tags";
const SHOW_PLACES: &str = "win.show-places";

/// The place and the tags each tile in view shows over its picture.
fn labels_shown(view: &TimelineView) -> Vec<(ItemId, Option<String>, Option<String>)> {
    let mut shown: Vec<_> = descendants::<Tile>(view.upcast_ref())
        .into_iter()
        .filter(|tile| tile.is_child_visible())
        .filter_map(|tile| {
            let (place, tags) = tile.labels();
            Some((tile.id()?, place, tags))
        })
        .collect();
    shown.sort_unstable();
    shown
}

/// The place the test library names for `item`, as a tile shows it.
fn place_of(item: &TimelineItem) -> Option<String> {
    let name = details_for(item).place_name?;
    name.split(',').next().map(str::to_owned)
}

fn toggle(root: &gtk::Widget, option: &str) {
    root.activate_action(option, None).expect("the option");
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn tags_and_places_show_over_the_pictures_once_asked_for_read_a_screenful_at_once() {
    let items = generate_items(400, 7);
    let tagged: Vec<ItemId> = items.iter().step_by(3).map(|item| item.id).collect();
    let library = Rc::new(SmallLibrary::new(items.clone()));
    library.tags.create("sea", None, &tagged).expect("a tag");
    library
        .tags
        .create("Boats", None, &tagged[..2])
        .expect("a tag");
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let item = |id: ItemId| items.iter().find(|item| item.id == id).expect("the item");
    // Squares: every picture is wide enough for its labels.
    button_labelled(&root, "Square")
        .expect("Square")
        .emit_clicked();
    run_for(Duration::from_millis(50));

    // Off by default: nothing over the pictures, and nothing read.
    assert!(
        labels_shown(&view)
            .iter()
            .all(|(_, place, tags)| place.is_none() && tags.is_none())
    );
    assert!(library.labels_asked.borrow().is_empty());

    // Places: the tiles in view are read in one read, and show theirs.
    toggle(&root, SHOW_PLACES);
    let shown = labels_shown(&view);
    assert!(shown.len() > 10, "{} tiles", shown.len());
    {
        let asked = library.labels_asked.borrow();
        assert_eq!(asked.len(), 1, "one read for the screenful");
        let mut ids = asked[0].clone();
        ids.sort_unstable();
        let in_view: Vec<ItemId> = shown.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids, in_view);
    }
    for (id, place, tags) in &shown {
        assert_eq!(place, &place_of(item(*id)), "{id:?}");
        assert_eq!(tags, &None, "tags are not asked for");
    }
    assert!(shown.iter().any(|(_, place, _)| place.is_some()));
    assert_eq!(
        library.grid_labels.get(),
        GridLabels {
            tags: false,
            places: true
        }
    );

    // Tags too: what was read holds them already.
    toggle(&root, SHOW_TAGS);
    assert_eq!(library.labels_asked.borrow().len(), 1);
    let shown = labels_shown(&view);
    for (id, place, tags) in &shown {
        assert_eq!(place, &place_of(item(*id)), "{id:?}");
        let expected = match tagged.iter().position(|tagged| tagged == id) {
            Some(0 | 1) => Some("Boats, sea".to_owned()),
            Some(_) => Some("sea".to_owned()),
            None => None,
        };
        assert_eq!(tags, &expected, "{id:?}");
    }
    assert!(shown.iter().any(|(_, _, tags)| tags.is_some()));

    // Scrolling reads the tiles that come into view, never one by one
    // and never one twice while it stays in view.
    let adjustment = view.vadjustment().expect("the view scrolls");
    adjustment.set_value(adjustment.upper() / 2.0);
    run_for(Duration::from_millis(80));
    let shown = labels_shown(&view);
    {
        let asked = library.labels_asked.borrow();
        assert!(
            asked.len() >= 2 && asked.len() <= 3,
            "{} reads",
            asked.len()
        );
        let later: Vec<ItemId> = asked[1..].iter().flatten().copied().collect();
        let distinct: HashSet<ItemId> = later.iter().copied().collect();
        assert_eq!(distinct.len(), later.len(), "an item read twice");
        assert!(shown.iter().all(|(id, _, _)| distinct.contains(id)));
    }
    for (id, place, _) in &shown {
        assert_eq!(place, &place_of(item(*id)), "{id:?}");
    }

    // Both off: the pictures alone again.
    toggle(&root, SHOW_TAGS);
    toggle(&root, SHOW_PLACES);
    assert!(
        labels_shown(&view)
            .iter()
            .all(|(_, place, tags)| place.is_none() && tags.is_none())
    );
    assert_eq!(library.grid_labels.get(), GridLabels::default());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_options_open_as_last_chosen_and_the_tags_follow_a_new_tag() {
    let library = Rc::new(SmallLibrary::new(generate_items(20, 7)));
    library.grid_labels.set(GridLabels {
        tags: true,
        places: false,
    });
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let active = |option: &str| {
        window
            .lookup_action(option.trim_start_matches("win."))
            .and_then(|action| action.state())
            .and_then(|state| state.get::<bool>())
            .expect("the option")
    };
    assert!(active(SHOW_TAGS) && !active(SHOW_PLACES));
    assert!(
        labels_shown(&view)
            .iter()
            .all(|(_, place, tags)| place.is_none() && tags.is_none()),
        "no tag yet, and places are off"
    );

    // A picture tagged shows its tag at once.
    let photo = photos(&view)[0] as usize;
    let id = view.items()[photo].id;
    click(&view, photo, NONE);
    assert!(press_shortcut(&window, "<Control>t"));
    answer_popover(&root, "Trip");
    run_for(Duration::from_millis(100));
    let tagged: Vec<_> = labels_shown(&view)
        .into_iter()
        .filter(|(_, _, tags)| tags.is_some())
        .collect();
    assert_eq!(tagged, [(id, None, Some("Trip".to_owned()))]);

    // Undone, it goes.
    assert!(press_shortcut(&window, "<Control>z"));
    run_for(Duration::from_millis(100));
    assert!(
        labels_shown(&view)
            .iter()
            .all(|(_, _, tags)| tags.is_none())
    );
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn the_smallest_thumbnails_show_no_label() {
    let library = Rc::new(SmallLibrary::new(generate_items(60, 7)));
    library.grid_labels.set(GridLabels {
        tags: false,
        places: true,
    });
    let (window, root) = small_window(Rc::clone(&library));
    let view = shown_timeline(&root);
    let places = |view: &TimelineView| {
        labels_shown(view)
            .into_iter()
            .filter(|(_, place, _)| place.is_some())
            .count()
    };
    assert!(places(&view) > 0);

    button_labelled(&root, "Square")
        .expect("Square")
        .emit_clicked();
    let size = descendants::<gtk::Scale>(&root)
        .into_iter()
        .find(|scale| scale.is_drawable())
        .expect("the size slider");
    size.set_value(crate::header::TILE_SIZE_MIN);
    run_for(Duration::from_millis(100));
    assert!(
        descendants::<Tile>(view.upcast_ref())
            .iter()
            .filter(|tile| tile.is_child_visible())
            .all(|tile| (tile.width() as f32) < crate::tile::LABELS_MIN_WIDTH),
        "the smallest squares are narrower than a label needs"
    );
    assert_eq!(places(&view), 0);

    // One step larger, they show.
    size.set_value(crate::header::TILE_SIZE_MIN + crate::header::TILE_SIZE_STEP);
    run_for(Duration::from_millis(100));
    assert!(places(&view) > 0);
    window.close();
    run_for(Duration::from_millis(50));
}
