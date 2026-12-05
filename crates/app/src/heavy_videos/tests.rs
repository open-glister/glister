// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Re-encoding heavy videos in a library in a temporary folder, with
//! synthetic clips: only the selected items change, their originals wait
//! in the Trash, and what cannot be re-encoded is kept and said. The
//! clips are small; the library records them as long 1080p videos, so
//! the store's rule lists them, and the size gate asks only for a
//! smaller file. HEVC is made on the processor (`libx265`), so these
//! tests need no GPU.

use std::{cell::RefCell, fs, io, path::PathBuf, sync::atomic::Ordering, time::Duration};

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath};
use glister_media::synthetic::{Clip, video_clip};

use super::*;
use crate::{
    folder_import::{Disk, set_library_folder},
    heavy::FREE_SPACE_MARGIN,
    organise::files,
};

const CLIPS: [&str; 3] = ["2020/a.mp4", "2020/b.mp4", "2020/c.mov"];

/// Small clips pass: what these tests check is the job, not the plan's
/// thresholds.
const ANY_SAVING: SizeGate = SizeGate {
    min_saving: 0,
    max_ratio: 0.9,
};

fn software(_: VideoCodec) -> Encoder {
    Encoder::X265
}

/// A clip's item, recorded as two minutes of 1080p in 400 MB: heavy.
/// Whether `path` is a QuickTime file.
fn quicktime(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mov"))
}

