// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Folder imports into a library in a temporary folder, from a temporary
//! "card": what is copied where, what is skipped, and what is left when a
//! copy fails, the disk is full or the user cancels. The card is hashed
//! before and after: it never changes.

use std::{
    collections::BTreeMap,
    fs::File,
    io::Write,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, UNIX_EPOCH},
};

use glister_domain::MediaItemId;
use glister_media::{
    metadata::{self, CaptureModes, ImageFormat, PhotoMetadata},
    synthetic,
};

use super::*;

/// A 64 × 48 JPEG taken on `date` at noon, its pixels all `shade`.
fn photo((year, month, day): (u16, u8, u8), shade: u8) -> Vec<u8> {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: 64,
        height: 48,
        orientation: metadata::Orientation::Normal,
        captured: Some(metadata::CaptureTime {
            year,
            month,
            day,
            hour: 12,
            minute: 0,
            second: 0,
            nanosecond: 0,
            utc_offset_minutes: None,
        }),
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
        capture_modes: CaptureModes::default(),
    };
    synthetic::jpeg(&vec![shade; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg")
}

const SUMMER: (u16, u8, u8) = (2024, 7, 14);

/// Writes `bytes` at `path`, making its folders.
fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folders");
    fs::write(path, bytes).expect("write");
}

/// Every file under `folder`, hidden ones too, with its hash and
/// modification time.
fn tree(folder: &Path) -> BTreeMap<PathBuf, (ContentHash, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("list") {
            let path = entry.expect("entry").path();
            let metadata = fs::symlink_metadata(&path).expect("metadata");
            if metadata.is_dir() {
                folders.push(path);
            } else {
                let (hash, _) = copy::hash_file(&path).expect("hash");
                files.insert(path, (hash, metadata.modified().expect("time")));
            }
        }
    }
    files
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("list")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// The hash of `bytes`, as an item stores it.
fn hash_of(bytes: &[u8]) -> ContentHash {
    use sha2::{Digest, Sha256};
    ContentHash(Sha256::digest(bytes).into())
}

/// A library in a temporary folder with its library folder set, and a
/// card to import from.
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    card: PathBuf,
    library: Library,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        let card = dir.path().join("card");
        fs::create_dir_all(&root).expect("library folder");
        fs::create_dir_all(&card).expect("card");
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        Self {
            _dir: dir,
            root,
            card,
            library,
        }
    }

    fn scan(&self) -> Result<Scan, ImportError> {
        scan(&self.library, &self.card, &AtomicBool::new(false), &|_| {})
    }

    /// Scans the card and imports it as the import started at 1,000.
    fn import_with(&self, storage: &dyn Storage) -> Result<Report, ImportError> {
        let scan = self.scan()?;
        import(
            &self.library,
            &scan,
            1_000,
            storage,
            &AtomicBool::new(false),
            &|_| {},
        )
    }

    /// Stores `items` as the library's.
    fn insert(&self, items: Vec<MediaItem>) -> Vec<MediaItemId> {
        on_library(&self.library, move |opened| {
            opened.store.insert_items(&items)
        })
        .expect("insert")
    }

    /// Every item of up to 64 KiB, Trash included: its path, its import
    /// and its hash.
    fn items(&self) -> Vec<(String, i64, Option<ContentHash>)> {
        let sizes: Vec<u64> = (0..1 << 16).collect();
        let mut items = on_library(&self.library, move |opened| {
            opened
                .store
                .items_of_sizes(&sizes)?
                .into_iter()
                .map(|item| {
                    let batch = opened
                        .store
                        .item(item.id)?
                        .map_or(0, |found| found.import_batch);
                    Ok((
                        item.path.as_path().to_string_lossy().into_owned(),
                        batch,
                        item.content_hash,
                    ))
                })
                .collect::<StoreResult<Vec<_>>>()
        })
        .expect("items");
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }

    fn paths(&self) -> Vec<String> {
        self.items().into_iter().map(|(path, _, _)| path).collect()
    }
}

