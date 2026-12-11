// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Replacing a photo's file in a library in a temporary folder, with
//! synthetic pictures: what the item keeps, where each file goes, putting
//! back, the Trash emptying itself, the refusals, and a failure or a crash
//! at every step, after which the library holds the old file or the new.

use std::{
    collections::BTreeMap,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::{AtomicUsize, Ordering},
    time::SystemTime,
};

use glister_domain::{
    Album, AlbumId, CaptureFacts, CaptureTime, LocalDateTime, MediaItem, MediaKind, Orientation,
    PixelSize,
};
use glister_media::{
    metadata::{self, CaptureModes, ImageFormat, PhotoMetadata},
    synthetic,
};
use jiff::{civil::date, tz::Offset};

use super::*;
use crate::{
    folder_import::{set_library_folder, tests::photo},
    library::ALREADY_OPEN,
    organise::{
        files::Disk,
        tests::{Crash, Crashing},
    },
    trash,
};

const ORIGINAL: &str = "2020/a.jpg";
const SIDECAR: &str = "2020/a.jpg.xmp";
const VIDEO: &str = "2020/v.mp4";
/// The user's capture date, which the new file's EXIF date never replaces.
const CAPTURED: (i16, i8, i8) = (2020, 3, 1);

/// An item at `path`, of `kind`, with everything that is the item's own.
fn item(path: &str, kind: MediaKind) -> MediaItem {
    MediaItem {
        kind,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 10,
        mime_type: "image/jpeg".to_owned(),
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(
                Offset::UTC
                    .to_timestamp(date(CAPTURED.0, CAPTURED.1, CAPTURED.2).at(12, 0, 0, 0))
                    .expect("in range")
                    .as_second(),
            ),
            utc_offset: None,
        }),
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(64, 48),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: true,
        hidden: true,
        trashed_at_unix: None,
        title: Some("Title".to_owned()),
        comment: Some("Comment".to_owned()),
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// A 32 × 24 PNG, its pixels all `shade`.
fn png(shade: u8) -> Vec<u8> {
    let metadata = PhotoMetadata {
        format: ImageFormat::Png,
        width: 32,
        height: 24,
        orientation: metadata::Orientation::Normal,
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
    synthetic::png(&vec![shade; 32 * 24 * 3], 32, 24, &metadata).expect("png")
}

/// Every file under `folder`, hidden ones too, with its bytes.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next).expect("list") {
            let path = entry.expect("entry").path();
            if fs::symlink_metadata(&path).expect("metadata").is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(folder).expect("under");
                files.insert(
                    name.to_string_lossy().into_owned(),
                    fs::read(&path).expect("read"),
                );
            }
        }
    }
    files
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("modified")
}

/// A library in a temporary folder holding a photo with a sidecar and a
/// video, and a "card" outside it holding the user's files.
struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    card: PathBuf,
    library: Library,
    cache: ThumbnailCache,
    photo: MediaItemId,
    video: MediaItemId,
    album: AlbumId,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        let card = dir.path().join("card");
        fs::create_dir_all(root.join("2020")).expect("library folder");
        fs::create_dir_all(&card).expect("card");
        let root = root.canonicalize().expect("canonical");
        fs::write(root.join(ORIGINAL), photo((2020, 3, 1), 60)).expect("photo");
        fs::write(root.join(SIDECAR), b"sidecar of a.jpg").expect("sidecar");
        fs::write(root.join(VIDEO), b"a video").expect("video");
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        let (ids, album) = library
            .run(|opened| {
                let ids = opened.store.insert_items(&[
                    item(ORIGINAL, MediaKind::Photo),
                    item(VIDEO, MediaKind::Video),
                ])?;
                let album = Album {
                    name: "Album".to_owned(),
                    query: None,
                };
                let album = opened.store.create_album(&album, &ids[..1])?;
                Ok::<_, glister_library_store::StoreError>((ids, album))
            })
            .recv_blocking()
            .expect("library")
            .expect("insert");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        Self {
            dir,
            root,
            card,
            library,
            cache,
            photo: ids[0],
            video: ids[1],
            album,
        }
    }

    /// Writes the user's file `name` on the card.
    fn chosen(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.card.join(name);
        fs::write(&path, bytes).expect("chosen file");
        path
    }

    fn item(&self, id: MediaItemId) -> Option<MediaItem> {
        self.library
            .run(move |opened| opened.store.item(id))
            .recv_blocking()
            .expect("library")
            .expect("item")
    }

    fn path(&self, id: MediaItemId) -> String {
        let item = self.item(id).expect("an item");
        item.path.as_path().to_string_lossy().into_owned()
    }

    fn journal(&self) -> Vec<Replacement> {
        self.library
            .run(|opened| opened.store.journaled_replacements())
            .recv_blocking()
            .expect("library")
            .expect("journal")
    }

    fn replace(&self, files: &dyn FileSystem, chosen: &Path) -> Result<MediaItemId, String> {
        replace_file(&self.library, files, &self.cache, self.photo, chosen)
    }

    /// Closes the library and opens it again, as the next start does,
    /// once its thread has ended and released the library's lock.
    fn reopen(self) -> Self {
        let Self {
            dir,
            root,
            card,
            library,
            cache,
            photo,
            video,
            album,
        } = self;
        drop(library);
        let library = crate::library::open_when_released(&dir.path().join("library.db"));
        Self {
            dir,
            root,
            card,
            library,
            cache,
            photo,
            video,
            album,
        }
    }
}

