// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window over a small library, in a real GTK main loop. Run
//! under `xvfb-run` with `GDK_BACKEND=x11` so no window reaches the
//! desktop. This is the crate's only GTK test: GTK belongs to the one
//! thread that initialises it.

use std::{cell::Cell, rc::Rc, time::Duration};

use gtk::{gdk, glib, prelude::*};

use crate::{
    demo::{details_for, generate_items},
    layout::TileStyle,
    source::{ItemDetails, ItemId, LibrarySource, LocalFuture, TimelineItem},
    tile::Tile,
    timeline_view::TimelineView,
};

/// A library whose timeline arrives at once and never changes.
struct SmallLibrary {
    items: Vec<TimelineItem>,
    delivered: Cell<bool>,
}

impl SmallLibrary {
    fn new(items: Vec<TimelineItem>) -> Self {
        Self {
            items,
            delivered: Cell::new(false),
        }
    }
}

impl LibrarySource for SmallLibrary {
    fn timeline(&self) -> LocalFuture<Vec<TimelineItem>> {
        if self.delivered.replace(true) {
            Box::pin(std::future::pending())
        } else {
            Box::pin(std::future::ready(self.items.clone()))
        }
    }

    fn details(&self, id: ItemId) -> LocalFuture<Option<ItemDetails>> {
        let details = self
            .items
            .iter()
            .find(|item| item.id == id)
            .map(details_for);
        Box::pin(std::future::ready(details))
    }

    fn thumbnail(&self, _id: ItemId, _edge: u32) -> LocalFuture<Option<gdk::Texture>> {
        Box::pin(std::future::ready(None))
    }
}

/// Run the main loop for `duration`.
fn run_for(duration: Duration) {
    let context = glib::MainContext::default();
    let deadline = std::time::Instant::now() + duration;
    while std::time::Instant::now() < deadline {
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn descendants<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut found = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(widget) = stack.pop() {
        if let Ok(widget) = widget.clone().downcast::<T>() {
            found.push(widget);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push(current);
        }
    }
    found
}

#[test]
fn the_window_shows_a_recycled_window_of_tiles_in_every_style() {
    if gtk::init().is_err() {
        eprintln!("no display: skipping the GTK test");
        return;
    }
    crate::style::install();
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the test application");
    let items = generate_items(5000, 7);
    let window = crate::main_window::build(&app, Rc::new(SmallLibrary::new(items)), None);
    window.set_default_size(1000, 700);
    window.present();
    run_for(Duration::from_millis(300));

    let root = window.clone().upcast::<gtk::Widget>();
    let view = descendants::<TimelineView>(&root)
        .pop()
        .expect("the window holds a timeline");
    for style in [TileStyle::Square, TileStyle::Whole, TileStyle::Mosaic] {
        view.set_style(style);
        run_for(Duration::from_millis(100));
        let shown = descendants::<Tile>(&root)
            .into_iter()
            .filter(|tile| tile.is_child_visible())
            .count();
        // Only the rows in view, plus a margin, have tiles: a fraction of
        // the 5,000 items.
        assert!(shown > 10 && shown < 600, "{style:?}: {shown} tiles shown");
    }

    // Scrolling far recycles the tiles rather than making more.
    let made = descendants::<Tile>(&root).len();
    let adjustment = view.vadjustment().expect("the view scrolls");
    for step in 1..=10 {
        adjustment.set_value(adjustment.upper() * f64::from(step) / 10.0);
        run_for(Duration::from_millis(30));
    }
    assert!(descendants::<Tile>(&root).len() <= made * 2);
    window.close();
    run_for(Duration::from_millis(50));
}