/// An item of the library, imported long ago, at `path` in its folder.
fn library_item(path: &str, file_size: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("path"),
        file_size,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: 100,
        import_batch: 100,
        pixel_size: None,
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// Imports `scan` with nothing to stop it.
fn import_all(fixture: &Fixture, scan: &Scan) -> Report {
    import(
        &fixture.library,
        scan,
        1_000,
        &Disk,
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("import")
}

#[test]
fn a_card_is_copied_by_day_with_its_sidecar_and_left_as_it_was() {
    let fixture = Fixture::new();
    let card = &fixture.card;
    let (first, second) = (photo(SUMMER, 10), photo(SUMMER, 200));
    write(&card.join("DCIM/100CANON/IMG_1.JPG"), &first);
    write(&card.join("DCIM/100CANON/IMG_1.JPG.xmp"), b"<x:xmpmeta/>");
    write(&card.join("DCIM/100CANON/IMG_2.JPG"), &second);
    // A video without a date in it: its modification time places it.
    let video = b"not much of a video";
    write(&card.join("DCIM/clip.mp4"), video);
    let noon = UNIX_EPOCH + Duration::from_secs(1_622_894_430);
    File::options()
        .write(true)
        .open(card.join("DCIM/clip.mp4"))
        .expect("clip")
        .set_modified(noon)
        .expect("2021-06-05 12:00:30 UTC");
    write(&card.join("DCIM/notes.txt"), b"notes");
    write(&card.join("DCIM/IMG_3.CR2"), b"raw");
    write(&card.join("MISC/lonely.xmp"), b"<x:xmpmeta/>");
    write(&card.join(".hidden/IMG_4.jpg"), &photo(SUMMER, 30));
    write(&card.join("DCIM/.IMG_5.jpg"), &photo(SUMMER, 40));
    let before = tree(card);

    let scan = fixture.scan().expect("scan");

    assert_eq!(
        scan.new
            .iter()
            .map(|file| file.path.strip_prefix(card).expect("in the card"))
            .collect::<Vec<_>>(),
        [
            Path::new("DCIM/100CANON/IMG_1.JPG"),
            Path::new("DCIM/100CANON/IMG_2.JPG"),
            Path::new("DCIM/clip.mp4"),
        ]
    );
    assert_eq!(scan.new[2].kind, MediaKind::Video);
    assert_eq!(
        (
            scan.in_library,
            scan.repeated,
            scan.unsupported,
            scan.unreadable
        ),
        (0, 0, 2, 0)
    );
    assert_eq!(
        scan.bytes(),
        (first.len() + 12 + second.len() + video.len()) as u64
    );

    let report = import_all(&fixture, &scan);

    assert_eq!(
        report,
        Report {
            imported: 3,
            ..Report::default()
        }
    );
    let summer = fixture.root.join("2024/07/14");
    assert_eq!(names(&summer), ["IMG_1.JPG", "IMG_1.JPG.xmp", "IMG_2.JPG"]);
    assert_eq!(fs::read(summer.join("IMG_1.JPG")).expect("copy"), first);
    assert_eq!(
        fs::read(summer.join("IMG_1.JPG.xmp")).expect("sidecar"),
        b"<x:xmpmeta/>"
    );
    assert_eq!(names(&fixture.root.join("2021/06/05")), ["clip.mp4"]);
    // The copy keeps the original's modification time.
    assert_eq!(
        fs::metadata(fixture.root.join("2021/06/05/clip.mp4"))
            .and_then(|metadata| metadata.modified())
            .expect("time"),
        noon
    );
    assert_eq!(
        fixture.items(),
        [
            (
                "2021/06/05/clip.mp4".to_owned(),
                1_000,
                Some(hash_of(video))
            ),
            (
                "2024/07/14/IMG_1.JPG".to_owned(),
                1_000,
                Some(hash_of(&first))
            ),
            (
                "2024/07/14/IMG_2.JPG".to_owned(),
                1_000,
                Some(hash_of(&second))
            ),
        ]
    );
    assert_eq!(tree(card), before);

    // Again: everything is in the library already.
    let again = fixture.scan().expect("scan again");
    assert_eq!((again.new.len(), again.in_library), (0, 3));
    assert_eq!(tree(card), before);
}

#[test]
fn duplicates_of_the_library_the_trash_and_the_card_are_skipped() {
    let fixture = Fixture::new();
    let (kept, trashed, twice, new) = (
        photo(SUMMER, 10),
        photo(SUMMER, 60),
        photo(SUMMER, 120),
        photo(SUMMER, 180),
    );
    write(&fixture.root.join("old/kept.jpg"), &kept);
    write(&fixture.root.join("old/trashed.jpg"), &trashed);
    fixture.insert(vec![
        library_item("old/kept.jpg", kept.len() as u64),
        MediaItem {
            trashed_at_unix: Some(500),
            ..library_item("old/trashed.jpg", trashed.len() as u64)
        },
    ]);
    let card = &fixture.card;
    write(&card.join("a/kept copy.jpg"), &kept);
    write(&card.join("a/trashed copy.jpg"), &trashed);
    write(&card.join("a/twice.jpg"), &twice);
    write(&card.join("b/twice.jpg"), &twice);
    write(&card.join("b/new.jpg"), &new);
    let before = tree(card);

    let scan = fixture.scan().expect("scan");

    assert_eq!((scan.in_library, scan.repeated, scan.new.len()), (2, 1, 2));
    // The library's files of those sizes were hashed, once for all.
    let items = fixture.items();
    assert_eq!(
        items[..2],
        [
            ("old/kept.jpg".to_owned(), 100, Some(hash_of(&kept))),
            ("old/trashed.jpg".to_owned(), 100, Some(hash_of(&trashed))),
        ]
    );

    let report = import_all(&fixture, &scan);

    assert_eq!(report.imported, 2);
    assert_eq!(
        names(&fixture.root.join("2024/07/14")),
        ["new.jpg", "twice.jpg"]
    );
    assert_eq!(tree(card), before);
}

#[test]
fn a_file_the_library_lost_is_imported_again_despite_its_stored_hash() {
    let fixture = Fixture::new();
    let (lost, replaced) = (photo(SUMMER, 10), photo(SUMMER, 60));
    // Both items' hashes are stored; one file is gone, the other now holds
    // something else, of another length.
    write(&fixture.root.join("old/replaced.jpg"), b"something else");
    on_library(&fixture.library, {
        let items = vec![
            (
                library_item("old/lost.jpg", lost.len() as u64),
                hash_of(&lost),
            ),
            (
                library_item("old/replaced.jpg", replaced.len() as u64),
                hash_of(&replaced),
            ),
        ];
        move |opened| opened.store.insert_imported(&items)
    })
    .expect("insert");
    write(&fixture.card.join("lost.jpg"), &lost);
    write(&fixture.card.join("replaced.jpg"), &replaced);

    let scan = fixture.scan().expect("scan");

    assert_eq!((scan.in_library, scan.new.len()), (0, 2));
    let report = import_all(&fixture, &scan);
    assert_eq!(report.imported, 2);
    assert_eq!(
        names(&fixture.root.join("2024/07/14")),
        ["lost.jpg", "replaced.jpg"]
    );
}

#[test]
fn a_name_taken_gives_the_next_free_one_and_the_same_bytes_are_taken_as_they_are() {
    let fixture = Fixture::new();
    let summer = fixture.root.join("2024/07/14");
    let (mine, other, left) = (photo(SUMMER, 10), photo(SUMMER, 60), photo(SUMMER, 120));
    // Another picture holds the name, and a sidecar without its picture
    // the next one: the copy takes the third.
    write(&summer.join("IMG_1.jpg"), &other);
    write(&summer.join("IMG_1-1.jpg.xmp"), b"<x:xmpmeta/>");
    // A copy an earlier import placed but did not store, as a crash leaves.
    write(&summer.join("IMG_2.jpg"), &left);
    write(&fixture.card.join("IMG_1.jpg"), &mine);
    write(&fixture.card.join("IMG_2.jpg"), &left);

    let report = fixture.import_with(&Disk).expect("import");

    assert_eq!(report.imported, 2);
    assert_eq!(
        names(&summer),
        ["IMG_1-1.jpg.xmp", "IMG_1-2.jpg", "IMG_1.jpg", "IMG_2.jpg"]
    );
    assert_eq!(fs::read(summer.join("IMG_1.jpg")).expect("theirs"), other);
    assert_eq!(fs::read(summer.join("IMG_1-2.jpg")).expect("mine"), mine);
    assert_eq!(
        fixture.paths(),
        ["2024/07/14/IMG_1-2.jpg", "2024/07/14/IMG_2.jpg"]
    );
}

#[test]
fn a_sidecar_a_crash_left_without_its_picture_is_taken_as_the_copys() {
    let fixture = Fixture::new();
    let summer = fixture.root.join("2024/07/14");
    let sidecar = b"<x:xmpmeta/>";
    // The sidecar was renamed, then the crash came before the picture.
    write(&summer.join("IMG_1.jpg.xmp"), sidecar);
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));
    write(&fixture.card.join("IMG_1.jpg.xmp"), sidecar);

    let report = fixture.import_with(&Disk).expect("import");

    assert_eq!(report.imported, 1);
    assert_eq!(names(&summer), ["IMG_1.jpg", "IMG_1.jpg.xmp"]);
    assert_eq!(fixture.paths(), ["2024/07/14/IMG_1.jpg"]);
}

