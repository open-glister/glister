// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::metadata::{CaptureModes, ImageFormat, Orientation, PhotoMetadata};
use crate::synthetic;

fn photo(path: &Path, width: u16, height: u16, orientation: Orientation) {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: u32::from(width),
        height: u32::from(height),
        orientation,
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
    // Left half red, right half blue, to check the orientation.
    let pixels: Vec<u8> = (0..usize::from(width) * usize::from(height))
        .flat_map(|index| {
            if index % usize::from(width) < usize::from(width) / 2 {
                [220, 20, 20]
            } else {
                [20, 20, 220]
            }
        })
        .collect();
    let bytes = synthetic::jpeg(&pixels, width, height, &metadata, None).expect("encode");
    std::fs::write(path, bytes).expect("write photo");
}

fn config(renderers: usize, queue_capacity: usize) -> PoolConfig {
    PoolConfig {
        readers: 1,
        renderers,
        queue_capacity,
        result_capacity: 8,
    }
}

fn receive(results: &async_channel::Receiver<ThumbnailResult>) -> ThumbnailResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(result) = results.try_recv() {
            return result;
        }
        assert!(Instant::now() < deadline, "no thumbnail result within 30 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn renders_oriented_then_reads_back_from_the_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = dir.path().join("photo.jpg");
    photo(&source, 640, 480, Orientation::Rotate90);
    let cache = ThumbnailCache::new(dir.path().join("cache"));
    let (pool, results) = ThumbnailPool::new(cache.clone(), config(1, 16));

    let ticket = pool.request("photo", &source, MediaKind::Photo, 1000);
    let result = receive(&results);
    assert_eq!((result.id, result.key.as_str()), (ticket.id(), "photo"));
    let image = result.outcome.expect("thumbnail");
    // 640 × 480 stored, displayed portrait, short edge 448.
    assert_eq!((image.width, image.height), (448, 597));
    // Rotated a quarter turn clockwise: the red left half is now on top.
    let top = &image.pixels[..3];
    let bottom = &image.pixels[image.pixels.len() - 4..image.pixels.len() - 1];
    assert!(top[0] > 150 && top[2] < 100, "top {top:?}");
    assert!(bottom[2] > 150 && bottom[0] < 100, "bottom {bottom:?}");
    let first_id = ticket.id();
    drop(ticket);

    let fingerprint = SourceFingerprint::of(&source).expect("stat");
    assert!(
        cache.load("photo", fingerprint).is_some(),
        "stored in the cache"
    );

    // A warm read, downscaled to the requested tile size. Same key, new
    // request: its own id tells its result from any stale one.
    let ticket = pool.request("photo", &source, MediaKind::Photo, 100);
    assert_ne!(ticket.id(), first_id);
    let result = receive(&results);
    assert_eq!(result.id, ticket.id());
    let image = result.outcome.expect("thumbnail");
    assert_eq!((image.width, image.height), (100, 133));
}

#[test]
fn renders_shotwell_edits_and_again_when_they_change() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = dir.path().join("photo.jpg");
    // The file says Rotate90; Shotwell's orientation wins for its edits.
    photo(&source, 640, 480, Orientation::Rotate90);
    let cache = ThumbnailCache::new(dir.path().join("cache"));
    let (pool, results) = ThumbnailPool::new(cache.clone(), config(1, 16));
    let thumbnail = |edited: Option<Edited>| {
        let ticket = match edited {
            Some(edited) => pool.request_edited("photo", &source, Arc::new(edited), 1000),
            None => pool.request("photo", &source, MediaKind::Photo, 1000),
        };
        let result = receive(&results);
        assert_eq!(result.id, ticket.id());
        result.outcome.expect("thumbnail")
    };
    let crop = glister_edits::Edits {
        crop: Some(glister_edits::CropBox::new(0, 0, 319, 479)),
        ..glister_edits::Edits::default()
    };
    let cropped = Edited::new(crop.clone(), Orientation::Rotate270).expect("edits");
    assert_eq!(cropped.displayed_size(640, 480), (480, 320));

    // The stored pixels' red left half, turned a quarter counter-clockwise.
    let image = thumbnail(Some(cropped.clone()));
    assert_eq!((image.width, image.height), (480, 320));
    assert!(
        image
            .pixels
            .chunks_exact(4)
            .all(|p| p[0] > 150 && p[2] < 100),
        "all red"
    );
    // Cached with the edits' digest, and read back with the same edits.
    let stored = SourceFingerprint {
        edits: Some(cropped.digest()),
        ..SourceFingerprint::of(&source).expect("stat")
    };
    assert!(cache.load("photo", stored).is_some());
    let again = thumbnail(Some(cropped));
    assert_eq!((again.width, again.height), (480, 320));

    // Other edits: rendered again, now grey.
    let grey = Edited::new(
        glister_edits::Edits {
            adjustments: Some(glister_edits::Adjustments {
                saturation: -1.0,
                ..glister_edits::Adjustments::default()
            }),
            ..crop
        },
        Orientation::Rotate270,
    )
    .expect("edits");
    let image = thumbnail(Some(grey));
    assert_eq!((image.width, image.height), (480, 320));
    let pixel = &image.pixels[4 * 1000..4 * 1000 + 3];
    assert!(pixel[0].abs_diff(pixel[2]) < 3, "grey {pixel:?}");

    // No edits any more: the original, oriented by its file.
    let image = thumbnail(None);
    assert_eq!((image.width, image.height), (448, 597));
    assert!(Edited::new(glister_edits::Edits::default(), Orientation::Normal).is_none());
}