#[test]
fn a_replaced_photo_keeps_its_own_and_its_original_goes_to_the_trash() {
    let fixture = Fixture::new();
    let chosen = fixture.chosen("new.png", &png(200));
    let (chosen_bytes, chosen_modified) = (fs::read(&chosen).expect("read"), modified(&chosen));
    let before = fixture.item(fixture.photo).expect("the photo");
    let original_modified = modified(&fixture.root.join(ORIGINAL));

    let replaced = fixture.replace(&Disk, &chosen).expect("replaced");

    // The item: its identity kept, the new file's facts taken.
    let after = fixture.item(fixture.photo).expect("the photo");
    assert_eq!(fixture.path(fixture.photo), "2020/a.png");
    assert_eq!(after.mime_type, "image/png");
    assert_eq!(after.pixel_size, PixelSize::new(32, 24));
    assert_eq!(after.file_size, chosen_bytes.len() as u64);
    assert_eq!(
        (after.captured, after.favourite, after.hidden),
        (before.captured, true, true)
    );
    assert_eq!((after.title, after.comment), (before.title, before.comment));
    let album = fixture.album;
    let in_album = fixture
        .library
        .run(move |opened| opened.store.album_items(album))
        .recv_blocking()
        .expect("library")
        .expect("album");
    assert_eq!(in_album, vec![fixture.photo]);
    // The original: untouched where it was, an item in the Trash.
    let original = fixture.item(replaced).expect("the original");
    assert_eq!(original.path.as_path(), Path::new(ORIGINAL));
    assert!(original.trashed_at_unix.is_some());
    let files = tree(&fixture.root);
    assert_eq!(files[ORIGINAL], photo((2020, 3, 1), 60));
    // The new file, a copy under the original's stem, dated as it was; the
    // sidecar follows the item.
    assert_eq!(files["2020/a.png"], chosen_bytes);
    assert_eq!(
        modified(&fixture.root.join("2020/a.png")),
        original_modified
    );
    assert_eq!(files["2020/a.png.xmp"], b"sidecar of a.jpg");
    assert!(!files.contains_key(SIDECAR));
    assert_eq!(files.len(), 4, "{:?}", files.keys());
    // The user's file, untouched.
    assert_eq!(fs::read(&chosen).expect("read"), chosen_bytes);
    assert_eq!(modified(&chosen), chosen_modified);
    assert!(fixture.journal().is_empty());
}

#[test]
fn a_taken_name_gets_a_number() {
    let fixture = Fixture::new();
    // Not an item, but on the disk: the next name is free.
    fs::write(fixture.root.join("2020/a-1.jpg"), b"someone else's").expect("write");
    let chosen = fixture.chosen("new.jpg", &photo((2024, 7, 14), 200));

    replace_with(
        &fixture.library,
        &Disk,
        &fixture.cache,
        fixture.photo,
        &chosen,
    )
    .expect("replaced");

    assert_eq!(fixture.path(fixture.photo), "2020/a-2.jpg");
    let files = tree(&fixture.root);
    assert_eq!(files["2020/a-1.jpg"], b"someone else's");
    assert_eq!(files["2020/a-2.jpg.xmp"], b"sidecar of a.jpg");
    // The new file's own date is not the item's.
    let after = fixture.item(fixture.photo).expect("the photo");
    let date = after.captured.expect("dated").local;
    assert_eq!(
        date,
        item(ORIGINAL, MediaKind::Photo)
            .captured
            .expect("dated")
            .local
    );
}

