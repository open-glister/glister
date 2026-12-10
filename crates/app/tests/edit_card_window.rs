// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Edit card over a real library (#146): opened on a photo, it follows
//! the viewer to the next one, and ✦ Auto there edits the photo shown, not
//! the one the card was opened on. Each photo's edits are read from its
//! sidecar, as the library writes them.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use glister_app::source::StoreSource;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_ui_gtk::source::LibrarySource;
use gtk::{glib, prelude::*};

fn run_until(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn run_for(time: Duration) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + time;
    while Instant::now() < deadline {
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

/// The shown button labelled `label`, its text in a child label or its own.
fn labelled_button(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root)
        .into_iter()
        .filter(|button| button.is_drawable())
        .find(|button| {
            button.label().as_deref() == Some(label)
                || descendants::<gtk::Label>(button.upcast_ref())
                    .iter()
                    .any(|shown| shown.label() == label)
        })
}

/// Moves the pointer over the viewer, which shows its header.
fn wake(root: &gtk::Widget) {
    for viewer in descendants::<gtk::Widget>(root)
        .into_iter()
        .filter(|widget| widget.has_css_class("viewer"))
    {
        let controllers = viewer.observe_controllers();
        for index in 0..controllers.n_items() {
            if let Some(motion) = controllers
                .item(index)
                .and_downcast::<gtk::EventControllerMotion>()
            {
                motion.emit_by_name::<()>("motion", &[&100.0f64, &100.0f64]);
                motion.emit_by_name::<()>("motion", &[&120.0f64, &110.0f64]);
            }
        }
    }
    run_for(Duration::from_millis(100));
}

/// Runs the viewer's own shortcut for `trigger`, as its key does.
fn press(root: &gtk::Widget, trigger: &str) {
    let (widget, action) = descendants::<gtk::Widget>(root)
        .into_iter()
        .find_map(|widget| {
            widget
                .observe_controllers()
                .iter::<glib::Object>()
                .flatten()
                .filter_map(|controller| controller.downcast::<gtk::ShortcutController>().ok())
                .flat_map(|controller| {
                    (0..controller.n_items())
                        .filter_map(|position| {
                            controller.item(position).and_downcast::<gtk::Shortcut>()
                        })
                        .collect::<Vec<_>>()
                })
                .find(|shortcut| {
                    shortcut
                        .trigger()
                        .is_some_and(|shortcut| shortcut.to_str() == trigger)
                })
                .and_then(|shortcut| shortcut.action())
                .map(|action| (widget.clone(), action))
        })
        .expect("the viewer's shortcut");
    assert!(action.activate(gtk::ShortcutActionFlags::empty(), &widget, None));
}

/// A 1200 × 800 photo, a ramp no brighter than `brightest`: Auto has
/// levels to set.
fn write_photo(path: &Path, brightest: u32) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 1200,
        height: 800,
        orientation: Orientation::Normal,
        captured: None,
        camera_make: None,
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: None,
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    let pixels: Vec<u8> = (0..1200u32 * 800)
        .flat_map(|index| {
            let level = (40 + (index % 1200) * (brightest - 40) / 1200) as u8;
            [level, level, level / 2 + 20]
        })
        .collect();
    let jpeg = synthetic::jpeg(&pixels, 1200, 800, &metadata, None).expect("jpeg");
    std::fs::write(path, jpeg).expect("write the photo");
}

/// The photos among `photos` whose sidecar holds edits.
fn edited(photos: &[PathBuf]) -> Vec<PathBuf> {
    photos
        .iter()
        .filter(|photo| {
            let mut sidecar = photo.as_os_str().to_owned();
            sidecar.push(".xmp");
            std::fs::read_to_string(sidecar).is_ok_and(|xmp| xmp.contains("glister:"))
        })
        .cloned()
        .collect()
}

#[gtk::test]
fn auto_edits_the_photo_the_viewer_moved_to() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(&pictures).expect("library folder");
    let photos: Vec<PathBuf> = [150, 180, 210]
        .into_iter()
        .map(|brightest| {
            let photo = pictures.join(format!("ramp-{brightest}.jpg"));
            write_photo(&photo, brightest);
            photo
        })
        .collect();
    let source = Rc::new(StoreSource::open(
        dir.path().join("library.db"),
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    ));
    let context = glib::MainContext::default();
    context
        .block_on(source.set_library_folder(pictures.clone()))
        .expect("the library folder");
    context
        .block_on(source.add_found_files(Box::new(|_| {}), Arc::new(AtomicBool::new(false))))
        .expect("the search")
        .expect("not cancelled");
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, None);
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();

    // The first photo, opened from the grid, then the Edit card on it.
    run_for(Duration::from_secs(2));
    let timeline = descendants::<gtk::Widget>(&root)
        .into_iter()
        .find(|widget| widget.is_drawable() && widget.type_().name() == "GlisterTimelineView")
        .expect("the timeline");
    run_until(Duration::from_secs(20), "the viewer", || {
        timeline.emit_by_name::<()>("item-activated", &[&0u32]);
        run_for(Duration::from_millis(300));
        wake(&root);
        labelled_button(&root, "Edit").is_some()
    });
    labelled_button(&root, "Edit").expect("Edit").emit_clicked();
    let auto = || labelled_button(&root, "✦ Auto").filter(|auto| auto.is_sensitive());
    run_until(
        Duration::from_secs(20),
        "the card on the first photo",
        || auto().is_some(),
    );
    auto().expect("Auto").emit_clicked();
    run_until(Duration::from_secs(20), "the first photo's edits", || {
        edited(&photos).len() == 1
    });
    let first = edited(&photos);

    // The next photo: the card follows, and Auto edits that one.
    for moved in 1..=2 {
        press(&root, "Right|Page_Down");
        // At once, before the photo is decoded: nothing to click.
        assert!(auto().is_none());
        run_until(
            Duration::from_secs(20),
            "the card on the next photo",
            || auto().is_some(),
        );
        auto().expect("Auto").emit_clicked();
        run_until(Duration::from_secs(20), "the next photo's edits", || {
            edited(&photos).len() == moved + 1
        });
        assert!(edited(&photos).contains(&first[0]));
    }
    // And back, by the other key.
    press(&root, "Left|Page_Up");
    run_until(
        Duration::from_secs(20),
        "the card on the photo before",
        || auto().is_some(),
    );
    run_for(Duration::from_millis(700));
    assert_eq!(edited(&photos).len(), 3);
    window.close();
}
