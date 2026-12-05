// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Duplicates over a synthetic library: once the library is open, its
//! photos are signed in the background; a smaller copy of a photo is
//! grouped under it, while the next frame of its burst and another photo
//! are not. Moving the copy marked puts it, and only it, in the Trash; no
//! file moves or goes; the copy's rotation passes to the photo kept. A
//! photo whose file is missing is never kept.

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
use glister_ui_gtk::source::{DuplicateRemoval, ItemId, LibraryChange, LibrarySource, Turn};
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

/// A scene `width × height` pixels: a gradient sky over the ground, a
/// house, and a figure `moved` (a fraction of the width) to the right.
/// `other` paints another scene.
fn scene(width: u32, height: u32, moved: f32, other: bool) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (
                (x as f32 + 0.5) / width as f32,
                (y as f32 + 0.5) / height as f32,
            );
            let mut colour = if v < 0.45 {
                [90.0 + 120.0 * v, 140.0 + 100.0 * v, 230.0]
            } else {
                [70.0, 120.0 + 60.0 * (v - 0.45), 60.0]
            };
            let house = if other { 0.55..0.9 } else { 0.1..0.4 };
            if house.contains(&u) && (0.3..0.75).contains(&v) {
                colour = [190.0, 80.0, 60.0];
            }
            let figure = 0.6 + moved;
            if (figure..figure + 0.08).contains(&u) && (0.4..0.85).contains(&v) {
                colour = [240.0, 220.0, 70.0];
            }
            pixels.extend(colour.map(|channel| channel as u8));
        }
    }
    pixels
}

/// `pixels`, `width` pixels wide, shrunk `factor` times by averaging
/// each square of `factor × factor` pixels, as an image editor does.
fn shrunk(pixels: &[u8], width: usize, factor: usize) -> Vec<u8> {
    let height = pixels.len() / 3 / width;
    let mut small = Vec::with_capacity(pixels.len() / factor / factor);
    for y in 0..height / factor {
        for x in 0..width / factor {
            for channel in 0..3 {
                let mut sum = 0_u32;
                for dy in 0..factor {
                    for dx in 0..factor {
                        let index = ((y * factor + dy) * width + x * factor + dx) * 3 + channel;
                        sum += u32::from(pixels[index]);
                    }
                }
                small.push((sum as f32 / (factor * factor) as f32).round() as u8);
            }
        }
    }
    small
}

/// The scene, shrunk `factor` times, as a JPEG at `path`; its size.
fn write_photo(path: &Path, factor: u32, moved: f32, other: bool) -> i64 {
    let (width, height) = (900 / factor, 600 / factor);
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width,
        height,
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
    let pixels = shrunk(&scene(900, 600, moved, other), 900, factor as usize);
    let jpeg =
        synthetic::jpeg(&pixels, width as u16, height as u16, &metadata, None).expect("jpeg");
    std::fs::write(path, &jpeg).expect("write the photo");
    jpeg.len() as i64
}

#[gtk::test]
fn a_smaller_copy_is_found_and_only_it_moves_to_the_trash() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pictures = dir.path().join("Pictures");
    std::fs::create_dir_all(&pictures).expect("folder");
    // The photo, a copy a quarter its size, the next frame of its burst
    // and another photo, all taken the same second.
    let files = [
        ("photo.jpg", 1, 0.0, false),
        ("photo-small.jpg", 4, 0.0, false),
        ("burst.jpg", 1, 0.04, false),
        ("other.jpg", 1, 0.0, true),
    ];
    let photos: Vec<SyntheticPhoto> = files
        .iter()
        .enumerate()
        .map(|(index, &(name, factor, moved, other))| {
            let path = pictures.join(name);
            let mut photo =
                SyntheticPhoto::new(index as i64 + 1, path.to_string_lossy().into_owned());
            photo.width = i64::from(900 / factor);
            photo.height = i64::from(600 / factor);
            photo.filesize = write_photo(&path, factor, moved, other);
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

    let source = StoreSource::open(
        database,
        ThumbnailCache::new(dir.path().join("cache")),
        Vec::new(),
    );
    assert_eq!(wait(source.timeline()).expect("the timeline").len(), 4);
    // The photos are signed in the background, after their files are
    // read.
    let deadline = Instant::now() + Duration::from_secs(30);
    let groups = loop {
        let groups = wait(source.duplicates()).expect("the duplicates");
        if !groups.is_empty() || Instant::now() > deadline {
            break groups;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let names: Vec<Vec<String>> = groups
        .iter()
        .map(|group| {
            group
                .items
                .iter()
                .map(|item| {
                    item.file
                        .file_name()
                        .expect("name")
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
        .collect();
    assert_eq!(names, [["photo.jpg", "photo-small.jpg"]]);
    let group = &groups[0];
    assert_eq!(group.items[0].pixel_size, Some((900, 600)));
    assert_eq!(group.items[0].format, "JPEG");
    let (kept, copy) = (group.items[0].id, group.items[1].id);

    // A request naming the kept photo to remove moves nothing.
    let refused = wait(source.remove_duplicates(vec![DuplicateRemoval {
        keep: kept,
        remove: vec![copy, kept],
    }]));
    assert!(refused.is_err());
    assert!(wait(source.trash()).expect("the Trash").is_empty());

    // The copy was rotated: the photo kept turns as it did.
    wait(source.rotate(vec![copy], Turn::Right)).expect("rotated");
    let removed = wait(source.remove_duplicates(vec![DuplicateRemoval {
        keep: kept,
        remove: vec![copy],
    }]))
    .expect("moved");
    assert_eq!(removed.moved, [copy]);
    assert_eq!(removed.turned, [kept]);
    let trash: Vec<ItemId> = wait(source.trash())
        .expect("the Trash")
        .iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(trash, [copy]);
    assert!(
        wait(source.duplicates())
            .expect("the duplicates")
            .is_empty()
    );
    for (name, ..) in files {
        assert!(pictures.join(name).is_file(), "{name} is still there");
    }

    // The photo kept goes missing, and the copy comes back: a missing
    // photo is never kept, so the copy, alone on disk, is in no group.
    std::fs::remove_file(pictures.join("photo.jpg")).expect("remove the photo");
    wait(source.change(LibraryChange::Restore(vec![copy]))).expect("restored");
    assert!(
        wait(source.duplicates())
            .expect("the duplicates")
            .is_empty()
    );
}