#[test]
fn putting_back_swaps_the_files_and_again_swaps_them_back() {
    let fixture = Fixture::new();
    let chosen = fixture.chosen("new.png", &png(200));
    let replaced = fixture.replace(&Disk, &chosen).expect("replaced");
    let replaced_tree = tree(&fixture.root);

    let item = put_back(&fixture.library, &Disk, &fixture.cache, replaced).expect("put back");

    assert_eq!(item, fixture.photo);
    assert_eq!(fixture.path(fixture.photo), ORIGINAL);
    assert_eq!(fixture.path(replaced), "2020/a.png");
    assert!(
        fixture
            .item(replaced)
            .expect("the copy")
            .trashed_at_unix
            .is_some()
    );
    let files = tree(&fixture.root);
    assert_eq!(files[SIDECAR], b"sidecar of a.jpg");
    assert!(!files.contains_key("2020/a.png.xmp"));
    // A plain restore cannot take the replaced file out of the Trash.
    let restored = fixture
        .library
        .run(move |opened| opened.store.restore_from_trash(&[replaced]))
        .recv_blocking()
        .expect("library")
        .expect("restore");
    assert!(restored.is_empty());

    // Redo.
    put_back(&fixture.library, &Disk, &fixture.cache, replaced).expect("again");
    assert_eq!(fixture.path(fixture.photo), "2020/a.png");
    assert_eq!(tree(&fixture.root), replaced_tree);
    assert!(fixture.journal().is_empty());
}

#[test]
fn the_trash_emptying_itself_deletes_the_original_alone() {
    let fixture = Fixture::new();
    let chosen = fixture.chosen("new.png", &png(200));
    let replaced = fixture.replace(&Disk, &chosen).expect("replaced");
    let root = fixture.root.clone();
    let cache = ThumbnailCache::new(fixture.dir.path().join("cache"));
    let later = now_unix() + 31 * 24 * 60 * 60;

    let emptied = fixture
        .library
        .run(move |opened| trash::empty_expired(&mut opened.store, &root, &cache, later))
        .recv_blocking()
        .expect("library");
    emptied.expect("emptied");

    assert!(fixture.item(replaced).is_none());
    assert_eq!(fixture.path(fixture.photo), "2020/a.png");
    let files = tree(&fixture.root);
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["2020/a.png", "2020/a.png.xmp", VIDEO]
    );
}

#[test]
fn what_cannot_replace_a_photo_is_refused_and_changes_nothing() {
    let fixture = Fixture::new();
    let before = tree(&fixture.root);
    let video = fixture.chosen("clip.mp4", b"a video");
    let broken = fixture.chosen("broken.jpg", b"not a picture");
    let text = fixture.chosen("notes.txt", b"words");
    let picture = fixture.chosen("new.jpg", &photo((2024, 7, 14), 200));
    let replace = |item, chosen: &Path| {
        replace_with(&fixture.library, &Disk, &fixture.cache, item, chosen).expect_err("refused")
    };

    assert_eq!(
        replace(fixture.photo, &video),
        "A video cannot replace a photo."
    );
    assert!(replace(fixture.photo, &broken).starts_with("Glister cannot read the picture"));
    assert!(replace(fixture.photo, &text).ends_with("is not a photo or a video Glister can open."));
    assert_eq!(
        replace(fixture.video, &picture),
        "A photo cannot replace a video."
    );
    assert_eq!(tree(&fixture.root), before);

    let photo = fixture.photo;
    fixture
        .library
        .run(move |opened| opened.store.move_to_trash(&[photo], 1))
        .recv_blocking()
        .expect("library")
        .expect("trash");
    assert_eq!(
        replace(fixture.photo, &picture),
        "That photo is in the Trash."
    );
    fixture
        .library
        .run(move |opened| opened.store.restore_from_trash(&[photo]))
        .recv_blocking()
        .expect("library")
        .expect("restore");
    fs::remove_file(fixture.root.join(ORIGINAL)).expect("remove");
    assert_eq!(
        replace(fixture.photo, &picture),
        "The photo's file is missing."
    );
    assert_eq!(tree(&fixture.root).len(), before.len() - 1);
    assert_eq!(fixture.path(fixture.photo), ORIGINAL);
    assert!(fixture.journal().is_empty());
}

/// The computer's disks, but the change numbered `at` fails.
struct Failing {
    at: usize,
    changes: AtomicUsize,
}

impl Failing {
    fn new(at: usize) -> Self {
        Self {
            at,
            changes: AtomicUsize::new(0),
        }
    }

    fn change(&self) -> io::Result<()> {
        if self.changes.fetch_add(1, Ordering::Relaxed) == self.at {
            Err(io::Error::other("the disk failed"))
        } else {
            Ok(())
        }
    }

