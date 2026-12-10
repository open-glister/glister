// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A folder import as the window runs it, over the library store: the
//! folder read and copied off the main thread, a file repeated in it
//! copied once, the copies stored as one import, and the folder left as
//! it was.

use std::{
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use glister_app::source::StoreSource;
use glister_library_store::LibraryStore;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_ui_gtk::source::LibrarySource;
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

/// The button that imports both new photos, all of them, if shown.
fn import_all(root: &gtk::Widget) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root).into_iter().find(|button| {
        button.is_drawable()
            && button
                .label()
                .is_some_and(|label| label.starts_with("Import All (2 photos, "))
    })
}

/// The header's title.
fn title(root: &gtk::Widget) -> String {
    descendants::<gtk::Label>(root)
        .into_iter()
        .find(|label| label.has_css_class("header-title"))
        .expect("the header's title")
        .label()
        .to_string()
}

/// A small JPEG of one grey `shade`, without a capture time.
fn write_photo(path: &Path, shade: u8) {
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
    let jpeg = synthetic::jpeg(&vec![shade; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg");
    std::fs::write(path, jpeg).expect("write the photo");
}

/// Every file under `folder`, with its bytes.
fn contents(folder: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("read the folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("read the file");
                files.push((path, bytes));
            }
        }
    }
    files.sort();
    files
}

#[gtk::test]
fn a_folder_is_imported_through_the_window_and_left_as_it_was() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    let card = dir.path().join("card");
    std::fs::create_dir_all(&pictures).expect("library folder");
    std::fs::create_dir_all(card.join("DCIM/100CANON")).expect("card folders");
    write_photo(&card.join("DCIM/100CANON/IMG_0001.JPG"), 60);
    write_photo(&card.join("DCIM/100CANON/IMG_0002.JPG"), 120);
    std::fs::copy(
        card.join("DCIM/100CANON/IMG_0001.JPG"),
        card.join("DCIM/copy.jpg"),
    )
    .expect("a repeated photo");
    std::fs::write(card.join("DCIM/notes.txt"), "not a photo").expect("an unsupported file");
    let before = contents(&card);

    let database = dir.path().join("library.db");
    let source = Rc::new(StoreSource::open(
        database.clone(),
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    ));
    // The dialog that asks for it cannot be driven here.
    let context = glib::MainContext::default();
    context
        .block_on(source.set_library_folder(pictures.clone()))
        .expect("the library folder");
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, None);
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();

    WidgetExt::activate_action(
        &window,
        "win.import-from",
        Some(&card.to_string_lossy().to_variant()),
    )
    .expect("the import of a given folder");
    run_until(Duration::from_secs(10), "the folder read", || {
        import_all(&root).is_some()
    });
    assert!(
        title(&root).ends_with(" (3 photos and videos)"),
        "the two new photos and the repeat: {}",
        title(&root)
    );

    import_all(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the import", || {
        button(&root, "Show Imported").is_some()
    });
    // What it did, in one sentence of the notifications.
    let report = label_starting(&root, "2 photos and videos imported").expect("the report");
    for part in [
        "repeated in the folder",
        "Copied in ",
        "1 file Glister does not import, left out.",
    ] {
        assert!(report.contains(part), "{part}: {report}");
    }
    assert_eq!(contents(&card), before);

    // Two copies, in day folders, stored as one import with their hash.
    let copies = contents(&pictures);
    assert_eq!(copies.len(), 2, "{copies:?}");
    assert!(
        copies
            .iter()
            .all(|(path, _)| path.strip_prefix(&pictures).expect("inside").iter().count() == 4)
    );
    let store = LibraryStore::open(&database).expect("library");
    let timeline = store.timeline().expect("the timeline");
    assert_eq!(timeline.len(), 2);

    button(&root, "Show Imported")
        .expect("Show Imported")
        .emit_clicked();
    run_until(Duration::from_secs(5), "Recently imported", || {
        label_starting(&root, "Recently imported").is_some()
    });
    window.close();
}
