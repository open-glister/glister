// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Files dropped on an album or a tag of the sidebar, as the window takes
//! them, over the library store: imported as any files dropped, then added
//! to the album or given the tag with those the library held already,
//! which are not imported twice. The files dropped are left as they were.
//! The same on an album and on a tag that sit in a folder, and for files
//! dropped on the photos of a tag that is shown.

use std::{
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use glister_app::source::StoreSource;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_ui_gtk::source::{LibraryChange, LibrarySource};
use gtk::{gdk, glib, prelude::*};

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

/// Drops `files`, from another application, on the sidebar's row named
/// `name`.
fn drop_on_sidebar_row(root: &gtk::Widget, name: &str, files: &[&Path]) {
    let target = sidebar_row(root, name)
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
        .expect("the row's drop target");
    let files: Vec<_> = files.iter().map(gtk::gio::File::for_path).collect();
    let files = gdk::FileList::from_array(&files);
    assert!(
        target.emit_by_name::<bool>("drop", &[&glib::BoxedValue(files.to_value()), &10.0, &10.0])
    );
}

/// The sidebar's row named `name`.
fn sidebar_row(root: &gtk::Widget, name: &str) -> gtk::ListBoxRow {
    descendants::<gtk::ListBoxRow>(root)
        .into_iter()
        .find(|row| {
            descendants::<gtk::Label>(row.upcast_ref())
                .iter()
                .any(|label| label.label() == name)
        })
        .expect("the row")
}

/// Drops `files`, from another application, on the window: over the
/// page shown, away from the sidebar.
fn drop_on_window(window: &gtk::ApplicationWindow, files: &[&Path]) {
    let target = window
        .observe_controllers()
        .iter::<glib::Object>()
        .flatten()
        .find_map(|controller| controller.downcast::<gtk::DropTarget>().ok())
        .expect("the window's drop target");
    let files: Vec<_> = files.iter().map(gtk::gio::File::for_path).collect();
    let files = gdk::FileList::from_array(&files);
    assert!(target.emit_by_name::<bool>(
        "drop",
        &[&glib::BoxedValue(files.to_value()), &700.0, &400.0]
    ));
}

/// The button that imports the one new photo, if shown.
fn import_one(root: &gtk::Widget) -> Option<gtk::Button> {
    descendants::<gtk::Button>(root).into_iter().find(|button| {
        button.is_drawable()
            && button
                .label()
                .is_some_and(|label| label.starts_with("Import All (1 photo, "))
    })
}

#[gtk::test]
fn files_dropped_on_an_album_or_a_tag_are_imported_once_and_added_to_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    let downloads = dir.path().join("Downloads");
    std::fs::create_dir_all(&pictures).expect("library folder");
    std::fs::create_dir_all(&downloads).expect("the folder dropped from");
    let (first, second, third) = (
        downloads.join("first.jpg"),
        downloads.join("second.jpg"),
        downloads.join("third.jpg"),
    );
    write_photo(&first, 60);
    write_photo(&second, 120);
    write_photo(&third, 180);
    let (fourth, fifth) = (downloads.join("fourth.jpg"), downloads.join("fifth.jpg"));
    write_photo(&fourth, 200);
    write_photo(&fifth, 220);
    let sixth = downloads.join("sixth.jpg");
    write_photo(&sixth, 240);
    let before = contents(&downloads);

    let database = dir.path().join("library.db");
    let source = Rc::new(StoreSource::open(
        database,
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    ));
    let context = glib::MainContext::default();
    context
        .block_on(source.set_library_folder(pictures.clone()))
        .expect("the library folder");
    let trip = context
        .block_on(source.create_album("Trip".to_owned(), Vec::new()))
        .expect("an album");
    let cars = context
        .block_on(source.create_tag("Cars".to_owned(), Vec::new()))
        .expect("a tag");
    // A tag under a folder made for it and another, as dragging one on
    // the other makes it, and an album in a folder.
    let lorries = context
        .block_on(source.create_tag("Lorries".to_owned(), Vec::new()))
        .expect("a tag");
    let nature = context
        .block_on(source.create_tag("Nature".to_owned(), Vec::new()))
        .expect("a tag");
    context
        .block_on(source.move_tags(vec![lorries, nature], None, Some("Outdoors".to_owned())))
        .expect("the tags in a folder");
    let rome = context
        .block_on(source.create_album("Rome".to_owned(), Vec::new()))
        .expect("an album");
    context
        .block_on(source.change(LibraryChange::PlaceAlbums(vec![(
            rome,
            Some("Trips".to_owned()),
        )])))
        .expect("the album in a folder");
    let app = gtk::Application::builder().build();
    app.register(None::<&gtk::gio::Cancellable>)
        .expect("register the application");
    let window = glister_ui_gtk::build_window(&app, source.clone(), None, None);
    window.set_default_size(1000, 700);
    window.present();
    let root = window.clone().upcast::<gtk::Widget>();
    run_until(Duration::from_secs(10), "the sidebar's rows", || {
        ["Trip", "Cars", "Nature", "Rome"]
            .iter()
            .all(|name| label_starting(&root, name).is_some())
    });

    // The library holds the first photo already.
    drop_on_sidebar_row(&root, "Trip", &[&first]);
    run_until(Duration::from_secs(10), "the first photo read", || {
        import_one(&root).is_some()
    });
    import_one(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the first import", || {
        label_starting(&root, "1 photo or video imported").is_some()
    });
    let held = context
        .block_on(source.album_items(trip))
        .expect("the album");
    assert_eq!(held.len(), 1);

    // On the tag, with a new one: one is imported, both are given the tag.
    drop_on_sidebar_row(&root, "Cars", &[&first, &second]);
    run_until(Duration::from_secs(10), "the files read", || {
        title(&root) == "For the tag “Cars” (2 photos and videos)" && import_one(&root).is_some()
    });
    assert!(
        context
            .block_on(source.tag_items(cars))
            .expect("the tag")
            .is_empty(),
        "nothing is tagged before the import"
    );
    import_one(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the report", || {
        label_starting(&root, "1 photo or video imported, 1 already in the library").is_some()
    });
    // By its whole start: the first report still fades behind it.
    let report = label_starting(&root, "1 photo or video imported, 1 already in the library")
        .expect("the report");
    assert!(
        report.contains("Tagged 2 photos and videos with “Cars”."),
        "{report}"
    );
    let tagged = context.block_on(source.tag_items(cars)).expect("the tag");
    assert_eq!(tagged.len(), 2);
    assert!(tagged.contains(&held[0]));

    // On the album, with another new one: the album holds all three.
    drop_on_sidebar_row(&root, "Trip", &[&second, &third]);
    run_until(Duration::from_secs(10), "the files read", || {
        title(&root) == "For the album “Trip” (2 photos and videos)" && import_one(&root).is_some()
    });
    import_one(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the report", || {
        label_starting(&root, "1 photo or video imported, 1 already in the library")
            .is_some_and(|report| report.contains("Added 2 photos and videos to “Trip”."))
    });
    let mut album = context
        .block_on(source.album_items(trip))
        .expect("the album");
    album.sort();
    assert_eq!(album.len(), 3);
    assert!(tagged.iter().all(|item| album.contains(item)));

    // Those the library holds all, on the tag: tagged at once, the third
    // too, and nothing is imported.
    drop_on_sidebar_row(&root, "Cars", &[&first, &second, &third]);
    run_until(Duration::from_secs(10), "the third tagged", || {
        context
            .block_on(source.tag_items(cars))
            .is_ok_and(|tagged| tagged.len() == 3)
    });

    // One new photo, none held, on the tag under the folder: imported,
    // and given that tag alone.
    drop_on_sidebar_row(&root, "Nature", &[&fourth]);
    run_until(Duration::from_secs(10), "the fourth photo read", || {
        title(&root) == "For the tag “Nature” (1 photo or video)" && import_one(&root).is_some()
    });
    import_one(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the fourth photo tagged", || {
        context
            .block_on(source.tag_items(nature))
            .is_ok_and(|tagged| tagged.len() == 1)
    });
    run_until(Duration::from_secs(10), "the report", || {
        descendants::<gtk::Label>(&root).iter().any(|label| {
            label.is_drawable()
                && label
                    .label()
                    .contains("Tagged 1 photo or video with “Nature”.")
        })
    });
    assert!(
        context
            .block_on(source.tag_items(lorries))
            .expect("the tag beside it")
            .is_empty()
    );
    // Another, on the album in the folder.
    drop_on_sidebar_row(&root, "Rome", &[&fifth]);
    run_until(Duration::from_secs(10), "the fifth photo read", || {
        title(&root) == "For the album “Rome” (1 photo or video)" && import_one(&root).is_some()
    });
    import_one(&root).expect("Import All").emit_clicked();
    run_until(
        Duration::from_secs(30),
        "the fifth photo in the album",
        || {
            context
                .block_on(source.album_items(rome))
                .is_ok_and(|held| held.len() == 1)
        },
    );

    // One more, dropped on the photos of the tag while it is shown: it is
    // imported for that tag.
    sidebar_row(&root, "Nature").activate();
    run_until(Duration::from_secs(10), "the tag shown", || {
        title(&root) == "Nature"
    });
    drop_on_window(&window, &[&sixth]);
    run_until(Duration::from_secs(10), "the sixth photo read", || {
        title(&root) == "For the tag “Nature” (1 photo or video)" && import_one(&root).is_some()
    });
    import_one(&root).expect("Import All").emit_clicked();
    run_until(Duration::from_secs(30), "the sixth photo tagged", || {
        context
            .block_on(source.tag_items(nature))
            .is_ok_and(|tagged| tagged.len() == 2)
    });

    // Nothing was imported twice, and the files dropped are as they were.
    // (The tag is written to a sidecar next to each copy.)
    let copies = contents(&pictures)
        .into_iter()
        .filter(|(path, _)| path.extension().is_some_and(|extension| extension == "jpg"))
        .count();
    assert_eq!(copies, 6);
    assert_eq!(contents(&downloads), before);
    window.close();
}
