// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Shrinking heavy pictures in a library in a temporary folder, with
//! synthetic scans: only the selected items change, their originals wait
//! in the Trash, and what cannot be shrunk is kept and said.

use std::{fs, io, path::PathBuf};

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath};
use glister_media::{
    metadata::{self, CaptureModes, ImageFormat, PhotoMetadata},
    synthetic,
};

use super::*;
use crate::{
    folder_import::{Disk, set_library_folder},
    organise::files,
};

const SIDE: (u32, u32) = (320, 240);
const SCANS: [&str; 3] = ["2020/a.tif", "2020/b.tif", "2020/c.tif"];

/// A scan: a smooth picture with a faint grain, in a Deflate TIFF.
fn scan(shade: u8) -> Vec<u8> {
    scan_stored(shade, metadata::Orientation::Normal)
}

/// [`scan`], its file saying how its pixels are turned.
fn scan_stored(shade: u8, orientation: metadata::Orientation) -> Vec<u8> {
    let (width, height) = SIDE;
    let mut seed = 0x9E37_79B9_u32 ^ u32::from(shade);
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            for base in [x * 200 / width, y * 200 / height, u32::from(shade)] {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                rgb.push((base + seed % 4) as u8);
            }
        }
    }
    let metadata = PhotoMetadata {
        format: ImageFormat::Tiff,
        width,
        height,
        orientation,
        captured: None,
        camera_make: Some("Glister Scanners".to_owned()),
        camera_model: None,
        lens: None,
        f_number: None,
        exposure_time: None,
        iso: None,
        focal_length_mm: None,
        focal_length_35mm: None,
        gps: None,
        title: Some("A scan".to_owned()),
        comment: None,
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    synthetic::tiff(&rgb, width, height, &metadata).expect("tiff")
}