#[test]
fn a_name_held_by_an_item_whose_file_is_gone_is_not_reused() {
    let fixture = Fixture::new();
    fixture.insert(vec![library_item("2024/07/14/IMG_1.jpg", 1)]);
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));

    fixture.import_with(&Disk).expect("import");

    assert_eq!(names(&fixture.root.join("2024/07/14")), ["IMG_1-1.jpg"]);
}

/// Writes every piece with its first byte changed.
struct Corrupting;

impl Storage for Corrupting {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        Disk.available(folder)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        let mut changed = bytes.to_vec();
        changed[0] ^= 0xff;
        file.write_all(&changed)
    }
}

/// A disk whose writes fail.
struct Failing;

impl Storage for Failing {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        Disk.available(folder)
    }

    fn write(&self, _file: &mut File, _bytes: &[u8]) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::StorageFull))
    }
}

/// A disk with only so many bytes free.
struct Small(u64);

impl Storage for Small {
    fn available(&self, _folder: &Path) -> io::Result<u64> {
        Ok(self.0)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }
}

/// The regular files under `folder`.
fn files_under(folder: &Path) -> Vec<PathBuf> {
    tree(folder).into_keys().collect()
}

#[test]
fn a_copy_that_reads_back_wrong_is_deleted_and_never_stored() {
    let fixture = Fixture::new();
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));
    write(&fixture.card.join("IMG_1.jpg.xmp"), b"<x:xmpmeta/>");
    let before = tree(&fixture.card);

    let report = fixture.import_with(&Corrupting).expect("import");

    assert_eq!(report.imported, 0);
    assert_eq!(report.failed(Failure::Mismatch), 1);
    assert_eq!(files_under(&fixture.root), Vec::<PathBuf>::new());
    assert_eq!(fixture.items(), []);
    assert_eq!(tree(&fixture.card), before);
}