    fn failed(&self) -> bool {
        self.changes.load(Ordering::Relaxed) > self.at
    }
}

impl FileSystem for Failing {
    fn kind(&self, folder: &Path) -> io::Result<u32> {
        Disk.kind(folder)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        self.change()?;
        Disk.make_folder(folder)
    }
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        self.change()?;
        Disk.remove_folder(folder)
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.change()?;
        Disk.write_new(path, bytes)
    }
    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.change()?;
        Disk.link(from, to)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.change()?;
        Disk.rename(from, to)
    }
    fn unlink(&self, path: &Path) -> io::Result<()> {
        self.change()?;
        Disk.unlink(path)
    }
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        self.change()?;
        Disk.sync_folder(folder)
    }
}

/// The library's files, and the photo's path.
type State = (BTreeMap<String, Vec<u8>>, String);

/// The library's state before replacing the photo's file with `chosen`
/// on the computer's disks, then after.
fn states(chosen: &[u8]) -> (State, State) {
    let fixture = Fixture::new();
    let old = (tree(&fixture.root), fixture.path(fixture.photo));
    let chosen = fixture.chosen("new.png", chosen);
    fixture.replace(&Disk, &chosen).expect("replaced");
    let new = (tree(&fixture.root), fixture.path(fixture.photo));
    (old, new)
}

#[test]
fn a_failure_at_any_step_leaves_the_photo_as_it_was() {
    let (old, new) = states(&png(200));
    let mut failures = 0;
    for at in 0.. {
        let fixture = Fixture::new();
        let chosen = fixture.chosen("new.png", &png(200));
        let failing = Failing::new(at);
        let outcome = fixture.replace(&failing, &chosen);
        let state = (tree(&fixture.root), fixture.path(fixture.photo));
        assert!(fixture.journal().is_empty(), "failure at change {at}");
        if !failing.failed() {
            outcome.expect("replaced");
            assert_eq!(state, new);
            break;
        }
        outcome.expect_err("failed");
        assert_eq!(state, old, "failure at change {at}");
        failures += 1;
    }
    // The copy named and its folder synced, the sidecar named and synced.
    assert!(failures >= 4, "{failures} failure points");
}

#[test]
fn a_crash_at_any_step_is_undone_at_the_next_start() {
    let (old, new) = states(&png(200));
    let mut crashes = 0;
    for at in 0.. {
        let mut fixture = Fixture::new();
        let chosen = fixture.chosen("new.png", &png(200));
        let crashing = Crashing::new(at);
        let outcome = catch_unwind(AssertUnwindSafe(|| fixture.replace(&crashing, &chosen)));
        let crashed = match outcome {
            Ok(replaced) => {
                replaced.expect("replaced");
                false
            }
            Err(panic) if panic.is::<Crash>() => true,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        fixture = fixture.reopen();
        let state = (tree(&fixture.root), fixture.path(fixture.photo));
        assert!(fixture.journal().is_empty(), "crash at change {at}");
        if !crashed {
            assert_eq!(state, new);
            break;
        }
        assert_eq!(state, old, "crash at change {at}");
        crashes += 1;
    }
    assert!(crashes >= 4, "{crashes} crash points");
}

#[test]
fn a_crash_while_putting_back_is_undone_at_the_next_start() {
    let mut crashes = 0;
    for at in 0.. {
        let mut fixture = Fixture::new();
        let chosen = fixture.chosen("new.png", &png(200));
        let replaced = fixture.replace(&Disk, &chosen).expect("replaced");
        let replaced_tree = tree(&fixture.root);
        let crashing = Crashing::new(at);
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            put_back(&fixture.library, &crashing, &fixture.cache, replaced)
        }));
        let crashed = match outcome {
            Ok(put) => {
                put.expect("put back");
                false
            }
            Err(panic) if panic.is::<Crash>() => true,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        fixture = fixture.reopen();
        assert!(fixture.journal().is_empty(), "crash at change {at}");
        if !crashed {
            assert_eq!(fixture.path(fixture.photo), ORIGINAL);
            assert!(tree(&fixture.root).contains_key(SIDECAR));
            break;
        }
        assert_eq!(
            fixture.path(fixture.photo),
            "2020/a.png",
            "crash at change {at}"
        );
        assert_eq!(tree(&fixture.root), replaced_tree, "crash at change {at}");
        crashes += 1;
    }
    // The sidecar named, its folder synced.
    assert!(crashes >= 2, "{crashes} crash points");
}

