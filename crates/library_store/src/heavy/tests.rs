// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation};

use super::*;

/// A photo of `mime_type` at `at`, `size` bytes and `width × height`.
fn photo(at: &str, mime_type: &str, size: u64, width: u32, height: u32) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(at).expect("relative path"),
        file_size: size,
        mime_type: mime_type.to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(width, height),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

const MIB: u64 = 1 << 20;

#[test]
fn the_setting_is_stored_and_read_back() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(
        store.photo_rescaling().expect("read"),
        PhotoRescaling::default()
    );
    for (encoding, (long_edge, stored), (quality, stored_quality)) in [
        (PhotoEncoding::Jpeg, (2048, 2048), (75, 75)),
        (PhotoEncoding::JpegXl, (8192, 8192), (99, 99)),
        // Off the steps and out of the range: the nearest.
        (PhotoEncoding::JpegXlLossless, (5000, 5120), (100, 99)),
        (PhotoEncoding::Jpeg, (100_000, 8192), (10, 70)),
    ] {
        store
            .set_photo_rescaling(PhotoRescaling {
                encoding,
                long_edge,
                quality,
            })
            .expect("store");
        assert_eq!(
            store.photo_rescaling().expect("read"),
            PhotoRescaling {
                encoding,
                long_edge: stored,
                quality: stored_quality,
            }
        );
    }
}

#[test]
fn heavy_pictures_are_listed_largest_first_by_the_domains_rule() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut items = vec![
        // Uncompressed scans, 3 bytes a pixel.
        photo("scan.tif", "image/tiff", 3 * 3000 * 2000, 3000, 2000),
        photo("scan.bmp", "image/bmp", 3 * 2000 * 1000, 2000, 1000),
        // Compressed, within 4,096 px.
        photo("lzw.tif", "image/tiff", 3000 * 2000 / 2, 3000, 2000),
        // Compressed, beyond 4,096 px.
        photo("large.tif", "image/tiff", 8000 * 6000 / 2, 8000, 6000),
        // A JPEG beyond 4,096 px, and one within.
        photo("large.jpg", "image/jpeg", 20 * MIB, 8000, 6000),
        photo("phone.jpg", "image/jpeg", 5 * MIB, 4000, 3000),
        // Dense, but too small to bother.
        photo("tiny.bmp", "image/bmp", 3 * 300 * 300, 300, 300),
        // Another format.
        photo("huge.png", "image/png", 300 * MIB, 9000, 9000),
        // In the Trash.
        photo("gone.tif", "image/tiff", 3 * 3000 * 2000, 3000, 2000),
        // Its size unknown.
        photo("unread.tif", "image/tiff", 50 * MIB, 1, 1),
    ];
    items[8].trashed_at_unix = Some(1);
    items[9].pixel_size = None;
    let mut video = photo("film.mp4", "video/mp4", 500 * MIB, 8000, 6000);
    video.kind = MediaKind::Video;
    items.push(video);
    let ids = store.insert_items(&items).expect("insert");

    let listed = |encoding| {
        let rescaling = PhotoRescaling {
            encoding,
            long_edge: 4096,
            quality: 90,
        };
        let pictures = store.heavy_pictures(rescaling).expect("heavy");
        // The domain's rule agrees, item by item.
        for (item, id) in items.iter().zip(&ids) {
            let expected = item.kind == MediaKind::Photo
                && item.trashed_at_unix.is_none()
                && item.pixel_size.is_some_and(|size| {
                    rescaling.is_heavy(&item.mime_type, item.file_size, size.width(), size.height())
                });
            assert_eq!(
                pictures.iter().any(|picture| picture.id == *id),
                expected,
                "{:?} in {encoding:?}",
                item.path
            );
            // One item at a time, the same.
            assert_eq!(
                store.heavy_picture(rescaling, *id).expect("heavy").as_ref(),
                pictures.iter().find(|picture| picture.id == *id),
            );
        }
        pictures
            .into_iter()
            .map(|picture| picture.path.as_path().display().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed(PhotoEncoding::JpegXlLossless),
        ["scan.tif", "scan.bmp"]
    );
    assert_eq!(
        listed(PhotoEncoding::Jpeg),
        ["large.tif", "large.jpg", "scan.tif", "scan.bmp"]
    );
    assert_eq!(
        listed(PhotoEncoding::JpegXl),
        ["large.tif", "large.jpg", "scan.tif", "scan.bmp"]
    );
}
