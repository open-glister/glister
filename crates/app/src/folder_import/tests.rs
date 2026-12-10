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
    os::unix::fs::PermissionsExt,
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
pub(crate) fn photo((year, month, day): (u16, u8, u8), shade: u8) -> Vec<u8> {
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
        image_description: None,
        capture_modes: CaptureModes::default(),
    };
    synthetic::jpeg(&vec![shade; 64 * 48 * 3], 64, 48, &metadata, None).expect("jpeg")
}

pub(super) const SUMMER: (u16, u8, u8) = (2024, 7, 14);

/// Writes `bytes` at `path`, making its folders.
pub(super) fn write(path: &Path, bytes: &[u8]) {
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

/// No folder has a mark.
fn no_key(_: &gio::File, _: &gio::File) -> Option<String> {
    None
}

/// The hash of `bytes`, as an item stores it.
fn hash_of(bytes: &[u8]) -> ContentHash {
    use sha2::{Digest, Sha256};
    ContentHash(Sha256::digest(bytes).into())
}

/// A library in a temporary folder with its library folder set, and a
/// card to import from.
pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub(super) root: PathBuf,
    card: PathBuf,
    pub(super) library: Library,
}

impl Fixture {
    pub(super) fn new() -> Self {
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
        scan(
            &self.library,
            &gio::File::for_path(&self.card),
            false,
            false,
            &AtomicBool::new(false),
            &|_| {},
        )
    }

    /// Scans the card as a device, through its URI as a phone's is read.
    fn scan_device(&self) -> Result<Scan, ImportError> {
        let uri = gio::File::for_path(&self.card).uri();
        scan(
            &self.library,
            &gio::File::for_uri(&uri),
            true,
            false,
            &AtomicBool::new(false),
            &|_| {},
        )
    }

    /// Scans the card as a device whose folders keep marks by their URI,
    /// all of its files if `all`.
    pub(super) fn scan_marked(&self, all: bool) -> Scan {
        let how = How {
            device: true,
            all,
            comparison: Comparison::Content,
            key: |_, folder| Some(folder.uri().into()),
        };
        scan_by(
            &self.library,
            &gio::File::for_path(&self.card),
            &[],
            how,
            &AtomicBool::new(false),
            &|_| {},
        )
        .expect("scan")
    }

    /// Scans the card and imports it as the import started at 1,000.
    fn import_with(&self, storage: &dyn Storage) -> Result<Report, ImportError> {
        let scan = self.scan()?;
        import(
            &self.library,
            &scan,
            1_000,
            storage,
            false,
            &AtomicBool::new(false),
            &|_| {},
        )
    }

    /// Scans the card as a device, then imports it through `storage`,
    /// deleting the files imported.
    fn import_deleting(&self, storage: &dyn Storage) -> Report {
        let scan = self.scan_device().expect("scan");
        import(
            &self.library,
            &scan,
            1_000,
            storage,
            true,
            &AtomicBool::new(false),
            &|_| {},
        )
        .expect("import")
    }

    /// The library's database file.
    fn database(&self) -> PathBuf {
        self._dir.path().join("library.db")
    }

    /// Stores `items` as the library's.
    pub(super) fn insert(&self, items: Vec<MediaItem>) -> Vec<MediaItemId> {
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

    /// The paths of `items`, under the library folder, sorted.
    fn paths_of(&self, items: &[MediaItemId]) -> Vec<String> {
        let items = items.to_vec();
        let mut paths = on_library(&self.library, move |opened| {
            items
                .iter()
                .map(|id| {
                    Ok(opened.store.item(*id)?.map_or_else(String::new, |item| {
                        item.path.as_path().to_string_lossy().into_owned()
                    }))
                })
                .collect::<StoreResult<Vec<_>>>()
        })
        .expect("items");
        paths.sort();
        paths
    }

    fn paths(&self) -> Vec<String> {
        self.items().into_iter().map(|(path, _, _)| path).collect()
    }
}

/// An item of the library, imported long ago, at `path` in its folder.
pub(super) fn library_item(path: &str, file_size: u64) -> MediaItem {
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
        hidden: false,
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
        false,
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

    // Oldest first: the clip, from 2021.
    assert_eq!(
        scan.new
            .iter()
            .map(|file| file.path.as_path())
            .collect::<Vec<_>>(),
        [
            Path::new("DCIM/clip.mp4"),
            Path::new("DCIM/100CANON/IMG_1.JPG"),
            Path::new("DCIM/100CANON/IMG_2.JPG"),
        ]
    );
    assert_eq!(scan.new[0].kind, MediaKind::Video);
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
            items: report.items.clone(),
            ..Report::default()
        }
    );
    assert_eq!(report.items.len(), 3);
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
    // The items that hold the card's files already are named.
    assert_eq!(
        fixture.paths_of(&scan.held),
        ["old/kept.jpg", "old/trashed.jpg"]
    );

    let report = import_all(&fixture, &scan);

    assert_eq!(report.imported, 2);
    // So are those stored, the file repeated on the card once.
    assert_eq!(
        fixture.paths_of(&report.items),
        ["2024/07/14/new.jpg", "2024/07/14/twice.jpg"]
    );
    assert_eq!(
        names(&fixture.root.join("2024/07/14")),
        ["new.jpg", "twice.jpg"]
    );
    assert_eq!(tree(card), before);
}

