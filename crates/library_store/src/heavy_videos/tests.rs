// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation};

use super::*;

const MB: u64 = 1_000_000;

/// A video at `at`, `size` bytes, `width × height` and `seconds` long.
fn video(at: &str, size: u64, width: u32, height: u32, seconds: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Video,
        path: RelativePath::new(at).expect("relative path"),
        file_size: size,
        mime_type: "video/mp4".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(width, height),
        orientation: Orientation::Normal,
        video_duration: Some(Duration::from_secs(seconds)),
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

#[test]
fn the_setting_is_stored_and_read_back() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(
        store.video_rescaling().expect("read"),
        VideoRescaling::default()
    );
    for (codec, quality, cap, stored) in [
        (VideoCodec::Av1, 0, Some(720), (0, Some(720))),
        (VideoCodec::Hevc, 9, Some(2160), (9, Some(2160))),
        // Off the settings: the nearest the settings offer.
        (VideoCodec::Av1, 42, Some(1000), (9, None)),
        (VideoCodec::Hevc, 3, None, (3, None)),
    ] {
        store
            .set_video_rescaling(VideoRescaling {
                codec,
                quality,
                max_short_side: cap,
            })
            .expect("store");
        assert_eq!(
            store.video_rescaling().expect("read"),
            VideoRescaling {
                codec,
                quality: stored.0,
                max_short_side: stored.1,
            }
        );
    }
}

#[test]
fn heavy_videos_are_listed_largest_first_by_the_domains_rule() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut items = vec![
        // H.264, 1080p at 17 Mbit/s for 2 minutes: heavy.
        video("h264.mp4", 255 * MB, 1920, 1080, 120),
        // Motion JPEG, VGA at 15 Mbit/s for 3 minutes: heavy.
        video("mjpeg.mov", 337 * MB, 640, 480, 180),
        // HEVC, 1080p at 10 Mbit/s for 10 minutes: not, unless capped.
        video("hevc.mp4", 750 * MB, 1920, 1080, 600),
        // Too small to save 100 MB.
        video("short.mp4", 60 * MB, 1920, 1080, 28),
    ];
    // Heavy, but in the Trash.
    let mut trashed = video("trashed.mp4", 400 * MB, 1920, 1080, 180);
    trashed.trashed_at_unix = Some(1);
    items.push(trashed);
    // Heavy by size, but without a duration.
    let mut unknown = video("unknown.mp4", 400 * MB, 1920, 1080, 0);
    unknown.video_duration = None;
    items.push(unknown);
    let ids = store.insert_items(&items).expect("insert");

    let listed = |store: &LibraryStore, rescaling| -> Vec<MediaItemId> {
        store
            .heavy_videos(rescaling)
            .expect("listed")
            .iter()
            .map(|video| video.id)
            .collect()
    };
    let default = VideoRescaling::default();
    assert_eq!(listed(&store, default), [ids[1], ids[0]]);
    let heavy = store.heavy_videos(default).expect("listed");
    assert_eq!(heavy[1].duration, Duration::from_mins(2));
    assert!(heavy[1].estimated_saving(default) >= MIN_VIDEO_SAVING_BYTES);
    let capped = VideoRescaling {
        max_short_side: Some(720),
        ..default
    };
    assert_eq!(listed(&store, capped), [ids[2], ids[1], ids[0]]);

    // One at a time, by the same rule.
    assert_eq!(
        store.heavy_video(default, ids[0]).expect("read"),
        Some(heavy[1].clone())
    );
    for id in [ids[2], ids[3], ids[4], ids[5]] {
        assert_eq!(store.heavy_video(default, id).expect("read"), None);
    }
    assert!(store.heavy_video(capped, ids[2]).expect("read").is_some());
}
