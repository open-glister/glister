// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Show pictures nearby": a located picture's menu offers it, and it opens
//! a page of the pictures taken within the header's distance of it, the
//! picture among them and the hidden ones left out, named after its place;
//! the distance slider sits with the view's controls and changes the set;
//! Esc goes back.

use std::{rc::Rc, time::Duration};

use gtk::{gdk, prelude::*};

use super::{
    SmallLibrary, assert_at_the_right, controller, descendants, generate_items, header_title,
    ids_of, label_shown, menu_entries, place, press_escape, run_for, shown_timeline, small_window,
    tile_centre, view_controls,
};
use crate::source::{ItemId, Position};

/// Kilometres per degree of latitude.
const KM_PER_DEGREE: f64 = 111.195;

/// The header's distance slider and its box, while shown.
fn distance_slider(root: &gtk::Widget) -> Option<(gtk::Scale, gtk::Widget)> {
    descendants::<gtk::Scale>(root)
        .into_iter()
        .find_map(|scale| {
            let slider = scale.parent()?;
            (slider.is_drawable()
                && slider.tooltip_text().as_deref() == Some("Distance from the picture"))
            .then_some((scale, slider))
        })
}

#[gtk::test]
fn a_located_pictures_menu_shows_the_pictures_taken_near_it() {
    let mut items = generate_items(8, 7);
    // Lyon, then 0.5, 2 and 8 km north of it, and 0.3 km for a hidden
    // one; the others have no position.
    let lyon = place::town(place::TOWNS[0]).position;
    let north = |km: f64| Position {
        latitude: lyon.latitude + km / KM_PER_DEGREE,
        longitude: lyon.longitude,
    };
    let placed = [
        (1, lyon),
        (3, north(0.5)),
        (4, north(2.0)),
        (6, north(8.0)),
        (5, north(0.3)),
    ];
    items[5].hidden = true;
    for (index, _) in placed {
        items[index].located = true;
    }
    let id = |index: usize| items[index].id;
    let library = SmallLibrary::new(items.clone());
    library
        .positions
        .borrow_mut()
        .extend(placed.map(|(index, position)| (id(index), position)));
    let library = Rc::new(library);
    let (window, root) = small_window(Rc::clone(&library));
    let photos = shown_timeline(&root);
    let index_of = |item: ItemId| {
        photos
            .items()
            .iter()
            .position(|shown| shown.id == item)
            .expect("shown")
    };
    let secondary = controller::<gtk::GestureClick>(&photos, |gesture| {
        gesture.button() == gdk::BUTTON_SECONDARY
    });
    let menu_on = |item: ItemId| {
        let (x, y) = tile_centre(&photos, index_of(item));
        secondary.emit_by_name::<()>("pressed", &[&1i32, &f64::from(x), &f64::from(y)]);
        run_for(Duration::from_millis(100));
        menu_entries(&root)
    };
    let offered = "Show pictures nearby".to_owned();
    assert!(!menu_on(id(0)).contains(&offered), "no position");
    // The menu leaves its picture selected alone.
    assert!(menu_on(id(1)).contains(&offered));
    WidgetExt::activate_action(&window, "selection.show-nearby", None).expect("nearby");
    run_for(Duration::from_millis(100));
    assert_eq!(header_title(&root), "Near Lyon");
    let page = shown_timeline(&root);
    assert_ne!(page, photos);
    assert_eq!(ids_of(&page), [id(1), id(3)]);

    // The distance: with the view's controls, before the thumbnails'.
    let (scale, slider) = distance_slider(&root).expect("the distance");
    assert_at_the_right(&root, &slider, "the distance");
    assert_eq!(view_controls(&root).first_child().as_ref(), Some(&slider));
    assert!(label_shown(&root, "1 km"));
    for (step, label, shown) in [
        (4.0, "2.5 km", vec![id(1), id(3), id(4)]),
        (6.0, "10 km", vec![id(1), id(3), id(4), id(6)]),
        (0.0, "100 m", vec![id(1)]),
    ] {
        scale.set_value(step);
        run_for(Duration::from_millis(50));
        assert!(label_shown(&root, label), "{label}");
        assert_eq!(ids_of(&page), shown, "{label}");
    }

    // Esc goes back to Photos, where the slider does not show.
    press_escape(&window);
    assert_eq!(header_title(&root), "Photos");
    assert_eq!(shown_timeline(&root), photos);
    assert!(distance_slider(&root).is_none());
    window.close();
    run_for(Duration::from_millis(50));
}
