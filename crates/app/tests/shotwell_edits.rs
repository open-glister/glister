// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Shotwell's edits from end to end (#29, #115): a synthetic Shotwell library
//! whose photo was straightened, cropped and adjusted there, imported, then
//! shown as the window shows it: the timeline's aspect ratio, the
//! thumbnail and the viewer's picture are the edited photo's, faces mode
//! moves the faces found in the original onto it and stores the faces
//! drawn there in the original's frame, and the original is left as it
//! was.

use std::{
    cell::RefCell,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

use glister_app::{import::fingerprint, source::StoreSource};
use glister_faces::geometry::Rect;
use glister_library_store::LibraryStore;
use glister_media::{
    ThumbnailCache,
    metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata},
    synthetic,
};
use glister_shotwell_import::synthetic::{
    SyntheticPhoto, SyntheticShotwellLibrary, write_synthetic_shotwell_db,
};
use glister_ui_gtk::people_source::{FaceBox, PeopleChange, PeopleSource};
use glister_ui_gtk::source::LibrarySource;
use gtk::{gdk, glib, prelude::*};

/// Waits on the main loop for `future`, or panics after 30 s.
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

/// A 600 × 400 photo stored as is: the left 300 columns red, the rest blue.
fn write_photo(path: &Path) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 600,
        height: 400,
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
    let pixels: Vec<u8> = (0..600 * 400)
        .flat_map(|index| {
            if index % 600 < 300 {
                [220, 30, 30]
            } else {
                [30, 30, 220]
            }
        })
        .collect();
    let jpeg = synthetic::jpeg(&pixels, 600, 400, &metadata, None).expect("jpeg");
    std::fs::write(path, jpeg).expect("write the photo");
}

/// A texture's pixels as packed RGB8.
fn rgb(texture: &gdk::Texture) -> (u32, u32, Vec<u8>) {
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width() as u32, texture.height() as u32);
    let pixels = bytes
        .chunks(stride)
        .take(height as usize)
        .flat_map(|row| row[..width as usize * 3].to_vec())
        .collect();
    (width, height, pixels)
}