#[test]
fn a_failing_disk_fails_each_file_and_leaves_nothing() {
    let fixture = Fixture::new();
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));
    write(&fixture.card.join("IMG_2.jpg"), &photo(SUMMER, 60));

    let report = fixture.import_with(&Failing).expect("import");

    assert_eq!(report.failed(Failure::Write), 2);
    assert_eq!(
        report.failed[0].1,
        io::Error::from(io::ErrorKind::StorageFull).to_string()
    );
    assert_eq!(files_under(&fixture.root), Vec::<PathBuf>::new());
    assert_eq!(fixture.items(), []);
}

/// A disk that cannot sync a folder once a copy is renamed in it.
struct Unsyncable;

impl Storage for Unsyncable {
    fn available(&self, folder: &Path) -> io::Result<u64> {
        Disk.available(folder)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }

    fn sync_folder(&self, _folder: &Path) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Other))
    }
}

#[test]
fn a_copy_placed_but_not_stored_is_removed_with_its_sidecar() {
    let fixture = Fixture::new();
    let summer = fixture.root.join("2024/07/14");
    let left = photo(SUMMER, 60);
    // A copy an earlier import placed but did not store: found, it stays.
    write(&summer.join("IMG_2.jpg"), &left);
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));
    write(&fixture.card.join("IMG_1.jpg.xmp"), b"<x:xmpmeta/>");
    write(&fixture.card.join("IMG_2.jpg"), &left);

    let report = fixture.import_with(&Unsyncable).expect("import");

    assert_eq!((report.imported, report.failed(Failure::Write)), (0, 2));
    assert_eq!(names(&summer), ["IMG_2.jpg"]);
    assert_eq!(fixture.items(), []);
}