#[test]
fn dropped_tickets_get_no_result() {
    let dir = tempfile::tempdir().expect("temp dir");
    let source = dir.path().join("photo.jpg");
    photo(&source, 320, 240, Orientation::Normal);
    let cache = ThumbnailCache::new(dir.path().join("cache"));
    let (pool, results) = ThumbnailPool::new(cache, config(1, 64));

    for index in 0..20 {
        drop(pool.request(format!("gone-{index}"), &source, MediaKind::Photo, 100));
    }
    let _kept = pool.request("kept", &source, MediaKind::Photo, 100);
    // FIFO stages: everything requested before "kept" was handled first.
    assert_eq!(receive(&results).key, "kept");
    drop(pool);
    assert!(results.try_recv().is_err(), "no other result");
}

#[test]
fn missing_and_undecodable_sources_report_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let garbage = dir.path().join("garbage.jpg");
    std::fs::write(&garbage, b"\xFF\xD8\xFF not really a JPEG").expect("write");
    let cache = ThumbnailCache::new(dir.path().join("cache"));
    let (pool, results) = ThumbnailPool::new(cache, config(1, 16));

    let _missing = pool.request(
        "missing",
        dir.path().join("nope.jpg"),
        MediaKind::Photo,
        100,
    );
    let result = receive(&results);
    assert!(
        matches!(result.outcome, Err(ThumbnailError::Io(_))),
        "{result:?}"
    );

    let _garbage = pool.request("garbage", &garbage, MediaKind::Photo, 100);
    let result = receive(&results);
    assert!(
        matches!(result.outcome, Err(ThumbnailError::Decode(_))),
        "{result:?}"
    );
}

/// The stage queues stay bounded: cancelled entries go first, then the
/// oldest live one.
#[test]
fn full_queues_drop_cancelled_then_oldest() {
    let (sender, _receiver) = async_channel::bounded(1);
    let shared = Shared {
        queues: Mutex::new(Queues::default()),
        read_ready: Condvar::new(),
        render_ready: Condvar::new(),
        queue_capacity: 3,
        next_id: AtomicU64::new(0),
        cache: ThumbnailCache::new(PathBuf::from("/nonexistent")),
        results: sender,
    };
    let request = |key: &str| {
        Arc::new(Request {
            id: 0,
            key: key.to_owned(),
            source: PathBuf::new(),
            kind: MediaKind::Photo,
            size: 1,
            edited: None,
            cancellable: gio::Cancellable::new(),
        })
    };
    let keys = |shared: &Shared| -> Vec<String> {
        shared
            .lock()
            .read
            .iter()
            .map(|request| request.key.clone())
            .collect()
    };

    let (a, b, c) = (request("a"), request("b"), request("c"));
    for request in [&a, &b, &c] {
        shared.enqueue(Stage::Read, Arc::clone(request));
    }
    b.cancellable.cancel();
    shared.enqueue(Stage::Read, request("d"));
    assert_eq!(keys(&shared), ["a", "c", "d"]);
    shared.enqueue(Stage::Read, request("e"));
    assert_eq!(keys(&shared), ["c", "d", "e"]);
}

#[test]
fn video_poster_frame() {
    gstreamer::init().expect("GStreamer");
    let dir = tempfile::tempdir().expect("temp dir");
    let source = dir.path().join("clip.avi");
    let pipeline = gstreamer::parse::launch(&format!(
        "videotestsrc num-buffers=30 pattern=smpte ! \
         video/x-raw,width=320,height=240,framerate=15/1 ! jpegenc ! avimux ! \
         filesink location=\"{}\"",
        source.display()
    ))
    .expect("pipeline");
    gstreamer::prelude::ElementExt::set_state(&pipeline, gstreamer::State::Playing).expect("play");
    let bus = gstreamer::prelude::ElementExt::bus(&pipeline).expect("bus");
    bus.timed_pop_filtered(
        gstreamer::ClockTime::from_seconds(30),
        &[gstreamer::MessageType::Eos, gstreamer::MessageType::Error],
    )
    .expect("encoded");
    gstreamer::prelude::ElementExt::set_state(&pipeline, gstreamer::State::Null).expect("stop");

    let cache = ThumbnailCache::new(dir.path().join("cache"));
    let (pool, results) = ThumbnailPool::new(cache, config(1, 16));
    let _ticket = pool.request("clip", &source, MediaKind::Video, 1000);
    let image = receive(&results).outcome.expect("poster");
    assert_eq!((image.width, image.height), (320, 240));
    // SMPTE bars: the top-left bar is light grey, not black.
    assert!(
        image.pixels[..3].iter().all(|&channel| channel > 120),
        "{:?}",
        &image.pixels[..3]
    );
}