#[test]
fn a_file_held_in_the_trash_and_out_of_it_is_named_by_the_item_out_of_it() {
    let fixture = Fixture::new();
    let photo = photo(SUMMER, 10);
    write(&fixture.root.join("old/a trashed.jpg"), &photo);
    write(&fixture.root.join("old/kept.jpg"), &photo);
    fixture.insert(vec![
        MediaItem {
            trashed_at_unix: Some(500),
            ..library_item("old/a trashed.jpg", photo.len() as u64)
        },
        library_item("old/kept.jpg", photo.len() as u64),
    ]);
    write(&fixture.card.join("copy.jpg"), &photo);

    let scan = fixture.scan().expect("scan");

    assert_eq!((scan.in_library, scan.new.len()), (1, 0));
    assert_eq!(fixture.paths_of(&scan.held), ["old/kept.jpg"]);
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
        false,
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
    // The file copied is told once, when it is done.
    let held: Vec<usize> = seen.iter().filter_map(|progress| progress.held).collect();
    assert_eq!(held, [0]);
    assert_eq!(last.held, Some(0));
}

#[test]
fn a_folder_inside_the_library_is_refused_and_the_library_inside_a_folder_left_out() {
    let fixture = Fixture::new();
    let inside = fixture.root.join("2024/07/14");
    write(&inside.join("IMG_1.jpg"), &photo(SUMMER, 10));

    assert_eq!(
        scan(
            &fixture.library,
            &gio::File::for_path(&inside),
            false,
            false,
            &AtomicBool::new(false),
            &|_| {}
        ),
        Err(ImportError::InsideLibrary)
    );

    // The folder holding both the card and the library: the card only.
    write(&fixture.card.join("IMG_2.jpg"), &photo(SUMMER, 60));
    let parent = fixture.root.parent().expect("parent");
    let found = scan(
        &fixture.library,
        &gio::File::for_path(parent),
        false,
        false,
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("scan");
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
    // Copies are made in the library folder, then moved to their day.
    write(
        &fixture.root.join(".glister-import-Ef34Gh.jpg"),
        b"half a copy",
    );
    write(&fixture.card.join("IMG_1.jpg"), &photo(SUMMER, 10));

    fixture.import_with(&Disk).expect("import");

    assert_eq!(names(&summer), [".other", "IMG_1.jpg"]);
    assert_eq!(names(&fixture.root), ["2024"]);
}

#[test]
fn a_library_without_a_folder_cannot_import() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
    opened.recv_blocking().expect("opened").expect("open");

    assert_eq!(
        scan(
            &library,
            &gio::File::for_path(dir.path()),
            false,
            false,
            &AtomicBool::new(false),
            &|_| {}
        ),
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
    let report = import_all(&fixture, &scan);
    assert_eq!(
        (report.imported, report.items.len()),
        (samples.len(), samples.len())
    );
    assert_eq!(
        report,
        Report {
            imported: samples.len(),
            items: report.items.clone(),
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

/// The files under `folder`, by their path in it.
fn relative_files(folder: &Path) -> Vec<String> {
    files_under(folder)
        .into_iter()
        .map(|path| {
            path.strip_prefix(folder)
                .expect("inside")
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[test]
fn a_device_is_read_in_its_dcim_folders_through_its_uri() {
    let fixture = Fixture::new();
    // A phone: its storage holds DCIM, and the pictures of its apps.
    let storage = fixture.card.join("Internal shared storage");
    write(&storage.join("DCIM/Camera/PXL_1.jpg"), &photo(SUMMER, 10));
    write(&storage.join("DCIM/Camera/PXL_1.jpg.xmp"), b"<x:xmpmeta/>");
    write(&storage.join("Pictures/Chat/meme.jpg"), &photo(SUMMER, 60));

    let scan = fixture.scan_device().expect("scan");

    assert!(scan.device);
    assert_eq!(
        scan.new
            .iter()
            .map(|file| (
                file.path.as_path(),
                file.file.uri_scheme().as_deref() == Some("file")
            ))
            .collect::<Vec<_>>(),
        [(
            Path::new("Internal shared storage/DCIM/Camera/PXL_1.jpg"),
            true
        )]
    );
    assert_eq!(
        scan.new[0].sidecar.as_ref().map(|sidecar| sidecar.size),
        Some(12)
    );
    // Read as a folder, all of it.
    assert_eq!(fixture.scan().expect("scan").new.len(), 2);

    // A card with DCIM at its root; a drive without one is read whole.
    fs::rename(storage.join("DCIM"), fixture.card.join("DCIM")).expect("move");
    let scan = fixture.scan_device().expect("scan");
    assert_eq!(
        scan.new
            .iter()
            .map(|file| file.path.as_path())
            .collect::<Vec<_>>(),
        [Path::new("DCIM/Camera/PXL_1.jpg")]
    );
    fs::remove_dir_all(fixture.card.join("DCIM")).expect("remove");
    let scan = fixture.scan_device().expect("scan");
    assert_eq!(
        scan.new
            .iter()
            .map(|file| file.path.as_path())
            .collect::<Vec<_>>(),
        [Path::new("Internal shared storage/Pictures/Chat/meme.jpg")]
    );
}

#[test]
fn only_the_files_copied_and_verified_are_deleted_from_the_device() {
    let fixture = Fixture::new();
    let (new, held, twice) = (photo(SUMMER, 10), photo(SUMMER, 60), photo(SUMMER, 120));
    write(&fixture.root.join("old/held.jpg"), &held);
    fixture.insert(vec![library_item("old/held.jpg", held.len() as u64)]);
    let dcim = fixture.card.join("DCIM");
    write(&dcim.join("100/IMG_1.jpg"), &new);
    write(&dcim.join("100/IMG_1.jpg.xmp"), b"<x:xmpmeta/>");
    write(&dcim.join("100/IMG_2.jpg"), &held);
    write(&dcim.join("100/IMG_3.jpg"), &twice);
    write(&dcim.join("101/IMG_3.jpg"), &twice);
    write(&dcim.join("101/notes.txt"), b"notes");
    write(&dcim.join(".thumbnails/IMG_1.jpg"), &new);

    let report = fixture.import_deleting(&Disk);

    assert_eq!((report.imported, report.deleted), (2, 2));
    assert_eq!(report.not_deleted, Vec::<String>::new());
    assert_eq!(
        names(&fixture.root.join("2024/07/14")),
        ["IMG_1.jpg", "IMG_1.jpg.xmp", "IMG_3.jpg"]
    );
    // Gone: the two files copied. Left: the sidecar, the file the library
    // held, the second of two identical files, what Glister does not
    // import, hidden files, and every folder.
    assert_eq!(
        relative_files(&fixture.card),
        [
            "DCIM/.thumbnails/IMG_1.jpg",
            "DCIM/100/IMG_1.jpg.xmp",
            "DCIM/100/IMG_2.jpg",
            "DCIM/101/IMG_3.jpg",
            "DCIM/101/notes.txt",
        ]
    );
}

#[test]
fn a_copy_that_reads_back_wrong_deletes_nothing_from_the_device() {
    let fixture = Fixture::new();
    write(&fixture.card.join("DCIM/IMG_1.jpg"), &photo(SUMMER, 10));
    write(&fixture.card.join("DCIM/IMG_2.jpg"), &photo(SUMMER, 60));
    let before = tree(&fixture.card);

    let report = fixture.import_deleting(&Corrupting);

    assert_eq!(
        (
            report.imported,
            report.failed(Failure::Mismatch),
            report.deleted
        ),
        (0, 2, 0)
    );
    assert_eq!(tree(&fixture.card), before);
    assert_eq!(files_under(&fixture.root), Vec::<PathBuf>::new());
}

#[test]
fn a_copy_not_stored_deletes_nothing_from_the_device() {
    let fixture = Fixture::new();
    write(&fixture.card.join("DCIM/IMG_1.jpg"), &photo(SUMMER, 10));
    let before = tree(&fixture.card);

    let report = fixture.import_deleting(&Unsyncable);

    assert_eq!((report.failed(Failure::Write), report.deleted), (1, 0));
    assert_eq!(tree(&fixture.card), before);
    assert_eq!(fixture.items(), []);
}

#[test]
fn cancelling_deletes_only_the_files_imported_before() {
    let fixture = Fixture::new();
    for (name, shade) in [("IMG_1.jpg", 10), ("IMG_2.jpg", 60), ("IMG_3.jpg", 120)] {
        write(&fixture.card.join("DCIM").join(name), &photo(SUMMER, shade));
    }
    let scan = fixture.scan_device().expect("scan");
    let cancel = AtomicBool::new(false);

    let report = import(
        &fixture.library,
        &scan,
        1_000,
        &Disk,
        true,
        &cancel,
        &|progress| {
            // Asked while the first file is copied: it is the last one.
            if progress.bytes_done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    )
    .expect("import");

    assert_eq!(
        (report.imported, report.deleted, report.cancelled),
        (1, 1, true)
    );
    assert_eq!(
        relative_files(&fixture.card),
        ["DCIM/IMG_2.jpg", "DCIM/IMG_3.jpg"]
    );
    assert_eq!(fixture.paths(), ["2024/07/14/IMG_1.jpg"]);
}

#[test]
fn a_file_the_device_keeps_is_reported_and_stays_imported() {
    let fixture = Fixture::new();
    let folder = fixture.card.join("DCIM");
    write(&folder.join("IMG_1.jpg"), &photo(SUMMER, 10));
    // A folder whose files cannot be deleted, as a write-protected card.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("read only");

    let report = fixture.import_deleting(&Disk);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("writable");
    assert_eq!((report.imported, report.deleted), (1, 0));
    assert_eq!(report.not_deleted.len(), 1);
    assert_eq!(relative_files(&fixture.card), ["DCIM/IMG_1.jpg"]);
    assert_eq!(fixture.paths(), ["2024/07/14/IMG_1.jpg"]);
}

#[test]
fn a_phone_is_compared_by_both_ends_of_its_files() {
    let fixture = Fixture::new();
    let folder = fixture.card.join("DCIM");
    let held = photo(SUMMER, 10);
    write(&folder.join("IMG_1.jpg"), &held);
    assert_eq!(fixture.import_deleting(&Disk).deleted, 1);
    // Twice what the library holds; twice a new photo; and one as long as
    // the library's but for one byte, which these short files read whole.
    let (new, mut changed) = (photo(SUMMER, 60), held.clone());
    changed[held.len() / 2] ^= 1;
    for (name, bytes) in [
        ("IMG_1.jpg", &held),
        ("IMG_2.jpg", &held),
        ("IMG_3.jpg", &new),
        ("IMG_4.jpg", &new),
        ("IMG_5.jpg", &changed),
    ] {
        write(&folder.join(name), bytes);
    }

    let uri = gio::File::for_path(&fixture.card).uri();
    let scan = scan_by(
        &fixture.library,
        &gio::File::for_uri(&uri),
        &[],
        How {
            device: true,
            all: false,
            comparison: Comparison::Ends,
            key: no_key,
        },
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("scan");

    assert_eq!((scan.in_library, scan.repeated), (2, 1));
    // One item holds both: it is named once.
    assert_eq!(scan.held.len(), 1);
    let new: Vec<_> = scan.new.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        new,
        [
            PathBuf::from("DCIM/IMG_3.jpg"),
            PathBuf::from("DCIM/IMG_5.jpg")
        ]
    );
}

#[test]
fn a_phone_file_read_otherwise_than_scanned_is_not_imported() {
    let fixture = Fixture::new();
    let folder = fixture.card.join("DCIM");
    let held = photo(SUMMER, 10);
    write(&folder.join("IMG_1.jpg"), &held);
    assert_eq!(fixture.import_deleting(&Disk).deleted, 1);
    // As long as the library's, so fingerprinted by the scan.
    let mut other = held.clone();
    other[held.len() / 2] ^= 1;
    write(&folder.join("IMG_2.jpg"), &other);
    let uri = gio::File::for_path(&fixture.card).uri();
    let scan = scan_by(
        &fixture.library,
        &gio::File::for_uri(&uri),
        &[],
        How {
            device: true,
            all: false,
            comparison: Comparison::Ends,
            key: no_key,
        },
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("scan");
    assert_eq!(scan.new.len(), 1);

    // Read otherwise when copied, as a damaged read of the same length.
    other[0] ^= 1;
    write(&folder.join("IMG_2.jpg"), &other);
    let report = import(
        &fixture.library,
        &scan,
        1_000,
        &Disk,
        true,
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("import");

    assert_eq!((report.imported, report.deleted), (0, 0));
    assert_eq!(report.failed(Failure::Read), 1);
    assert_eq!(relative_files(&fixture.card), ["DCIM/IMG_2.jpg"]);
}

#[test]
fn a_fingerprint_reads_both_ends_of_a_long_file() {
    let dir = tempfile::tempdir().expect("dir");
    let fingerprints = |bytes: &[u8]| {
        let path = dir.path().join("file");
        fs::write(&path, bytes).expect("write");
        let size = bytes.len() as u64;
        let on_disk = copy::fingerprint_file(&path, size).expect("from the disk");
        let source = copy::fingerprint_source(&gio::File::for_path(&path), size).expect("source");
        assert_eq!(on_disk, source, "read alike from a disk and a device");
        on_disk
    };
    let long: Vec<u8> = (0..300 * 1024).map(|index| (index % 251) as u8).collect();
    let first = fingerprints(&long);
    // Its middle is not read: the price of not reading a phone in full.
    let mut middle = long.clone();
    middle[150 * 1024] ^= 1;
    assert_eq!(fingerprints(&middle), first);
    for at in [0, 64 * 1024 - 1, long.len() - 64 * 1024, long.len() - 1] {
        let mut end = long.clone();
        end[at] ^= 1;
        assert_ne!(fingerprints(&end), first, "byte {at}");
    }
}

#[test]
fn a_cancelled_comparison_remembers_the_files_it_read() {
    let fixture = Fixture::new();
    let folder = fixture.card.join("DCIM");
    let photos = [photo(SUMMER, 10), photo(SUMMER, 60), photo(SUMMER, 110)];
    let names = ["IMG_1.jpg", "IMG_2.jpg", "IMG_3.jpg"];
    for (name, bytes) in names.iter().zip(&photos) {
        write(&folder.join(name), bytes);
    }
    assert_eq!(fixture.import_deleting(&Disk).deleted, 3);
    // Put back, modified since: read again to be compared.
    for (name, bytes) in names.iter().zip(&photos) {
        write(&folder.join(name), bytes);
        File::options()
            .write(true)
            .open(folder.join(name))
            .expect("open")
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_622_894_430))
            .expect("touch");
    }
    // Cancelled once the second file is read, as when a phone is unplugged.
    let cancel = AtomicBool::new(false);
    let uri = gio::File::for_path(&fixture.card).uri();
    let scanned = scan(
        &fixture.library,
        &gio::File::for_uri(&uri),
        true,
        false,
        &cancel,
        &|step| {
            if let ScanStep::Comparing { done: 1, .. } = step {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(matches!(scanned, Err(ImportError::Cancelled)));

    // The two read are known without reading them; the third is not.
    for name in names {
        fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o000))
            .expect("unreadable");
    }
    let scan = fixture.scan_device().expect("scan");
    for name in names {
        fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o644))
            .expect("readable");
    }
    assert_eq!((scan.in_library, scan.unreadable), (2, 1));
}

#[test]
fn a_file_read_once_is_not_read_again_while_unchanged() {
    let fixture = Fixture::new();
    let folder = fixture.card.join("DCIM");
    let (first, second) = (photo(SUMMER, 10), photo(SUMMER, 60));
    write(&folder.join("IMG_1.jpg"), &first);
    write(&folder.join("IMG_2.jpg"), &second);
    let report = fixture.import_deleting(&Disk);
    assert_eq!(report.deleted, 2);
    // Put back on the device, as when the user keeps them there.
    write(&folder.join("IMG_1.jpg"), &first);
    write(&folder.join("IMG_2.jpg"), &second);
    let scan = fixture.scan_device().expect("scan");
    assert_eq!((scan.in_library, scan.new.len()), (2, 0));

    // Unreadable now, they are still known: their hashes were remembered.
    let unreadable = fs::Permissions::from_mode(0o000);
    for name in ["IMG_1.jpg", "IMG_2.jpg"] {
        fs::set_permissions(folder.join(name), unreadable.clone()).expect("unreadable");
    }
    let scan = fixture.scan_device().expect("scan");
    assert_eq!((scan.in_library, scan.unreadable), (2, 0));

    // One modified since: read again, which fails.
    fs::set_permissions(folder.join("IMG_2.jpg"), fs::Permissions::from_mode(0o644))
        .expect("readable");
    File::options()
        .write(true)
        .open(folder.join("IMG_2.jpg"))
        .expect("open")
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_622_894_430))
        .expect("touch");
    fs::set_permissions(folder.join("IMG_2.jpg"), unreadable).expect("unreadable");
    let scan = fixture.scan_device().expect("scan");
    assert_eq!((scan.in_library, scan.unreadable), (1, 1));
    for name in ["IMG_1.jpg", "IMG_2.jpg"] {
        fs::set_permissions(folder.join(name), fs::Permissions::from_mode(0o644))
            .expect("readable");
    }
}

#[test]
fn nothing_is_deleted_from_the_device_until_its_items_are_on_disk() {
    let fixture = Fixture::new();
    write(&fixture.card.join("DCIM/IMG_1.jpg"), &photo(SUMMER, 10));
    on_library(&fixture.library, |opened| {
        opened.store.set_busy_timeout(Duration::from_millis(20))
    })
    .expect("timeout");
    // A reader of the library as it was keeps the import's items in the
    // log, out of the database file.
    let reader = rusqlite::Connection::open(fixture.database()).expect("reader");
    reader.execute_batch("BEGIN").expect("begin");
    let _: i64 = reader
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .expect("read");

    let report = fixture.import_deleting(&Disk);

    drop(reader);
    assert_eq!((report.imported, report.deleted), (1, 0));
    assert_eq!(report.not_deleted.len(), 1);
    assert_eq!(relative_files(&fixture.card), ["DCIM/IMG_1.jpg"]);
    assert_eq!(fixture.paths(), ["2024/07/14/IMG_1.jpg"]);
}

#[test]
fn a_file_changed_on_the_device_after_its_copy_is_kept() {
    let fixture = Fixture::new();
    for (name, shade) in [("IMG_1.jpg", 10), ("IMG_2.jpg", 60)] {
        write(&fixture.card.join("DCIM").join(name), &photo(SUMMER, shade));
    }
    let scan = fixture.scan_device().expect("scan");
    let changed = fixture.card.join("DCIM/IMG_1.jpg");

    let report = import(
        &fixture.library,
        &scan,
        1_000,
        &Disk,
        true,
        &AtomicBool::new(false),
        &|progress| {
            // Once IMG_1 is copied, the phone rewrites it, at its size.
            if progress.files_done == 1 {
                File::options()
                    .write(true)
                    .open(&changed)
                    .and_then(|file| {
                        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_900_000_000))
                    })
                    .expect("rewrite");
            }
        },
    )
    .expect("import");

    assert_eq!((report.imported, report.deleted), (2, 1));
    assert_eq!(report.not_deleted.len(), 1);
    assert_eq!(relative_files(&fixture.card), ["DCIM/IMG_1.jpg"]);
}

#[test]
fn an_import_groups_its_dated_items_into_new_events_by_gaps_in_time() {
    let fixture = Fixture::new();
    // In the library already, on the same day, in an event of its own.
    let noon = Offset::UTC
        .to_timestamp(jiff::civil::date(2024, 7, 14).at(12, 0, 0, 0))
        .expect("a time")
        .as_second();
    let old = fixture.insert(vec![MediaItem {
        captured: Some(glister_domain::CaptureTime {
            local: LocalDateTime::from_seconds(noon),
            utc_offset: None,
        }),
        ..library_item("2024/07/14/old.jpg", 10)
    }]);
    let event = on_library(&fixture.library, move |opened| {
        let event = opened.store.insert_event(&glister_domain::Event {
            name: Some("Old".to_owned()),
            key_item: None,
        })?;
        opened.store.set_items_event(Some(event), &old)?;
        Ok(event)
    })
    .expect("event");
    let card = &fixture.card;
    // Two at the same time, then one six days later, then one undated.
    write(&card.join("DCIM/IMG_1.JPG"), &photo(SUMMER, 10));
    write(&card.join("DCIM/IMG_2.JPG"), &photo(SUMMER, 200));
    write(&card.join("DCIM/IMG_3.JPG"), &photo((2024, 7, 20), 30));
    write(&card.join("DCIM/clip.mp4"), b"not much of a video");

    let scan = fixture.scan().expect("scan");
    assert_eq!(import_all(&fixture, &scan).imported, 4);

    let (events, of_paths) = on_library(&fixture.library, |opened| {
        let events: Vec<(Option<String>, u32)> = opened
            .store
            .events()?
            .into_iter()
            .map(|summary| (summary.name, summary.item_count))
            .collect();
        let mut of_paths = Vec::new();
        for entry in opened.store.timeline()? {
            let item = opened.store.item(entry.id)?.expect("an item");
            of_paths.push((
                entry.path.as_path().to_string_lossy().into_owned(),
                item.event,
            ));
        }
        of_paths.sort();
        Ok((events, of_paths))
    })
    .expect("events");
    // The newest first: the later photo alone, the two together, and the
    // old event as it was.
    assert_eq!(events, [(None, 1), (None, 2), (Some("Old".to_owned()), 1)]);
    let event_of = |path: &str| {
        of_paths
            .iter()
            .find(|(known, _)| known.ends_with(path))
            .expect("the item")
            .1
    };
    assert_eq!(event_of("old.jpg"), Some(event));
    assert_eq!(event_of("IMG_1.JPG"), event_of("IMG_2.JPG"));
    assert_ne!(event_of("IMG_1.JPG"), event_of("IMG_3.JPG"));
    assert!(event_of("IMG_1.JPG").is_some() && event_of("IMG_3.JPG").is_some());
    // Without a capture time, the clip joins no event.
    assert_eq!(event_of("clip.mp4"), None);
}

/// Writes a photo of `shade` at `path`, last modified `seconds` after
/// 2024-01-01 00:00 UTC.
fn photo_modified(path: &Path, shade: u8, seconds: u64) {
    write(path, &photo(SUMMER, shade));
    File::options()
        .write(true)
        .open(path)
        .expect("photo")
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_704_067_200 + seconds))
        .expect("modified");
}

/// [`photo_modified`] `days` days after 2024-01-01.
fn photo_of_day(path: &Path, shade: u8, days: u64) {
    photo_modified(path, shade, days * 86_400);
}

/// The names of the new files of `scan`, in its order.
fn new_names(scan: &Scan) -> Vec<String> {
    scan.new
        .iter()
        .map(|file| {
            file.path
                .file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[test]
fn a_device_folder_leaves_unread_what_it_imported_before() {
    let fixture = Fixture::new();
    let dcim = fixture.card.join("DCIM");
    photo_of_day(&dcim.join("b.jpg"), 20, 10);
    photo_of_day(&dcim.join("a.jpg"), 10, 0);

    let scan = fixture.scan_marked(false);
    // Oldest first.
    assert_eq!(new_names(&scan), ["a.jpg", "b.jpg"]);
    import_all(&fixture, &scan);

    // One older than the newest imported, one within the margin of it, one
    // newer.
    photo_of_day(&dcim.join("c.jpg"), 30, 5);
    photo_modified(&dcim.join("d.jpg"), 40, 10 * 86_400 - 3_600);
    photo_of_day(&dcim.join("e.jpg"), 50, 11);

    let scan = fixture.scan_marked(false);
    assert_eq!(scan.imported_before, 2, "a and c");
    assert_eq!(scan.in_library, 1, "b, within the margin, is compared");
    assert_eq!(new_names(&scan), ["d.jpg", "e.jpg"]);

    // Checking all the files finds the one left behind.
    let scan = fixture.scan_marked(true);
    assert_eq!(scan.imported_before, 0);
    assert_eq!(scan.in_library, 2);
    assert_eq!(new_names(&scan), ["c.jpg", "d.jpg", "e.jpg"]);
}

#[test]
fn a_device_folder_mark_stays_before_the_files_left() {
    let fixture = Fixture::new();
    let dcim = fixture.card.join("DCIM");
    photo_of_day(&dcim.join("1.jpg"), 10, 0);
    photo_of_day(&dcim.join("2.jpg"), 20, 10);
    photo_of_day(&dcim.join("3.jpg"), 30, 20);

    // The second left out of the choice.
    let scan = fixture.scan_marked(false);
    import_all(&fixture, &scan.chosen(|index| index != 1));

    let scan = fixture.scan_marked(false);
    assert_eq!(scan.imported_before, 1, "the first");
    assert_eq!(scan.in_library, 1, "the third");
    assert_eq!(new_names(&scan), ["2.jpg"]);

    // A mark later than now, a clock that went back, is none.
    let key = String::from(gio::File::for_path(dcim.canonicalize().expect("dcim")).uri());
    fixture
        .library
        .run(move |opened| opened.store.advance_device_marks(&[(key, i64::MAX / 2)]))
        .recv_blocking()
        .expect("library")
        .expect("mark");
    let scan = fixture.scan_marked(false);
    assert_eq!(scan.imported_before, 0);
    assert_eq!(new_names(&scan), ["2.jpg"]);
}

#[test]
fn a_repeated_file_holds_its_folder_mark_back() {
    let fixture = Fixture::new();
    let dcim = fixture.card.join("DCIM");
    // The same bytes twice; the newer is the one offered.
    photo_of_day(&dcim.join("a.jpg"), 10, 10);
    photo_of_day(&dcim.join("z.jpg"), 10, 1);
    let scan = fixture.scan_marked(false);
    assert_eq!((scan.repeated, new_names(&scan).len()), (1, 1));

    // The one offered goes from the device before any import.
    let offered = scan.new[0].path.clone();
    fs::remove_file(fixture.card.join(&offered)).expect("remove");
    let scan = fixture.scan_marked(false);
    assert_eq!(scan.imported_before, 0);
    assert_eq!(new_names(&scan).len(), 1);
}

#[test]
fn files_picked_are_read_alone_and_a_folder_picked_whole() {
    let fixture = Fixture::new();
    let card = &fixture.card;
    write(&card.join("IMG_1.jpg"), &photo(SUMMER, 10));
    write(&card.join("IMG_1.jpg.xmp"), b"<x:xmpmeta/>");
    write(&card.join("IMG_2.jpg"), &photo(SUMMER, 20));
    write(&card.join("notes.txt"), b"notes");
    write(&card.join("trip/IMG_3.jpg"), &photo(SUMMER, 30));
    write(&card.join("trip/day/IMG_4.jpg"), &photo(SUMMER, 40));
    write(&card.join("other/IMG_5.jpg"), &photo(SUMMER, 50));
    let before = tree(card);

    let scan = scan_files(
        &fixture.library,
        &[
            card.join("IMG_1.jpg"),
            card.join("notes.txt"),
            card.join("trip"),
            // Read once, with its folder.
            card.join("trip/IMG_3.jpg"),
            card.join("gone.jpg"),
        ],
        &AtomicBool::new(false),
        &|_| {},
    )
    .expect("scan");

    let mut paths: Vec<&Path> = scan.new.iter().map(|file| file.path.as_path()).collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            Path::new("IMG_1.jpg"),
            Path::new("trip/IMG_3.jpg"),
            Path::new("trip/day/IMG_4.jpg"),
        ]
    );
    let first = scan
        .new
        .iter()
        .find(|file| file.path == Path::new("IMG_1.jpg"))
        .expect("the file picked");
    assert!(first.sidecar.is_some(), "its sidecar comes with it");
    assert_eq!((scan.unsupported, scan.unreadable), (1, 1));
    assert_eq!(tree(card), before, "reading changes nothing");

    // A file of the library folder is in the library already.
    write(&fixture.root.join("2024/held.jpg"), &photo(SUMMER, 60));
    assert!(matches!(
        scan_files(
            &fixture.library,
            &[card.join("IMG_2.jpg"), fixture.root.join("2024/held.jpg")],
            &AtomicBool::new(false),
            &|_| {},
        ),
        Err(ImportError::InsideLibrary)
    ));
}
