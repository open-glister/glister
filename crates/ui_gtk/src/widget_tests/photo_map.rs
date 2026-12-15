// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Map, in the sidebar after Events: a marker for the pictures taken close
//! together, the hidden ones left out, grouped anew at each zoom but not by
//! a pan; a click on a marker zooms in on its pictures, or opens those no
//! closer zoom separates as a page named after their town, which back
//! leaves for the map as it was; the arrows pan; without any picture with
//! a place, it says so.

use std::{collections::HashMap, rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use super::{
    NONE, SmallLibrary, choose_in_sidebar, descendants, generate_items, header_title, ids_of,
    label_shown, place, press_escape, run_for, shown_timeline, small_window, test_application,
};
use crate::{
    format,
    map_view::MapView,
    photo_map::Markers,
    source::{ItemId, MediaKind, Position, TimelineItem},
};

/// A position a few metres from `centre`, `step` times: no zoom of the map
/// tells such positions apart.
fn beside(centre: Position, step: usize) -> Position {
    Position {
        latitude: centre.latitude + 0.000_02 * step as f64,
        longitude: centre.longitude - 0.000_02 * step as f64,
    }
}

/// The map shown, and its markers.
fn shown_map(root: &gtk::Widget) -> (MapView, Markers) {
    let map = descendants::<MapView>(root)
        .into_iter()
        .find(|map| map.is_drawable())
        .expect("the map");
    let markers = descendants::<Markers>(map.upcast_ref())
        .pop()
        .expect("its markers");
    (map, markers)
}

/// How many pictures each marker in view holds, fewest first.
fn counts(markers: &Markers) -> Vec<usize> {
    let mut counts: Vec<usize> = markers.shown().iter().map(|(_, count)| *count).collect();
    counts.sort_unstable();
    counts
}

/// Where the marker holding `count` pictures is.
fn marker_of(markers: &Markers, count: usize) -> (f64, f64) {
    markers
        .shown()
        .into_iter()
        .find(|(_, held)| *held == count)
        .map(|(at, _)| at)
        .expect("the marker")
}

/// Presses and releases at `at` on the map, without moving: a click.
fn click_map(map: &MapView, at: (f64, f64)) {
    let drag = map
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::GestureDrag>().ok())
        .expect("the map's drag");
    drag.emit_by_name::<()>("drag-begin", &[&at.0, &at.1]);
    drag.emit_by_name::<()>("drag-end", &[&0.0_f64, &0.0_f64]);
    // Long enough for a zoom that eases in.
    run_for(Duration::from_millis(800));
}

/// Twelve items: four taken in Lyon and a fifth there, hidden; three in
/// Paris, one in Paris, Texas, and one in the South Atlantic, far from any
/// town; the first without a place. The library knows the towns.
fn located_library() -> (Rc<SmallLibrary>, Vec<TimelineItem>) {
    let mut items = generate_items(12, 7);
    let [lyon, paris, texas] = place::TOWNS.map(|town| place::town(town).position);
    let atlantic = Position {
        latitude: -30.0,
        longitude: -20.0,
    };
    let placed: [(usize, Position); 10] = [
        (1, beside(lyon, 0)),
        (2, beside(lyon, 1)),
        (3, beside(lyon, 2)),
        (4, beside(lyon, 3)),
        (5, beside(lyon, 4)),
        (6, beside(paris, 0)),
        (7, beside(paris, 1)),
        (8, beside(paris, 2)),
        (9, texas),
        (10, atlantic),
    ];
    items[5].hidden = true;
    for (index, _) in placed {
        items[index].located = true;
    }
    let library = SmallLibrary::new(items.clone());
    library
        .positions
        .borrow_mut()
        .extend(placed.map(|(index, position)| (items[index].id, position)));
    library.atlas.replace(place::atlas());
    (Rc::new(library), items)
}