fn item(path: &str) -> MediaItem {
    let quicktime = quicktime(path);
    MediaItem {
        kind: MediaKind::Video,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 400_000_000,
        mime_type: if quicktime {
            "video/quicktime"
        } else {
            "video/mp4"
        }
        .to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(1920, 1080),
        orientation: Orientation::Normal,
        video_duration: Some(Duration::from_mins(2)),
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
            // QuickTime with uncompressed sound, as cameras write.
            let quicktime = quicktime(path);
            let clip = Clip {
                pcm: quicktime,
                muxer: if quicktime { "qtmux" } else { "mp4mux" },
                ..Clip::default()
            };
            video_clip(&root.join(path), &clip).expect("clip");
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
        self.dir.path().join("reencode")
    }

    /// Re-encodes `items`, cancelled once `cancel_at` says so of a step;
    /// returns the report and every step heard.
    fn shrink(
        &self,
        items: &[MediaItemId],
        disk: &dyn Storage,
        size_gate: SizeGate,
        cancel_at: &dyn Fn(Progress) -> bool,
    ) -> (Report, Vec<Progress>) {
        let cancel = AtomicBool::new(false);
        let steps = RefCell::new(Vec::new());
        let report = shrink(
            &self.library,
            &files::Disk,
            disk,
            &self.cache,
            items,
            &self.work_dir(),
            Encoding {
                encoder: &software,
                size_gate,
            },
            &cancel,
            &|progress| {
                steps.borrow_mut().push(progress);
                if cancel_at(progress) {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .expect("the job runs");
        let total = items.len();
        let steps = steps.into_inner();
        assert_eq!(
            steps.last(),
            Some(&Progress {
                done: total,
                total,
                within: 0
            })
        );
        (report, steps)
    }

    fn item(&self, id: MediaItemId) -> MediaItem {
        self.library
            .run(move |opened| opened.store.item(id))
            .recv_blocking()
            .expect("library")
            .expect("item")
            .expect("an item")
    }

    fn path(&self, id: MediaItemId) -> String {
        self.item(id).path.as_path().to_string_lossy().into_owned()
    }

    /// Every clip is its item's file still, out of the Trash, untouched.
    fn assert_unchanged(&self, originals: &[Vec<u8>]) {
        for ((id, path), bytes) in self.clips.iter().zip(CLIPS).zip(originals) {
            assert_eq!(self.path(*id), path);
            assert!(self.item(*id).trashed_at_unix.is_none());
            assert_eq!(&fs::read(self.root.join(path)).expect("clip"), bytes);
        }
    }

    fn originals(&self) -> Vec<Vec<u8>> {
        CLIPS
            .iter()
            .map(|path| fs::read(self.root.join(path)).expect("clip"))
            .collect()
    }

    /// The working folder is empty.
    fn assert_clean(&self) {
        let left: Vec<_> = fs::read_dir(self.work_dir())
            .expect("working folder")
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

/// A disk with only so many bytes free.
struct Small(u64);

impl Storage for Small {
    fn available(&self, _folder: &Path) -> io::Result<u64> {
        Ok(self.0)
    }

    fn write(&self, file: &mut fs::File, bytes: &[u8]) -> io::Result<()> {
        io::Write::write_all(file, bytes)
    }
}

fn never(_: Progress) -> bool {
    false
}

#[test]
fn only_the_selected_videos_are_replaced_and_their_originals_go_to_the_trash() {
    let fixture = Fixture::new();
    let [a, b, c] = [fixture.clips[0], fixture.clips[1], fixture.clips[2]];
    let untouched = fs::read(fixture.root.join(CLIPS[1])).expect("b");

    let (report, steps) = fixture.shrink(&[a, c], &Disk, ANY_SAVING, &never);

    assert!(report.kept.is_empty(), "{:?}", report.kept);
    assert!(report.too_small.is_empty());
    assert!(!report.cancelled);
    assert_eq!(
        report
            .replaced
            .iter()
            .map(|(item, _)| *item)
            .collect::<Vec<_>>(),
        [a, c]
    );
    assert!(report.saved > 0);
    // Each video's own progress was heard as it went, forward only.
    for done in 0..2 {
        let within: Vec<u16> = steps
            .iter()
            .filter(|step| step.done == done)
            .map(|step| step.within)
            .collect();
        assert!(
            within.windows(2).all(|pair| pair[0] <= pair[1]),
            "{within:?}"
        );
        assert_eq!(within.last(), Some(&1000));
    }
    for ((item, original), (path, mime_type)) in report
        .replaced
        .iter()
        .zip([(CLIPS[0], "video/mp4"), (CLIPS[2], "video/quicktime")])
    {
        // The item holds the new file now, in the original's container:
        // MP4, or QuickTime for the uncompressed sound MP4 does not keep.
        let new = fixture.item(*item);
        assert_ne!(new.path.as_path().to_string_lossy(), path);
        assert_eq!(new.mime_type, mime_type);
        assert!(new.file_size < 400_000_000);
        assert_eq!(
            new.video_duration.map(|duration| duration.as_secs()),
            Some(2)
        );
        assert!(fixture.root.join(new.path.as_path()).is_file());
        // Its original waits in the Trash, where it was.
        let trashed = fixture.item(*original);
        assert!(trashed.trashed_at_unix.is_some());
        assert_eq!(trashed.path.as_path().to_string_lossy(), path);
        assert!(fixture.root.join(path).is_file());
    }
    // The video not selected did not change.
    assert_eq!(fixture.path(b), CLIPS[1]);
    assert_eq!(fs::read(fixture.root.join(CLIPS[1])).expect("b"), untouched);
    assert!(fixture.item(b).trashed_at_unix.is_none());
    fixture.assert_clean();

    // Re-encoded, they are no longer heavy: a second run keeps them.
    let (again, _) = fixture.shrink(&[a], &Disk, ANY_SAVING, &never);
    assert_eq!(again.kept, [(a, NO_LONGER_HEAVY.to_owned())]);
    assert!(again.replaced.is_empty());
}

#[test]
fn too_little_saved_without_room_or_cancelled_nothing_changes() {
    let fixture = Fixture::new();
    let originals = fixture.originals();
    let a = fixture.clips[0];

    // The plan's gate: a clip of a few hundred kilobytes saves no 100 MB.
    let (report, _) = fixture.shrink(&[a], &Disk, SizeGate::PLAN, &never);
    assert_eq!(report.too_small, [a]);
    assert!(report.replaced.is_empty());

    let (report, _) = fixture.shrink(&[a], &Small(FREE_SPACE_MARGIN), ANY_SAVING, &never);
    assert_eq!(report.kept.len(), 1);
    assert!(
        report.kept[0].1.contains("not enough free space"),
        "{report:?}"
    );

    // Cancelled before the first video, then in the middle of one.
    let (report, _) = fixture.shrink(&[a], &Disk, ANY_SAVING, &|_| true);
    assert!(report.cancelled);
    assert!(report.replaced.is_empty());
    let (report, steps) = fixture.shrink(&fixture.clips, &Disk, ANY_SAVING, &|progress| {
        progress.within > 0
    });
    assert!(report.cancelled, "{report:?}");
    assert!(report.replaced.is_empty());
    assert!(steps.iter().all(|step| step.done == 0 || step.done == 3));

    fixture.assert_unchanged(&originals);
    fixture.assert_clean();
}

#[test]
fn what_a_crash_left_in_the_working_folder_is_removed() {
    let fixture = Fixture::new();
    let work = fixture.work_dir();
    fs::create_dir_all(&work).expect("working folder");
    fs::write(work.join(format!("{TEMPORARY_PREFIX}left.mp4")), b"left").expect("left");

    let (report, _) = fixture.shrink(&[], &Disk, ANY_SAVING, &never);
    assert_eq!(report, Report::default());
    fixture.assert_clean();
}

#[test]
fn a_result_gstreamer_cannot_read_at_its_size_is_skipped() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let clip = dir.path().join("clip.mp4");
    video_clip(&clip, &Clip::default()).expect("clip");
    assert_eq!(readable(&clip, (320, 240)), Ok(()));
    let wrong = readable(&clip, (640, 480));
    assert!(
        wrong.as_ref().is_err_and(|why| why.contains("320 × 240")),
        "{wrong:?}"
    );
    // Its movie box cut off: no stream GStreamer can read.
    let bytes = fs::read(&clip).expect("clip");
    let cut = dir.path().join("cut.mp4");
    fs::write(&cut, &bytes[..bytes.len() / 2]).expect("cut");
    let unreadable = readable(&cut, (320, 240));
    assert!(
        unreadable
            .as_ref()
            .is_err_and(|why| why.starts_with("skipped:")),
        "{unreadable:?}"
    );
}