#[test]
fn a_crash_before_the_library_folder_returns_waits_for_it() {
    let mut fixture = Fixture::new();
    let chosen = fixture.chosen("new.png", &png(200));
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        fixture.replace(&Crashing::new(0), &chosen)
    }));
    assert!(outcome.is_err());
    // The disk unmounted: nothing is undone, nothing forgotten.
    let unmounted = fixture.dir.path().join("unmounted");
    fs::rename(&fixture.root, &unmounted).expect("unmount");
    fixture = fixture.reopen();
    assert_eq!(fixture.journal().len(), 1);
    fs::rename(&unmounted, &fixture.root).expect("mount");
    fixture = fixture.reopen();
    assert!(fixture.journal().is_empty());
    assert_eq!(fixture.path(fixture.photo), ORIGINAL);
}

#[test]
fn a_second_process_neither_opens_the_library_nor_undoes_a_replacement() {
    let fixture = Fixture::new();
    let chosen = fixture.chosen("new.png", &png(200));
    // A replacement under way: its copy at its new name, journaled.
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        fixture.replace(&Crashing::new(1), &chosen)
    }));
    assert!(outcome.is_err());
    let under_way = tree(&fixture.root);
    assert!(under_way.contains_key("2020/a.png"));

    // Another launch, while this one has the library open.
    let (_second, opened) = Library::open(fixture.dir.path().join("library.db"), |_| Ok(()));
    let error = opened
        .recv_blocking()
        .expect("answered")
        .expect_err("refused");
    assert!(error.ends_with(ALREADY_OPEN), "{error}");
    assert_eq!(tree(&fixture.root), under_way);
    assert_eq!(fixture.journal().len(), 1);
}

#[test]
fn edits_follow_a_picture_resampled_and_no_other() {
    let size = |width, height| PixelSize::new(width, height).expect("a size");
    let edits = Edits {
        red_eyes: vec![glister_edits::RedEye {
            center_x: 100,
            center_y: 60,
            radius: 9,
        }],
        straighten_degrees: Some(2.0),
        crop: Some(glister_edits::CropBox::new(10, 20, 399, 299)),
        adjustments: None,
    };
    let text = edits.to_text();
    let upright = Orientation::Normal;
    // At its size, as they are.
    assert_eq!(
        restated_edits(&text, upright, size(4000, 3000), size(4000, 3000)),
        Some(text.clone())
    );
    // At half its size, halved: the crop keeps the same part.
    let halved =
        restated_edits(&text, upright, size(4000, 3000), size(2000, 1500)).expect("halved");
    assert_eq!(
        Edits::from_text(&halved),
        Edits {
            red_eyes: vec![glister_edits::RedEye {
                center_x: 50,
                center_y: 30,
                radius: 5,
            }],
            crop: Some(glister_edits::CropBox::new(5, 10, 199, 149)),
            ..edits
        }
    );
    // A side rounded to the pixel is the same shape still.
    assert!(restated_edits(&text, upright, size(4000, 3001), size(2048, 1537)).is_some());
    // Of another shape: not the picture resampled.
    assert_eq!(
        restated_edits(&text, upright, size(4000, 3000), size(1500, 2000)),
        None
    );
    assert_eq!(
        restated_edits(&text, upright, size(4000, 3000), size(2000, 1400)),
        None
    );

    // Stored a quarter turn clockwise and at half its size: the edits
    // turn with the pixels, then are halved.
    let crop = Edits {
        red_eyes: edits.red_eyes.clone(),
        straighten_degrees: None,
        crop: Some(glister_edits::CropBox::new(10, 20, 399, 299)),
        adjustments: None,
    };
    let turned = restated_edits(
        &crop.to_text(),
        Orientation::Rotate90,
        size(4000, 3000),
        size(1500, 2000),
    )
    .expect("turned");
    assert_eq!(
        Edits::from_text(&turned),
        Edits {
            // (100, 60) of 4,000 × 3,000 shows at (2,939, 100).
            red_eyes: vec![glister_edits::RedEye {
                center_x: 1470,
                center_y: 50,
                radius: 5,
            }],
            // Columns 2,700 to 2,979 and rows 10 to 399, halved.
            crop: Some(glister_edits::CropBox::new(1350, 5, 1489, 199)),
            ..crop
        }
    );
    // Turned, it is no longer the shape it was stored in.
    assert_eq!(
        restated_edits(
            &text,
            Orientation::Rotate90,
            size(4000, 3000),
            size(2000, 1500)
        ),
        None
    );
}