/// A scan's item, recorded as an uncompressed 2 MiB TIFF: heavy.
fn item(path: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 2 << 20,
        mime_type: "image/tiff".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(SIDE.0, SIDE.1),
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

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    library: Library,
    cache: ThumbnailCache,
    scans: Vec<MediaItemId>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        fs::create_dir_all(root.join("2020")).expect("library folder");
        let root = root.canonicalize().expect("canonical");
        for (index, path) in SCANS.iter().enumerate() {
            fs::write(root.join(path), scan(40 * index as u8)).expect("scan");
        }
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        let scans = library
            .run(|opened| opened.store.insert_items(&SCANS.map(item)))
            .recv_blocking()
            .expect("library")
            .expect("insert");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        Self {
            dir,
            root,
            library,
            cache,
            scans,
        }
    }

    fn work_dir(&self) -> PathBuf {
        self.dir.path().join("shrink")
    }

    fn shrink(&self, items: &[MediaItemId], disk: &dyn Storage, cancel: bool) -> Report {
        self.shrink_with(items, disk, cancel, &|_| {})
    }

    /// [`Self::shrink`], `meanwhile` told each step as it is reached.
    fn shrink_with(
        &self,
        items: &[MediaItemId],
        disk: &dyn Storage,
        cancel: bool,
        meanwhile: &dyn Fn(Progress),
    ) -> Report {
        let cancel = AtomicBool::new(cancel);
        let steps = std::cell::RefCell::new(Vec::new());
        let report = shrink(
            &self.library,
            &files::Disk,
            disk,
            &self.cache,
            items,
            &self.work_dir(),
            &cancel,
            &|progress| {
                steps.borrow_mut().push(progress);
                meanwhile(progress);
            },
        )
        .expect("the job runs");
        let total = items.len();
        assert_eq!(
            steps.borrow().last(),
            Some(&Progress {
                done: total,
                total,
                within: 0
            })
        );
        report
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

#[test]
fn only_the_selected_pictures_are_replaced_and_their_originals_go_to_the_trash() {
    let fixture = Fixture::new();
    let [a, b, c] = [fixture.scans[0], fixture.scans[1], fixture.scans[2]];
    let untouched = fs::read(fixture.root.join(SCANS[1])).expect("b");

    let report = fixture.shrink(&[a, c], &Disk, false);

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
    for ((item, original), path) in report.replaced.iter().zip([SCANS[0], SCANS[2]]) {
        // The item holds the smaller file now, lossless JPEG XL by default.
        let new = fixture.path(*item);
        assert_eq!(new, path.replace(".tif", ".jxl"));
        assert!(fixture.root.join(&new).is_file());
        assert_eq!(fixture.item(*item).mime_type, "image/jxl");
        // Its original waits in the Trash, where it was.
        let trashed = fixture.item(*original);
        assert!(trashed.trashed_at_unix.is_some());
        assert_eq!(trashed.path.as_path().to_string_lossy(), path);
        assert!(fixture.root.join(path).is_file());
    }
    // The picture not selected did not change.
    assert_eq!(fixture.path(b), SCANS[1]);
    assert_eq!(fs::read(fixture.root.join(SCANS[1])).expect("b"), untouched);
    assert!(fixture.item(b).trashed_at_unix.is_none());
    fixture.assert_clean();

    // Shrunk, they are no longer heavy: a second run keeps them.
    let again = fixture.shrink(&[a], &Disk, false);
    assert_eq!(again.kept, [(a, NO_LONGER_HEAVY.to_owned())]);
    assert!(again.replaced.is_empty());
}

#[test]
fn a_shrunk_picture_keeps_its_edits_and_so_does_its_original() {
    let fixture = Fixture::new();
    let a = fixture.scans[0];
    let crop = glister_edits::Edits {
        crop: Some(glister_edits::CropBox::new(10, 20, 199, 149)),
        ..Default::default()
    }
    .to_text();
    let edits = |item: MediaItemId| {
        fixture
            .library
            .run(move |opened| opened.store.edited_photo(item))
            .recv_blocking()
            .expect("library")
            .expect("edits")
            .map(|photo| photo.transformations)
    };
    {
        let crop = crop.clone();
        fixture
            .library
            .run(move |opened| opened.store.set_edits(a, &crop, Orientation::Normal))
            .recv_blocking()
            .expect("library")
            .expect("edited");
    }

    let report = fixture.shrink(&[a], &Disk, false);

    assert_eq!(report.replaced.len(), 1, "{report:?}");
    let (item, original) = report.replaced[0];
    assert_eq!(edits(item), Some(crop.clone()));
    assert_eq!(edits(original), Some(crop));
}

#[test]
fn a_picture_stored_turned_is_shrunk_upright_with_its_edits_and_rotation() {
    let fixture = Fixture::new();
    let a = fixture.scans[0];
    // Its file says a quarter turn, as the library read it; the user
    // cropped it, then turned it a quarter more.
    fs::write(
        fixture.root.join(SCANS[0]),
        scan_stored(0, metadata::Orientation::Rotate90),
    )
    .expect("scan");
    let crop = glister_edits::Edits {
        crop: Some(glister_edits::CropBox::new(10, 20, 199, 149)),
        ..Default::default()
    }
    .to_text();
    fixture
        .library
        .run(move |opened| {
            opened.store.set_edits(a, &crop, Orientation::Rotate90)?;
            opened
                .store
                .rotate(&[a], glister_domain::QuarterTurn::Clockwise, &[])?;
            opened.store.set_photo_rescaling(PhotoRescaling {
                encoding: PhotoEncoding::JpegXl,
                ..PhotoRescaling::default()
            })
        })
        .recv_blocking()
        .expect("library")
        .expect("prepared");
    assert_eq!(fixture.item(a).orientation, Orientation::Rotate180);

    let report = fixture.shrink(&[a], &Disk, false);

    // JPEG XL holds the picture upright: the file's quarter turn is in
    // its pixels, the user's is left to make, and the crop keeps the
    // same part of the picture.
    assert_eq!(report.replaced.len(), 1, "{report:?}");
    let item = fixture.item(a);
    assert_eq!(item.mime_type, "image/jxl");
    assert_eq!(item.pixel_size, PixelSize::new(SIDE.1, SIDE.0));
    assert_eq!(item.orientation, Orientation::Rotate90);
    let edits = fixture
        .library
        .run(move |opened| opened.store.edited_photo(a))
        .recv_blocking()
        .expect("library")
        .expect("edits")
        .expect("edited");
    assert_eq!(
        glister_edits::Edits::from_text(&edits.transformations).crop,
        Some(glister_edits::CropBox::new(90, 10, 219, 199))
    );

    // Undone, it is shown as before, with its file's own edits.
    let (_, original) = report.replaced[0];
    replace::put_back(&fixture.library, &files::Disk, &fixture.cache, original).expect("put back");
    let item = fixture.item(a);
    assert_eq!(item.mime_type, "image/tiff");
    assert_eq!(item.orientation, Orientation::Rotate180);
    let edits = fixture
        .library
        .run(move |opened| opened.store.edited_photo(a))
        .recv_blocking()
        .expect("library")
        .expect("edits")
        .expect("edited");
    assert_eq!(
        glister_edits::Edits::from_text(&edits.transformations).crop,
        Some(glister_edits::CropBox::new(10, 20, 199, 149))
    );
}

#[test]
fn without_room_or_once_cancelled_nothing_changes() {
    let fixture = Fixture::new();
    let a = fixture.scans[0];

    let report = fixture.shrink(&[a], &Small(FREE_SPACE_MARGIN), false);
    assert_eq!(report.kept.len(), 1);
    assert!(report.kept[0].1.contains("not enough free space"));

    let report = fixture.shrink(&[a], &Disk, true);
    assert!(report.cancelled);
    assert!(report.replaced.is_empty());

    assert_eq!(fixture.path(a), SCANS[0]);
    assert!(fixture.item(a).trashed_at_unix.is_none());
    fixture.assert_clean();
}

#[test]
fn what_a_crash_left_in_the_working_folder_is_removed() {
    let fixture = Fixture::new();
    let work = fixture.work_dir();
    fs::create_dir_all(&work).expect("working folder");
    fs::write(work.join(format!("{TEMPORARY_PREFIX}left.jxl")), b"left").expect("left");

    let report = fixture.shrink(&[], &Disk, false);
    assert_eq!(report, Report::default());
    fixture.assert_clean();
}

#[test]
fn a_file_replaced_meanwhile_is_kept_with_the_new_file() {
    let fixture = Fixture::new();
    let [a, c] = [fixture.scans[0], fixture.scans[2]];
    let chosen = fixture.dir.path().join("chosen.tif");
    let chosen_bytes = scan(200);
    fs::write(&chosen, &chosen_bytes).expect("chosen");

    // The user replaces the first item's file as the job reaches it.
    let report = fixture.shrink_with(&[a, c], &Disk, false, &|progress| {
        if progress.done == 0 {
            replace::replace_file(&fixture.library, &files::Disk, &fixture.cache, a, &chosen)
                .expect("replaced by the user");
        }
    });

    assert_eq!(report.kept, [(a, NO_LONGER_HEAVY.to_owned())]);
    assert_eq!(
        report
            .replaced
            .iter()
            .map(|(item, _)| *item)
            .collect::<Vec<_>>(),
        [c]
    );
    // The user's file stays the item's, untouched, out of the Trash.
    let item = fixture.item(a);
    assert!(item.trashed_at_unix.is_none());
    assert_eq!(item.mime_type, "image/tiff");
    assert_eq!(
        fs::read(fixture.root.join(fixture.path(a))).expect("new file"),
        chosen_bytes
    );

    // A smaller copy made from a file the item no longer has is refused.
    let stale = RelativePath::new(SCANS[0]).expect("relative path");
    let before = fixture.path(a);
    let refused = replace::replace_file_at(
        &fixture.library,
        &files::Disk,
        &fixture.cache,
        a,
        &chosen,
        replace::Picture::Same,
        Some(&stale),
    );
    assert_eq!(refused, Err("Its file changed meanwhile.".to_owned()));
    assert_eq!(fixture.path(a), before);
    fixture.assert_clean();
}