#[gtk::test]
fn close_pictures_share_a_marker_that_a_closer_zoom_splits_and_a_pan_never_moves() {
    let (library, _) = located_library();
    let (window, root) = small_window(library);
    choose_in_sidebar(&root, "Map");
    assert_eq!(header_title(&root), "Map");
    let (map, markers) = shown_map(&root);

    // The whole world: Lyon and Paris share one marker, without the
    // hidden picture.
    map.show_world();
    run_for(Duration::from_millis(50));
    assert_eq!(counts(&markers), [1, 1, 7]);

    // Closer, each town has its own.
    let [lyon, paris, _] = place::TOWNS.map(|town| place::town(town).position);
    map.show_places(&[lyon, paris]);
    run_for(Duration::from_millis(50));
    assert_eq!(counts(&markers), [3, 4]);

    // A pan moves every marker by as much, and groups nothing anew.
    let before = markers.shown();
    map.pan_by(37.0, -23.0);
    run_for(Duration::from_millis(50));
    let after = markers.shown();
    assert_eq!(after.len(), before.len());
    for (((x, y), count), ((moved_x, moved_y), moved_count)) in before.into_iter().zip(after) {
        assert_eq!(count, moved_count);
        assert!((moved_x - x - 37.0).abs() < 1e-6 && (moved_y - y + 23.0).abs() < 1e-6);
    }

    // The arrows pan the map; no marker drops.
    let (x, _) = marker_of(&markers, 4);
    assert!(place::press_key(&map, gdk::Key::Right, NONE));
    let (moved, _) = marker_of(&markers, 4);
    assert!((x - moved - 64.0).abs() < 1e-6, "{x} → {moved}");
    assert!(map.marker().is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn a_click_on_a_marker_zooms_in_until_its_pictures_part() {
    let (library, _) = located_library();
    let (window, root) = small_window(library);
    choose_in_sidebar(&root, "Map");
    let (map, markers) = shown_map(&root);
    map.show_world();
    run_for(Duration::from_millis(50));
    let zoom = map.zoom();

    // A click beside the markers does nothing.
    click_map(&map, (5.0, 5.0));
    assert_eq!(map.zoom(), zoom);
    assert_eq!(header_title(&root), "Map");

    click_map(&map, marker_of(&markers, 7));
    assert!(map.zoom() > zoom);
    assert_eq!(counts(&markers), [3, 4]);
    assert_eq!(header_title(&root), "Map");
    assert!(map.marker().is_none());
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn pictures_no_zoom_parts_open_as_a_page_which_back_leaves_for_the_map_as_it_was() {
    let (library, items) = located_library();
    let id = |index: usize| items[index].id;
    let (window, root) = small_window(library);
    choose_in_sidebar(&root, "Map");
    let (map, markers) = shown_map(&root);
    let [lyon, paris, _] = place::TOWNS.map(|town| place::town(town).position);
    map.show_places(&[lyon, paris]);
    run_for(Duration::from_millis(50));
    let (zoom, shown) = (map.zoom(), markers.shown());

    click_map(&map, marker_of(&markers, 4));
    assert_eq!(header_title(&root), "Near Lyon");
    let sorted = |mut ids: Vec<ItemId>| {
        ids.sort_unstable();
        ids
    };
    assert_eq!(
        sorted(ids_of(&shown_timeline(&root))),
        sorted(vec![id(1), id(2), id(3), id(4)])
    );

    press_escape(&window);
    assert_eq!(header_title(&root), "Map");
    let (map, markers) = shown_map(&root);
    assert_eq!(map.zoom(), zoom);
    assert_eq!(markers.shown(), shown);

    // A picture far from any town: the page counts it.
    map.show_world();
    run_for(Duration::from_millis(50));
    let atlantic = map
        .view()
        .to_pixels(glister_places::map::project(-30.0, -20.0));
    click_map(&map, atlantic);
    let (photos, videos) = match items[10].kind {
        MediaKind::Video { .. } => (0, 1),
        MediaKind::Photo => (1, 0),
    };
    assert_eq!(
        header_title(&root),
        format::photos_and_videos(photos, videos)
    );
    assert_eq!(ids_of(&shown_timeline(&root)), [id(10)]);
    press_escape(&window);
    assert_eq!(header_title(&root), "Map");
    window.close();
    run_for(Duration::from_millis(50));
}

#[gtk::test]
fn without_a_picture_with_a_place_the_map_shows_the_world_and_says_so() {
    let library = Rc::new(SmallLibrary::new(generate_items(12, 7)));
    let (window, root) = small_window(library);
    choose_in_sidebar(&root, "Map");
    let (map, markers) = shown_map(&root);
    assert!(markers.shown().is_empty());
    assert!(label_shown(&root, "No photo or video has a place yet."));
    let world = map.zoom();
    map.show_world();
    assert_eq!(map.zoom(), world);
    window.close();
    run_for(Duration::from_millis(50));
}

/// Numbers from 0 to 1 that look random, the same every run.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Up to `reach` either side of 0, more often near it.
    fn spread(&mut self, reach: f64) -> f64 {
        (self.next() + self.next() + self.next() - 1.5) / 1.5 * reach
    }
}

/// A synthetic library of 50,000 pictures with places: thirty-six towns
/// of 600 to 2,200 pictures each, a few kilometres across, and the rest
/// scattered over the world. Where the towns are has no meaning. The
/// library, and the town with the most pictures.
fn crowded_library() -> (Rc<SmallLibrary>, Position) {
    const COUNT: usize = 50_000;
    let mut random = Xorshift(0x2545_f491_4f6c_dd1d);
    let towns: Vec<(Position, usize)> = (0..36)
        .map(|town| {
            let (latitude, longitude) = if town < 24 {
                (36.0 + 22.0 * random.next(), -9.0 + 35.0 * random.next())
            } else {
                (
                    -40.0 + 100.0 * random.next(),
                    -170.0 + 340.0 * random.next(),
                )
            };
            let size = 600 + (1_600.0 * random.next()) as usize;
            let centre = Position {
                latitude,
                longitude,
            };
            (centre, size)
        })
        .collect();
    let mut items = generate_items(COUNT, 11);
    let mut ids = items.iter_mut().map(|item| {
        item.located = true;
        item.id
    });
    let mut positions: HashMap<ItemId, Position> = HashMap::with_capacity(COUNT);
    for &(centre, size) in &towns {
        for id in ids.by_ref().take(size) {
            let position = Position {
                latitude: centre.latitude + random.spread(0.02),
                longitude: centre.longitude + random.spread(0.03),
            };
            positions.insert(id, position);
        }
    }
    for id in ids {
        let position = Position {
            latitude: -50.0 + 115.0 * random.next(),
            longitude: -180.0 + 360.0 * random.next(),
        };
        positions.insert(id, position);
    }
    let library = SmallLibrary::new(items);
    library.positions.replace(positions);
    library.atlas.replace(place::installed_atlas());
    let busiest = towns
        .iter()
        .max_by_key(|(_, size)| *size)
        .map(|(centre, _)| *centre)
        .expect("towns");
    (Rc::new(library), busiest)
}

/// A window of the default size on `library`, its frames timed.
fn timed_window(library: Rc<SmallLibrary>) -> (gtk::ApplicationWindow, gtk::Widget) {
    crate::style::install();
    let window = crate::main_window::build(&test_application(), library, None, None, None);
    window.set_default_size(1400, 900);
    crate::frame_profile::install(&window);
    window.present();
    run_for(Duration::from_millis(400));
    let root = window.clone().upcast::<gtk::Widget>();
    (window, root)
}

/// The Map page's first paint, three times, then frame times while the
/// map of 50,000 located pictures pans at 1,250 px/s, back and forth, at
/// the widest zoom, a country's and a town's: the `--profile` lines. Run
/// alone, on an idle machine: `tools/isolated cargo test --release -p
/// glister-ui-gtk -- --ignored --nocapture panning_the_map_of_photos`.
#[gtk::test]
#[ignore = "a measurement; needs `cargo xtask fetch-places` and `fetch-map`"]
fn panning_the_map_of_photos_frame_times() {
    const SPEED: f64 = 1250.0;
    glister_profiler::enable();
    let (library, busiest) = crowded_library();
    let (window, root) = timed_window(library);
    // Between two, the empty Trash, long enough for the window to go
    // idle: a pause shorter than a run's would count as a frame.
    for _ in 0..3 {
        choose_in_sidebar(&root, "Map");
        run_for(Duration::from_millis(600));
        choose_in_sidebar(&root, "Trash");
        run_for(Duration::from_millis(600));
    }
    choose_in_sidebar(&root, "Map");
    run_for(Duration::from_millis(600));
    let (map, markers) = shown_map(&root);
    for metres_per_pixel in [1e9, 2_200.0, 120.0] {
        // From the busiest town: a pan may have taken it out of view.
        map.show_place(busiest);
        let zoom = glister_places::map::zoom_for(metres_per_pixel, busiest.latitude);
        map.zoom_by(zoom - map.zoom());
        run_for(Duration::from_millis(600));
        eprintln!(
            "{:.0} m a pixel, {} markers in view:",
            map.metres_per_pixel(),
            markers.shown().len()
        );
        let last = std::cell::Cell::new(None::<i64>);
        let panning = map.add_tick_callback(move |map, clock| {
            let now = clock.frame_time();
            if let Some(last) = last.replace(Some(now)) {
                // East for a second, then west.
                let east = (now / 1_000_000) % 2 == 0;
                let step = SPEED * (now - last) as f64 / 1e6;
                map.pan_by(if east { -step } else { step }, 0.0);
            }
            glib::ControlFlow::Continue
        });
        run_for(Duration::from_secs(4));
        panning.remove();
    }
    window.close();
    run_for(Duration::from_millis(50));
}

/// The window, as drawn, into `name`-light.png and `name`-dark.png.
fn capture(window: &gtk::ApplicationWindow, name: &str, dark: bool) {
    let folder = std::path::Path::new("/dev/shm/glister-photo-map-shots");
    std::fs::create_dir_all(folder).expect("the folder");
    let child = window.child().expect("the window's content");
    let paintable = gtk::WidgetPaintable::new(Some(&child));
    let (width, height) = (child.width(), child.height());
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot.to_node().expect("a drawing");
    let renderer = window.renderer().expect("a renderer");
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(
            0.0,
            0.0,
            width as f32,
            height as f32,
        )),
    );
    let theme = if dark { "dark" } else { "light" };
    texture
        .save_to_png(folder.join(format!("{name}-{theme}.png")))
        .expect("saved");
}

/// Screenshots of the map of the synthetic library, light and dark, into
/// `/dev/shm/glister-photo-map-shots`: every picture, then a country, then
/// a town.
#[gtk::test]
#[ignore = "screenshots; needs `cargo xtask fetch-places` and `fetch-map`"]
fn the_map_of_photos_screenshots() {
    let settings = gtk::Settings::default().expect("settings");
    for dark in [false, true] {
        settings.set_gtk_application_prefer_dark_theme(dark);
        // A library serves one window.
        let (library, busiest) = crowded_library();
        let (window, root) = timed_window(library);
        choose_in_sidebar(&root, "Map");
        run_for(Duration::from_millis(800));
        capture(&window, "everything", dark);
        let (map, _) = shown_map(&root);
        for (name, metres_per_pixel) in [("country", 2_200.0), ("town", 120.0)] {
            map.show_place(busiest);
            let zoom = glister_places::map::zoom_for(metres_per_pixel, busiest.latitude);
            map.zoom_by(zoom - map.zoom());
            run_for(Duration::from_millis(800));
            capture(&window, name, dark);
        }
        window.close();
        run_for(Duration::from_millis(100));
    }
    settings.set_gtk_application_prefer_dark_theme(false);
}