#[test]
fn a_full_disk_refuses_the_import_before_any_copy() {
    let fixture = Fixture::new();
    let bytes = photo(SUMMER, 10);
    write(&fixture.card.join("IMG_1.jpg"), &bytes);
    let available = FREE_SPACE_MARGIN + bytes.len() as u64 - 1;

    let refused = fixture.import_with(&Small(available));

    assert_eq!(
        refused,
        Err(ImportError::NotEnoughSpace {
            needed: bytes.len() as u64,
            available
        })
    );
    assert_eq!(names(&fixture.root), Vec::<String>::new());
    // With one more byte, it fits.
    let report = fixture.import_with(&Small(available + 1)).expect("import");
    assert_eq!(report.imported, 1);
}

#[test]
fn cancelling_stops_after_the_current_file_and_keeps_what_was_copied() {
    let fixture = Fixture::new();
    for (name, shade) in [("IMG_1.jpg", 10), ("IMG_2.jpg", 60), ("IMG_3.jpg", 120)] {
        write(&fixture.card.join(name), &photo(SUMMER, shade));
    }
    let scan = fixture.scan().expect("scan");
    let cancel = AtomicBool::new(false);
    let seen = Mutex::new(Vec::new());

    let report = import(
        &fixture.library,
        &scan,
        1_000,
        &Disk,
        &cancel,
        &|progress| {
            seen.lock().expect("progress").push(progress);
            if progress.files_done == 1 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )
    .expect("import");

    assert_eq!((report.imported, report.cancelled), (1, true));
    assert_eq!(names(&fixture.root.join("2024/07/14")), ["IMG_1.jpg"]);
    assert_eq!(fixture.paths(), ["2024/07/14/IMG_1.jpg"]);
    let seen = seen.into_inner().expect("progress");
    let last = seen.last().expect("progress");
    assert_eq!((last.files_done, last.files_total), (1, 3));
    assert_eq!(last.bytes_done, scan.new[0].size);
    assert_eq!(last.bytes_total, scan.bytes());
}

#[test]
fn a_folder_inside_the_library_is_refused_and_the_library_inside_a_folder_left_out() {
    let fixture = Fixture::new();
    let inside = fixture.root.join("2024/07/14");
    write(&inside.join("IMG_1.jpg"), &photo(SUMMER, 10));

    assert_eq!(
        scan(&fixture.library, &inside, &AtomicBool::new(false), &|_| {}),
        Err(ImportError::InsideLibrary)
    );

    // The folder holding both the card and the library: the card only.
    write(&fixture.card.join("IMG_2.jpg"), &photo(SUMMER, 60));
    let parent = fixture.root.parent().expect("parent");
    let found = scan(&fixture.library, parent, &AtomicBool::new(false), &|_| {}).expect("scan");
    assert_eq!(
        found
            .new
            .iter()
            .map(|file| file.path.file_name().expect("name"))
            .collect::<Vec<_>>(),
        ["IMG_2.jpg"]
    );
}

#[test]
fn a_copy_a_crash_left_half_made_is_deleted_by_the_next_import_there() {
    let fixture = Fixture::new();
    let summer = fixture.root.join("2024/07/14");
    write(&summer.join(".glister-import-Ab12Cd"), b"half a copy");
    write(&summer.join(".other"), b"someone else's");
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));

    fixture.import_with(&Disk).expect("import");

    assert_eq!(names(&summer), [".other", "IMG_1.jpg"]);
}