#[gtk::test]
fn shotwell_edits_show_in_the_timeline_thumbnail_and_viewer() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(&pictures).expect("folder");
    let photo = pictures.join("edited.jpg");
    write_photo(&photo);
    let original = fingerprint(&photo).expect("the original's state");

    // Straightened by 3°, which grows the 600 × 400 canvas to 620 × 431,
    // then cropped to 300 × 200 inside the red half, turned a quarter
    // clockwise in Shotwell, and made grey.
    let mut edited = SyntheticPhoto::new(1, photo.to_string_lossy().into_owned());
    let edited_in_shotwell = edited.clone();
    edited.width = 600;
    edited.height = 400;
    edited.orientation = 6;
    edited.transformations = Some(
        "[straighten]\nangle=3\n\n[crop]\nleft=40\ntop=120\nright=339\nbottom=319\n\n\
         [adjustments]\nexpansion={ 0, 255 }\nsaturation=-16\nexposure=0\n"
            .to_owned(),
    );
    // A photo whose edits Shotwell itself could not read: shown unedited.
    let unreadable_path = pictures.join("unreadable.jpg");
    write_photo(&unreadable_path);
    let mut unreadable = SyntheticPhoto::new(2, unreadable_path.to_string_lossy().into_owned());
    unreadable.width = 600;
    unreadable.height = 400;
    unreadable.transformations = Some("crop left=1".to_owned());
    let shotwell = dir.path().join("shotwell/photo.db");
    std::fs::create_dir_all(shotwell.parent().expect("parent")).expect("Shotwell folder");
    let unreadable_in_shotwell = unreadable.clone();
    write_synthetic_shotwell_db(
        &shotwell,
        &SyntheticShotwellLibrary {
            photos: vec![edited, unreadable],
            ..SyntheticShotwellLibrary::default()
        },
    )
    .expect("Shotwell db");
    let database = dir.path().join("library.db");
    glister_app::import::import(&database, Some(&pictures), &shotwell).expect("import");

    // A face found in the original, as the scanner stores it: fractions
    // of the photo as its file shows it, here stored pixels x 150 to 210,
    // y 180 to 240, inside the crop.
    let found = Rect {
        x: 150.0 / 600.0,
        y: 180.0 / 400.0,
        width: 60.0 / 600.0,
        height: 60.0 / 400.0,
    };
    let mut store = LibraryStore::open(&database).expect("library");
    let edited_id = store
        .timeline()
        .expect("timeline")
        .into_iter()
        .find(|entry| entry.path.as_path() == Path::new("edited.jpg"))
        .expect("the edited photo")
        .id;
    store.set_people_enabled(true).expect("People on");
    store.draw_face(edited_id, found).expect("a face");
    drop(store);

    let database_path = database.clone();
    let source = StoreSource::open(
        database,
        ThumbnailCache::new(dir.path().join("cache")),
        vec![shotwell.clone()],
    );
    let timeline = wait(source.timeline()).expect("the timeline");
    assert_eq!(timeline.len(), 2);
    let (edited, unedited): (Vec<_>, Vec<_>) = timeline
        .into_iter()
        .partition(|item| item.aspect_ratio < 1.0);
    let (edited, unedited) = (&edited[0], &unedited[0]);
    // 300 × 200 cropped, turned upright: 200 × 300.
    assert_eq!(edited.aspect_ratio, 200.0 / 300.0);
    assert_eq!(unedited.aspect_ratio, 1.5);

    let thumbnail = wait(source.thumbnail(edited.id, 1000)).expect("thumbnail");
    let (width, height, pixels) = rgb(&thumbnail);
    assert_eq!((width, height), (200, 300));
    let grey =
        |pixel: &[u8]| pixel.iter().all(|channel| channel.abs_diff(pixel[0]) < 8) && pixel[0] > 60;
    let middle = (150 * 200 + 100) * 3;
    assert!(
        grey(&pixels[middle..middle + 3]),
        "{:?}",
        &pixels[middle..middle + 3]
    );

    let picture = wait(source.picture(edited.id)).expect("picture");
    let (width, height, pixels) = rgb(&picture);
    assert_eq!((width, height), (200, 300));
    assert!(grey(&pixels[middle..middle + 3]));

    let thumbnail = wait(source.thumbnail(unedited.id, 1000)).expect("thumbnail");
    let (width, height, pixels) = rgb(&thumbnail);
    assert_eq!((width, height), (600, 400));
    assert!(pixels[0] > 150 && pixels[2] < 100, "the original's red");

    // Faces mode: the face where the edits moved it, and a face drawn on
    // the edited picture stored in the original's frame.
    let frames = glister_media::Edited::new(
        glister_shotwell_import::edits::convert(
            "[straighten]\nangle=3\n[crop]\nleft=40\ntop=120\nright=339\nbottom=319\n",
        )
        .edits,
        Orientation::Rotate90,
    )
    .expect("edits")
    .face_frames_of(600, 400, Orientation::Normal);
    let fractions = |x: f32, y: f32, width: f32, height: f32| glister_media::Fractions {
        x,
        y,
        width,
        height,
    };
    let people = source.people(&database_path, Some(dir.path().join("no-models")));
    let faces = wait(people.item_faces(edited.id)).expect("faces");
    assert_eq!(faces.len(), 1);
    let shown = faces[0].face.bounds;
    let expected = frames
        .to_edited(fractions(found.x, found.y, found.width, found.height))
        .expect("inside the crop");
    assert_eq!(
        (shown.x, shown.y, shown.width, shown.height),
        (expected.x, expected.y, expected.width, expected.height)
    );
    // Not where the original's frame would put it.
    assert!((shown.width - found.width).abs() > 0.1, "{shown:?}");

    let drawn = FaceBox {
        x: 0.4,
        y: 0.4,
        width: 0.2,
        height: 0.15,
    };
    wait(people.change(PeopleChange::Draw {
        item: edited.id,
        bounds: drawn,
    }))
    .expect("drawn");
    let stored = frames
        .to_original(fractions(drawn.x, drawn.y, drawn.width, drawn.height))
        .expect("inside the photo");
    let store = LibraryStore::open(&database_path).expect("library");
    let faces = store.item_faces(edited_id).expect("faces");
    assert!(
        faces.iter().any(|face| {
            let bounds = face.face.bounds;
            (bounds.x, bounds.y, bounds.width, bounds.height)
                == (stored.x, stored.y, stored.width, stored.height)
        }),
        "stored in the original's frame"
    );
    people.stop_scanner();

    // Cropped again in Shotwell and imported again: the thumbnails the
    // window keeps are forgotten once the timeline has the new edits, and
    // made again from them.
    let mut kept = glister_ui_gtk::thumbnails::ThumbnailCache::default();
    kept.insert(edited.id, 512, thumbnail.clone());
    let mut recropped = edited_in_shotwell;
    recropped.transformations = Some("[crop]\nleft=0\ntop=0\nright=99\nbottom=99\n".to_owned());
    std::fs::remove_file(&shotwell).expect("replace Shotwell's database");
    write_synthetic_shotwell_db(
        &shotwell,
        &SyntheticShotwellLibrary {
            photos: vec![recropped, unreadable_in_shotwell],
            ..SyntheticShotwellLibrary::default()
        },
    )
    .expect("Shotwell db");
    let report = wait(source.import_shotwell(Box::new(|_| {}))).expect("import again");
    assert_eq!(report.updated, 2);
    assert!(
        kept.get(edited.id, 512).is_some(),
        "kept until the timeline changes"
    );
    let timeline = wait(source.timeline()).expect("the new timeline");
    let square = timeline
        .iter()
        .find(|item| item.id == edited.id)
        .expect("the edited photo");
    assert_eq!(square.aspect_ratio, 1.0);
    assert!(kept.get(edited.id, 512).is_none(), "forgotten");
    let thumbnail = wait(source.thumbnail(edited.id, 1000)).expect("thumbnail");
    assert_eq!((thumbnail.width(), thumbnail.height()), (100, 100));

    assert_eq!(
        fingerprint(&photo).expect("the original's state"),
        original,
        "the original is never written"
    );
}
