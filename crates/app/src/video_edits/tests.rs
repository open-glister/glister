// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Turning and trimming videos in a library in a temporary folder, with
//! synthetic clips: each video asked for holds its edited copy, its
//! original waits in the Trash, and what cannot be edited is kept and
//! said.

use std::{fs, path::PathBuf, sync::atomic::AtomicBool, time::Duration};

use glister_domain::{
    CaptureFacts, MediaItem, Orientation, PixelSize, QuarterTurn, VideoRescaling,
};
use glister_media::synthetic::{Clip, video_clip};

use super::*;
use crate::{
    folder_import::{Disk, set_library_folder},
    organise::files,
};

const CLIPS: [&str; 3] = ["2020/a.mp4", "2020/b.mov", "2020/c.mkv"];

fn item(path: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Video,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 1_000_000,
        mime_type: "video/mp4".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(320, 240),
        orientation: Orientation::Normal,
        video_duration: Some(Duration::from_secs(1)),
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    library: Library,
    cache: ThumbnailCache,
    clips: Vec<MediaItemId>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        fs::create_dir_all(root.join("2020")).expect("library folder");
        let root = root.canonicalize().expect("canonical");
        for path in CLIPS {
            let muxer = if Path::new(path)
                .extension()
                .is_some_and(|extension| extension == "mov")
            {
                "qtmux"
            } else {
                "mp4mux"
            };
            video_clip(
                &root.join(path),
                &Clip {
                    frames: 90,
                    muxer,
                    ..Clip::default()
                },
            )
            .expect("clip");
        }
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        let clips = library
            .run(|opened| opened.store.insert_items(&CLIPS.map(item)))
            .recv_blocking()
            .expect("library")
            .expect("insert");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        Self {
            dir,
            root,
            library,
            cache,
            clips,
        }
    }

    fn work_dir(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn turn(&self, items: &[MediaItemId], way: QuarterTurn) -> Report {
        self.edit(items, &Edit::Turn(way), None)
    }

    fn edit(&self, items: &[MediaItemId], what: &Edit, chosen_on: Option<&Path>) -> Report {
        edit(
            &self.library,
            &files::Disk,
            &Disk,
            &self.cache,
            items,
            what,
            chosen_on,
            &self.work_dir(),
            &AtomicBool::new(false),
            &|_| {},
        )
        .expect("the job runs")
    }

    fn item(&self, id: MediaItemId) -> MediaItem {
        self.library
            .run(move |opened| opened.store.item(id))
            .recv_blocking()
            .expect("library")
            .expect("item")
            .expect("an item")
    }
}

#[test]
fn each_video_asked_for_holds_its_turned_copy_and_its_original_waits_in_the_trash() {
    let fixture = Fixture::new();
    let [a, b, c] = [fixture.clips[0], fixture.clips[1], fixture.clips[2]];
    let originals: Vec<Vec<u8>> = CLIPS
        .iter()
        .map(|path| fs::read(fixture.root.join(path)).expect("clip"))
        .collect();

    let report = fixture.turn(&[a, b, c], QuarterTurn::Clockwise);

    assert_eq!(
        report
            .replaced
            .iter()
            .map(|(item, _)| *item)
            .collect::<Vec<_>>(),
        [a, b]
    );
    assert_eq!(report.saved, 0);
    // Matroska has no display matrix to turn.
    assert_eq!(report.kept.len(), 1);
    assert_eq!(report.kept[0].0, c);
    assert!(
        report.kept[0].1.contains("MP4 and QuickTime"),
        "{:?}",
        report.kept
    );
    for ((item, original), (path, bytes)) in
        report.replaced.iter().zip(CLIPS.iter().zip(&originals))
    {
        let turned = fixture.item(*item);
        assert_eq!(turned.orientation, Orientation::Rotate90);
        assert_ne!(turned.path.as_path().to_string_lossy(), *path);
        assert_eq!(
            fs::metadata(turned.path.resolve(&fixture.root))
                .expect("new file")
                .len(),
            bytes.len() as u64
        );
        // The original, untouched, is an item of its own in the Trash.
        let trashed = fixture.item(*original);
        assert!(trashed.trashed_at_unix.is_some());
        assert_eq!(trashed.path.as_path().to_string_lossy(), *path);
        assert_eq!(&fs::read(fixture.root.join(path)).expect("original"), bytes);
    }
    // Kept as it was.
    assert_eq!(fixture.item(c).path.as_path().to_string_lossy(), CLIPS[2]);
    assert_eq!(
        fs::read(fixture.root.join(CLIPS[2])).expect("c"),
        originals[2]
    );
    let left: Vec<_> = fs::read_dir(fixture.work_dir()).expect("work").collect();
    assert!(left.is_empty(), "{left:?}");

    // Turned again, from its new file.
    let again = fixture.turn(&[a], QuarterTurn::Clockwise);
    assert_eq!(again.replaced.len(), 1);
    assert_eq!(fixture.item(a).orientation, Orientation::Rotate180);
}

#[test]
fn what_is_no_longer_a_video_out_of_the_trash_is_kept() {
    let fixture = Fixture::new();
    let a = fixture.clips[0];
    let first = fixture.turn(&[a], QuarterTurn::Clockwise);
    let (_, original) = first.replaced[0];

    // The original, now in the Trash.
    let report = fixture.turn(&[original], QuarterTurn::Clockwise);
    assert!(report.replaced.is_empty());
    assert_eq!(report.kept.len(), 1);
    assert!(fixture.item(original).trashed_at_unix.is_some());
}

#[test]
fn a_trimmed_video_plays_as_long_as_its_kept_part() {
    let fixture = Fixture::new();
    let a = fixture.clips[0];
    let trim = Edit::Trim {
        kept: Duration::from_millis(1200)..Duration::from_millis(1800),
        rescaling: VideoRescaling::default(),
    };
    let file = fixture.root.join(CLIPS[0]);
    let report = fixture.edit(&[a], &trim, Some(&file));
    assert_eq!(report.replaced.len(), 1, "{:?}", report.kept);
    // From the keyframe at one second to the one at two.
    let duration = fixture.item(a).video_duration.expect("duration");
    assert!(
        duration.abs_diff(Duration::from_secs(1)) < Duration::from_millis(100),
        "{duration:?}"
    );
    let (_, original) = report.replaced[0];
    assert!(fixture.item(original).trashed_at_unix.is_some());

    // Chosen again on the file it held before: its times do not hold for
    // the new one.
    let again = fixture.edit(&[a], &trim, Some(&file));
    assert!(again.replaced.is_empty());
    assert!(
        again.kept[0].1.contains("changed since"),
        "{:?}",
        again.kept
    );
}