#[test]
fn a_library_without_a_folder_cannot_import() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");

    assert_eq!(
        scan(&library, dir.path(), &AtomicBool::new(false), &|_| {}),
        Err(ImportError::NoLibraryFolder)
    );
}

#[test]
fn names_count_up_before_the_extension() {
    assert_eq!(
        copy::candidate_name(OsStr::new("IMG_1.jpg"), 0),
        "IMG_1.jpg"
    );
    assert_eq!(
        copy::candidate_name(OsStr::new("IMG_1.jpg"), 2),
        "IMG_1-2.jpg"
    );
    assert_eq!(copy::candidate_name(OsStr::new("README"), 1), "README-1");
}

/// Every photo format Glister imports is found, copied and filed by the
/// capture time its EXIF states, or by its modification time for BMP and
/// GIF, which carry none; its type is the one its content shows.
#[test]
fn every_photo_format_is_imported_by_its_date() {
    let fixture = Fixture::new();
    let samples = synthetic::format_samples().expect("samples");
    // 2021-06-05 12:00:30 UTC.
    let noon = UNIX_EPOCH + Duration::from_secs(1_622_894_430);
    let name =
        |sample: &synthetic::FormatSample| format!("IMG.{}", sample.extension.to_uppercase());
    for sample in &samples {
        let path = fixture.card.join("DCIM").join(name(sample));
        write(&path, &sample.bytes);
        File::options()
            .write(true)
            .open(&path)
            .expect("sample")
            .set_modified(noon)
            .expect("modification time");
    }

    let scan = fixture.scan().expect("scan");
    assert_eq!(scan.new.len(), samples.len());
    assert!(scan.new.iter().all(|file| file.kind == MediaKind::Photo));
    assert_eq!(
        import_all(&fixture, &scan),
        Report {
            imported: samples.len(),
            ..Report::default()
        }
    );

    let mut expected: Vec<(String, String)> = samples
        .iter()
        .map(|sample| {
            let day = if sample.exif {
                "2024/07/14"
            } else {
                "2021/06/05"
            };
            let mime_type = media_format(sample.extension).expect("imported").1;
            (format!("{day}/{}", name(sample)), mime_type.to_owned())
        })
        .collect();
    expected.sort();
    let sizes: Vec<u64> = (0..1 << 16).collect();
    let mut imported = on_library(&fixture.library, move |opened| {
        opened
            .store
            .items_of_sizes(&sizes)?
            .into_iter()
            .map(|item| {
                let mime_type = opened
                    .store
                    .item(item.id)?
                    .map(|found| found.mime_type)
                    .unwrap_or_default();
                Ok((
                    item.path.as_path().to_string_lossy().into_owned(),
                    mime_type,
                ))
            })
            .collect::<StoreResult<Vec<_>>>()
    })
    .expect("items");
    imported.sort();
    assert_eq!(imported, expected);
}
