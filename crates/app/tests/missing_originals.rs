// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Originals moved by hand outside Glister, on a synthetic library: their
//! thumbnails say where they were expected; one located relinks the
//! folder; one deleted is removed from the library; undoing the relink
//! points the library back. No file moves or goes.

use std::{
    cell::RefCell,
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
use glister_shotwell_import::synthetic::{
    SyntheticPhoto, SyntheticShotwellLibrary, write_synthetic_shotwell_db,
};
use glister_ui_gtk::source::{ItemId, LibraryChange, LibrarySource, NoThumbnail};
use gtk::glib;

fn wait<T: 'static>(future: impl std::future::Future<Output = T> + 'static) -> T {
    let context = glib::MainContext::default();
    let done = Rc::new(RefCell::new(None));
    let output = Rc::clone(&done);
    context.spawn_local(async move {
        *output.borrow_mut() = Some(future.await);
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(value) = done.borrow_mut().take() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out");
        context.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A small JPEG at `path`; its size.
fn write_photo(path: &Path) -> i64 {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 60,
        height: 40,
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
    let pixels = vec![128; 60 * 40 * 3];
    let jpeg = synthetic::jpeg(&pixels, 60, 40, &metadata, None).expect("jpeg");
    std::fs::write(path, &jpeg).expect("write the photo");
    jpeg.len() as i64
}

#[gtk::test]
fn a_folder_moved_by_hand_is_found_from_one_file_and_a_deleted_file_removed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(pictures.join("2019")).expect("folders");
    let photos: Vec<SyntheticPhoto> = ["2019/a.jpg", "2019/b.jpg", "gone.jpg"]
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let path = pictures.join(name);
            let mut photo =
                SyntheticPhoto::new(index as i64 + 1, path.to_string_lossy().into_owned());
            photo.width = 60;
            photo.height = 40;
            photo.filesize = write_photo(&path);
            photo
        })
        .collect();
    let shotwell = dir.path().join("shotwell/photo.db");
    std::fs::create_dir_all(shotwell.parent().expect("parent")).expect("Shotwell folder");
    write_synthetic_shotwell_db(
        &shotwell,
        &SyntheticShotwellLibrary {
            photos,
            ..SyntheticShotwellLibrary::default()
        },
    )
    .expect("Shotwell db");
    let database = dir.path().join("library.db");
    glister_app::import::import(&database, Some(&pictures), &shotwell).expect("import");
    // Moved by hand into Old/, and one deleted.
    std::fs::create_dir_all(pictures.join("Old")).expect("folder");
    std::fs::rename(pictures.join("2019"), pictures.join("Old/2019")).expect("move");
    std::fs::remove_file(pictures.join("gone.jpg")).expect("delete");

    let source = StoreSource::open(
        database,
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    );
    let timeline = wait(source.timeline()).expect("the timeline");
    assert_eq!(timeline.len(), 3);
    let thumbnail = |id: ItemId| wait(source.thumbnail(id, 200));
    let expected = |name: &str| pictures.join(name);
    // Each says where its original was expected.
    let mut missing = Vec::new();
    for item in &timeline {
        match thumbnail(item.id) {
            Err(NoThumbnail::Missing(path)) => missing.push((item.id, path)),
            other => unreachable!("{other:?}"),
        }
    }
    let (a, _) = missing
        .iter()
        .find(|(_, path)| *path == expected("2019/a.jpg"))
        .expect("a.jpg missing")
        .clone();

    // a.jpg found in Old/: b.jpg is found with it, gone.jpg is not.
    let relinked = wait(source.relink(a, expected("Old/2019/a.jpg"))).expect("relinked");
    let mut after: Vec<_> = relinked
        .after
        .iter()
        .map(|(_, path)| path.clone())
        .collect();
    after.sort();
    assert_eq!(
        after,
        vec![expected("Old/2019/a.jpg"), expected("Old/2019/b.jpg")]
    );
    assert_eq!(relinked.after[0].0, a);
    // The timeline is read again, with the new files.
    wait(source.timeline()).expect("the timeline again");
    assert!(thumbnail(a).is_ok());
    assert!(expected("Old/2019/a.jpg").is_file() && !expected("2019").exists());

    // gone.jpg alone is missing now; asked to remove all three, the
    // library forgets it only, and no file goes.
    let gone = missing
        .iter()
        .find(|(_, path)| *path == expected("gone.jpg"))
        .expect("gone.jpg missing")
        .0;
    assert_eq!(wait(source.missing_originals()), Ok(vec![gone]));
    let all: Vec<ItemId> = timeline.iter().map(|item| item.id).collect();
    assert_eq!(wait(source.remove_from_library(all)), Ok(vec![gone]));
    assert_eq!(wait(source.missing_originals()), Ok(Vec::new()));
    assert!(expected("Old/2019/a.jpg").is_file() && expected("Old/2019/b.jpg").is_file());

    // Undone: the library points where it did.
    let moved =
        wait(source.change(LibraryChange::Relink(relinked.before.clone()))).expect("undone");
    assert_eq!(moved.len(), 2);
    wait(source.timeline()).expect("the timeline again");
    assert_eq!(
        thumbnail(a).expect_err("missing again"),
        NoThumbnail::Missing(expected("2019/a.jpg"))
    );
    assert!(expected("Old/2019/a.jpg").is_file() && !expected("2019").exists());
}
