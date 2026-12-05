// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Shotwell import as the window runs it, over the library store and a
//! synthetic Shotwell library: found on the first run, imported off the
//! main thread, Shotwell's database left as it was, and the timeline
//! filled in.

use std::{
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use glister_app::{import::fingerprint, source::StoreSource};
use glister_library_store::LibraryStore;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_shotwell_import::synthetic::{
    SyntheticEvent, SyntheticPhoto, SyntheticShotwellLibrary, SyntheticTag, SyntheticVideo,
    photo_source_id, write_synthetic_shotwell_db,
};
use gtk::{glib, prelude::*};

/// Runs the main loop until `done` holds, or panics after `limit`.
fn run_until(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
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

/// The text of the shown label that starts with `start`.
fn label_starting(root: &gtk::Widget, start: &str) -> Option<String> {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.is_drawable() && label.label().starts_with(start))
        .map(|label| label.label().to_string())
}

fn button(root: &gtk::Widget, text: &str) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root)
        .into_iter()
        .find(|button| button.is_drawable() && button.label().as_deref() == Some(text))
}

fn write_photo(path: &Path) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 64,
        height: 48,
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
    let jpeg = synthetic::jpeg(&vec![128; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg");
    std::fs::write(path, jpeg).expect("write the photo");
}

#[gtk::test]
fn the_first_run_imports_shotwells_library_and_leaves_it_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(pictures.join("2024")).expect("folders");
    let path = |name: &str| pictures.join(name).to_string_lossy().into_owned();
    write_photo(&pictures.join("2024/a.jpg"));
    write_photo(&pictures.join("b.jpg"));
    let shotwell = dir.path().join("shotwell/photo.db");
    std::fs::create_dir_all(shotwell.parent().expect("parent")).expect("Shotwell folder");
    let mut first = SyntheticPhoto::new(1, path("2024/a.jpg"));
    first.event_id = 1;
    write_synthetic_shotwell_db(
        &shotwell,
        &SyntheticShotwellLibrary {
            photos: vec![first, SyntheticPhoto::new(2, path("b.jpg"))],
            // Its file is gone: imported all the same, and left unread.
            videos: vec![SyntheticVideo::new(1, path("2024/clip.mp4"))],
            events: vec![SyntheticEvent {
                id: 1,
                name: Some("Summer".to_owned()),
                primary_source_id: Some(photo_source_id(1)),
                primary_photo_id: 1,
            }],
            tags: vec![SyntheticTag {
                id: 1,
                name: "Family".to_owned(),
                source_ids: vec![photo_source_id(2)],
            }],
        },
    )
    .expect("Shotwell db");
    let before = fingerprint(&shotwell).expect("Shotwell's state");

    let database = dir.path().join("library.db");
    let source = Rc::new(StoreSource::open(
        database.clone(),
        ThumbnailCache::new(dir.path().join("cache")),
        // The first place holds nothing: the second is found.
        vec![dir.path().join("missing/photo.db"), shotwell.clone()],
    ));
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, None);
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();

    // An empty library opens on the import, with what Shotwell holds.
    run_until(Duration::from_secs(10), "the import page", || {
        button(&root, "Import").is_some()
    });
    assert!(label_starting(&root, "2 photos and 1 video, in 1 event, with 1 tag.").is_some());
    assert!(label_starting(&root, &format!("From {}", pictures.display())).is_some());
    assert!(label_starting(&root, "Don't touch my files").is_some());

    button(&root, "Import").expect("Import").emit_clicked();
    run_until(Duration::from_secs(30), "the import", || {
        button(&root, "Show Photos").is_some()
    });
    let report = label_starting(&root, "Imported 3 photos and videos, 1 event and 1 tag in ")
        .expect("the report");
    assert!(
        report.contains("Shotwell's library is unchanged: same size, date and checksum"),
        "{report}"
    );
    assert!(
        report.contains("1 of 3 originals not found — see Missing files."),
        "{report}"
    );
    assert_eq!(fingerprint(&shotwell).expect("Shotwell's state"), before);

    // The library took Shotwell's common folder as its own, and reads the
    // files it can in the background.
    run_until(Duration::from_secs(30), "the files read", || {
        LibraryStore::open(&database)
            .and_then(|store| store.unread_files())
            .is_ok_and(|unread| unread.len() == 1)
    });
    let store = LibraryStore::open(&database).expect("library");
    assert_eq!(store.library_root(), Ok(Some(pictures.clone())));
    assert_eq!(store.timeline().expect("the timeline").len(), 3);

    // Show Photos leaves the import.
    button(&root, "Show Photos")
        .expect("Show Photos")
        .emit_clicked();
    run_until(Duration::from_secs(5), "the timeline", || {
        button(&root, "Show Photos").is_none()
    });

    window.close();
}
