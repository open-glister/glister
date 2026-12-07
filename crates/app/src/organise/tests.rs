// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Organising a library in a temporary folder: where each file goes, a
//! name that is taken, a sidecar moving with its file, a disk refused, and
//! a crash at every step of a run, after which the library still resolves
//! every item and the next run ends as an uninterrupted one would.

use std::{
    collections::BTreeMap,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize},
    },
    time::{Duration, UNIX_EPOCH},
};

use glister_domain::{
    CaptureFacts, CaptureTime, LocalDateTime, MediaItem, MediaKind, Orientation, PixelSize,
};
use glister_library_store::FileIdentity;
use jiff::{civil::date, tz::Offset};

use super::*;
use crate::folder_import::set_library_folder;
use files::Disk;

/// An item at `path`, captured at noon on `day` if given.
fn item(path: &str, day: Option<(i16, i8, i8)>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 10,
        mime_type: "image/jpeg".to_owned(),
        captured: day.map(|(year, month, day)| CaptureTime {
            local: LocalDateTime::from_seconds(
                Offset::UTC
                    .to_timestamp(date(year, month, day).at(12, 0, 0, 0))
                    .expect("in range")
                    .as_second(),
            ),
            utc_offset: None,
        }),
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(4, 3),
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

/// Every file under `folder`, hidden ones too, by its path under it, with
/// its bytes. Folders are left out: one a crash left empty is harmless.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next).expect("list") {
            let path = entry.expect("entry").path();
            if fs::symlink_metadata(&path).expect("metadata").is_dir() {
                folders.push(path);
            } else {
                let name = path
                    .strip_prefix(folder)
                    .expect("under")
                    .to_string_lossy()
                    .into_owned();
                files.insert(name, fs::read(&path).expect("read"));
            }
        }
    }
    files
}

/// How many folders of a check of the disk are in `root`.
fn probe_folders(root: &Path) -> usize {
    fs::read_dir(root)
        .expect("list")
        .filter(|entry| {
            let name = entry.as_ref().expect("entry").file_name();
            name.to_string_lossy().starts_with(".glister-probe-")
        })
        .count()
}

/// A library in a temporary folder, its files written.
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    library: Library,
    ids: Vec<MediaItemId>,
}

impl Fixture {
    /// A library of `items`, each file holding its path, with a sidecar
    /// for those in `sidecars`, and `others`, files no item holds.
    fn new(items: &[MediaItem], sidecars: &[&str], others: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        fs::create_dir_all(&root).expect("library folder");
        let root = root.canonicalize().expect("canonical");
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        let write = |path: &str, bytes: &[u8]| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("folders");
            fs::write(path, bytes).expect("write");
        };
        for item in items {
            let path = item.path.as_path().to_string_lossy().into_owned();
            write(&path, path.as_bytes());
        }
        for sidecar in sidecars {
            write(
                &format!("{sidecar}.xmp"),
                format!("sidecar of {sidecar}").as_bytes(),
            );
        }
        for other in others {
            write(other, format!("not an item: {other}").as_bytes());
        }
        let items = items.to_vec();
        let ids = library
            .run(move |opened| opened.store.insert_items(&items))
            .recv_blocking()
            .expect("library")
            .expect("insert");
        Self {
            _dir: dir,
            root,
            library,
            ids,
        }
    }

    fn keep_organised(&self, on: bool) {
        self.library
            .run(move |opened| opened.store.set_keep_organised(on))
            .recv_blocking()
            .expect("library")
            .expect("set");
    }

    fn run(&self, files: &dyn FileSystem) -> Result<Report, OrganiseError> {
        let (pause, stop) = (AtomicBool::new(false), AtomicBool::new(false));
        run(&self.library, files, &pause, &stop, &|_| {})
    }

    /// Each item's path, by item.
    fn paths(&self) -> BTreeMap<MediaItemId, String> {
        self.library
            .run(|opened| opened.store.stored_files())
            .recv_blocking()
            .expect("library")
            .expect("files")
            .into_iter()
            .map(|file| (file.id, file.path.as_path().to_string_lossy().into_owned()))
            .collect()
    }

    fn journal(&self) -> Vec<FileMove> {
        self.library
            .run(|opened| opened.store.journaled_moves())
            .recv_blocking()
            .expect("library")
            .expect("journal")
    }

    /// Every item's file is at its path, holding its own bytes: what it
    /// was written with, its first path.
    fn assert_resolvable(&self, first: &BTreeMap<MediaItemId, String>) {
        for (id, path) in self.paths() {
            assert_eq!(
                fs::read(self.root.join(&path)).ok(),
                Some(first[&id].as_bytes().to_vec()),
                "item {} at {path}",
                id.get()
            );
        }
    }
}

/// The file system of the computer, but for what a disk of `kind` says.
struct Kind(u32);

impl FileSystem for Kind {
    fn kind(&self, _: &Path) -> io::Result<u32> {
        Ok(self.0)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.make_folder(folder)
    }
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.remove_folder(folder)
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        Disk.write_new(path, bytes)
    }
    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        Disk.link(from, to)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Disk.rename(from, to)
    }
    fn unlink(&self, path: &Path) -> io::Result<()> {
        Disk.unlink(path)
    }
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.sync_folder(folder)
    }
}

/// A disk whose hard links fail, as FAT's do, or replace a taken name.
enum Links {
    Fail,
    Replace,
}

impl FileSystem for Links {
    fn kind(&self, folder: &Path) -> io::Result<u32> {
        Disk.kind(folder)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.make_folder(folder)
    }
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.remove_folder(folder)
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        Disk.write_new(path, bytes)
    }
    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        match self {
            Self::Fail => Err(io::Error::from(io::ErrorKind::Unsupported)),
            Self::Replace => {
                let _ = fs::remove_file(to);
                Disk.link(from, to)
            }
        }
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        Disk.rename(from, to)
    }
    fn unlink(&self, path: &Path) -> io::Result<()> {
        Disk.unlink(path)
    }
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.sync_folder(folder)
    }
}

/// A disk no one may touch.
struct Untouchable;

impl FileSystem for Untouchable {
    fn kind(&self, _: &Path) -> io::Result<u32> {
        Err(io::Error::other("the disk was asked its type"))
    }
    fn make_folder(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn remove_folder(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn write_new(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn link(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn rename(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn unlink(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
    fn sync_folder(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::other("touched"))
    }
}

/// The computer's disks, but the process dies (a panic the test catches)
/// as the change numbered `at` is about to be made, counting from 0.
pub(crate) struct Crashing {
    at: usize,
    changes: AtomicUsize,
}

/// What a [`Crashing`] disk dies with.
pub(crate) struct Crash;

impl Crashing {
    pub(crate) fn new(at: usize) -> Self {
        Self {
            at,
            changes: AtomicUsize::new(0),
        }
    }

    fn change(&self) {
        if self.changes.fetch_add(1, Ordering::Relaxed) == self.at {
            // Unwinds without the panic hook: no message per crash.
            std::panic::resume_unwind(Box::new(Crash));
        }
    }
}

impl FileSystem for Crashing {
    fn kind(&self, folder: &Path) -> io::Result<u32> {
        Disk.kind(folder)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        self.change();
        Disk.make_folder(folder)
    }
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        self.change();
        Disk.remove_folder(folder)
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.change();
        Disk.write_new(path, bytes)
    }
    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.change();
        Disk.link(from, to)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.change();
        Disk.rename(from, to)
    }
    fn unlink(&self, path: &Path) -> io::Result<()> {
        self.change();
        Disk.unlink(path)
    }
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        self.change();
        Disk.sync_folder(folder)
    }
}

const SUMMER: (i16, i8, i8) = (2024, 7, 14);
const SPRING: (i16, i8, i8) = (2019, 5, 3);

fn identity(path: &Path) -> FileIdentity {
    files::identity(&fs::symlink_metadata(path).expect("metadata"))
}

#[test]
fn files_move_into_their_day_folder_with_their_sidecars() {
    let mut trashed = item("Trash/d.jpg", Some(SUMMER));
    trashed.trashed_at_unix = Some(1);
    let fixture = Fixture::new(
        &[
            item("Shotwell/a.jpg", Some(SUMMER)),
            item("Old/Deep/b.mp4", Some(SPRING)),
            item("2024/07/14/c.jpg", Some(SUMMER)),
            trashed,
        ],
        &["Shotwell/a.jpg"],
        &["Shotwell/notes.txt"],
    );
    let file = identity(&fixture.root.join("Shotwell/a.jpg"));
    fixture.keep_organised(true);

    let report = fixture.run(&Disk).expect("organised");

    assert_eq!(report.moved, 2);
    assert!(report.failed.is_empty() && !report.stopped);
    let ids = &fixture.ids;
    assert_eq!(
        fixture.paths(),
        BTreeMap::from([
            (ids[0], "2024/07/14/a.jpg".to_owned()),
            (ids[1], "2019/05/03/b.mp4".to_owned()),
            (ids[2], "2024/07/14/c.jpg".to_owned()),
            (ids[3], "Trash/d.jpg".to_owned()),
        ])
    );
    assert_eq!(
        tree(&fixture.root).into_keys().collect::<Vec<_>>(),
        [
            "2019/05/03/b.mp4",
            "2024/07/14/a.jpg",
            "2024/07/14/a.jpg.xmp",
            "2024/07/14/c.jpg",
            "Shotwell/notes.txt",
            "Trash/d.jpg",
        ]
    );
    // Moved, not copied: the same file, under its one new name.
    assert_eq!(identity(&fixture.root.join("2024/07/14/a.jpg")), file);
    assert_eq!(
        fs::read(fixture.root.join("2024/07/14/a.jpg.xmp")).expect("sidecar"),
        b"sidecar of Shotwell/a.jpg"
    );
    // The folders the files left are gone once empty, the others stay.
    assert!(!fixture.root.join("Old").exists());
    assert!(fixture.root.join("Shotwell").is_dir());
    assert!(fixture.journal().is_empty());

    // Organised, it stays as it is.
    assert_eq!(fixture.run(&Disk).expect("again"), Report::default());
}

#[test]
fn a_name_taken_gets_the_next_free_one() {
    let fixture = Fixture::new(
        &[
            item("a/IMG.jpg", Some(SUMMER)),
            item("b/IMG.jpg", Some(SUMMER)),
            // An item whose file is missing keeps its name.
            item("2024/07/14/x.jpg", Some(SUMMER)),
            item("c/x.jpg", Some(SUMMER)),
        ],
        &[],
        // A file no item holds, and a sidecar no file has.
        &["2024/07/14/IMG.jpg", "2024/07/14/IMG-1.jpg.xmp"],
    );
    fs::remove_file(fixture.root.join("2024/07/14/x.jpg")).expect("lose a file");
    let before = tree(&fixture.root);
    fixture.keep_organised(true);

    let report = fixture.run(&Disk).expect("organised");

    assert_eq!((report.moved, report.missing), (3, 0));
    let paths = fixture.paths();
    assert_eq!(paths[&fixture.ids[0]], "2024/07/14/IMG-2.jpg");
    assert_eq!(paths[&fixture.ids[1]], "2024/07/14/IMG-3.jpg");
    assert_eq!(paths[&fixture.ids[2]], "2024/07/14/x.jpg");
    assert_eq!(paths[&fixture.ids[3]], "2024/07/14/x-1.jpg");
    // Nothing was replaced.
    let after = tree(&fixture.root);
    for name in ["2024/07/14/IMG.jpg", "2024/07/14/IMG-1.jpg.xmp"] {
        assert_eq!(after[name], before[name], "{name}");
    }
    assert_eq!(after["2024/07/14/IMG-2.jpg"], b"a/IMG.jpg");
}

#[test]
fn an_item_without_a_date_goes_by_its_files_modification_time() {
    let fixture = Fixture::new(&[item("scan.tif", None)], &[], &[]);
    let modified = UNIX_EPOCH + Duration::from_secs(1_400_000_000);
    fs::File::options()
        .write(true)
        .open(fixture.root.join("scan.tif"))
        .expect("open")
        .set_modified(modified)
        .expect("date");
    let day = local_date(modified, &TimeZone::system())
        .and_then(day_path)
        .expect("a day");
    fixture.keep_organised(true);

    assert_eq!(fixture.run(&Disk).expect("organised").moved, 1);

    assert_eq!(
        fixture.paths()[&fixture.ids[0]],
        format!("{}/scan.tif", day.as_path().display())
    );
    let moved = fs::metadata(day.resolve(&fixture.root).join("scan.tif")).expect("moved");
    assert_eq!(moved.modified().expect("time"), modified, "a move keeps it");
}

#[test]
fn files_left_alone_are_never_touched() {
    let fixture = Fixture::new(&[item("a.jpg", Some(SUMMER))], &["a.jpg"], &[]);
    let before = tree(&fixture.root);

    // Not even the disk's type is asked, nor a probe made.
    assert_eq!(fixture.run(&Untouchable), Ok(Report::default()));

    assert_eq!(tree(&fixture.root), before);
    assert_eq!(fixture.paths()[&fixture.ids[0]], "a.jpg");
}

#[test]
fn a_disk_that_cannot_move_files_safely_is_refused() {
    for (kind, name) in [
        (0xFF53_4D42, "a network share (SMB)"),
        (0xFE53_4D42, "a network share (SMB)"),
        (0x517B, "a network share (SMB)"),
        (0x6573_5546, "a FUSE file system"),
        (0x4D44, "a FAT file system"),
        (0x2011_BAB0, "an exFAT file system"),
    ] {
        let fixture = Fixture::new(&[item("a.jpg", Some(SUMMER))], &[], &[]);
        fixture.keep_organised(true);
        let before = tree(&fixture.root);

        assert_eq!(
            fixture.run(&Kind(kind)),
            Err(OrganiseError::Unsupported(Unsupported::Kind(name)))
        );
        assert_eq!(
            check(&fixture.library, &Kind(kind)),
            Err(OrganiseError::Unsupported(Unsupported::Kind(name)))
        );
        assert_eq!(tree(&fixture.root), before, "{name}: nothing moved");
    }
    // Disks whose links fail, or replace a name, fail the probe, which
    // leaves nothing behind.
    for (links, step) in [
        (Links::Fail, "giving a file a second name"),
        (Links::Replace, "refusing a link onto a taken name"),
    ] {
        let fixture = Fixture::new(&[item("a.jpg", Some(SUMMER))], &[], &[]);
        fixture.keep_organised(true);
        let before = tree(&fixture.root);

        let refused = fixture.run(&links);

        assert!(
            matches!(&refused, Err(OrganiseError::Unsupported(Unsupported::Probe(failed, _))) if *failed == step),
            "{refused:?}"
        );
        assert_eq!(tree(&fixture.root), before);
        assert_eq!(probe_folders(&fixture.root), 0);
    }
    // The computer's own disk passes, and what looks like a check's
    // folder, made by someone else, keeps its files.
    let fixture = Fixture::new(&[], &[], &[".glister-probe/file", ".glister-probe-1/link"]);
    let before = tree(&fixture.root);
    assert_eq!(check(&fixture.library, &Disk), Ok(()));
    assert_eq!(tree(&fixture.root), before);
    assert_eq!(probe_folders(&fixture.root), 1);
}

#[test]
fn a_crash_at_any_step_leaves_every_item_resolvable_and_the_next_run_finishes() {
    let items = [
        item("Shotwell/a.jpg", Some(SUMMER)),
        item("Shotwell/b.jpg", Some(SUMMER)),
        item("Old/c.jpg", Some(SPRING)),
        item("2024/07/14/d.jpg", Some(SUMMER)),
    ];
    let sidecars = ["Shotwell/a.jpg", "Old/c.jpg"];
    // A name taken, so that b.jpg is renamed.
    let others = ["2024/07/14/b.jpg"];
    let reference = Fixture::new(&items, &sidecars, &others);
    let first = reference.paths();
    reference.keep_organised(true);
    reference.run(&Disk).expect("organised");
    let (paths, files) = (reference.paths(), tree(&reference.root));
    assert_eq!(paths[&reference.ids[1]], "2024/07/14/b-1.jpg");

    let mut crashes = 0;
    for at in 0.. {
        let fixture = Fixture::new(&items, &sidecars, &others);
        fixture.keep_organised(true);
        let crashing = Crashing::new(at);
        let outcome = catch_unwind(AssertUnwindSafe(|| fixture.run(&crashing)));
        let crashed = match outcome {
            Ok(report) => {
                report.expect("organised");
                false
            }
            Err(panic) if panic.is::<Crash>() => true,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        fixture.assert_resolvable(&first);

        fixture.run(&Disk).expect("the next run");

        assert_eq!(fixture.paths(), paths, "crash at change {at}");
        // A crash during the check of the disk leaves its folder: no
        // later check removes what it did not make itself.
        let mut left = tree(&fixture.root);
        left.retain(|name, _| !name.starts_with(".glister-probe-"));
        assert_eq!(left, files, "crash at change {at}");
        assert!(fixture.journal().is_empty(), "crash at change {at}");
        if !crashed {
            break;
        }
        crashes += 1;
    }
    // The probe, the links, the syncs, the names set aside and removed,
    // the folders pruned: each one a crash point.
    assert!(crashes > 20, "{crashes} crash points");
}

#[test]
fn a_move_whose_item_points_elsewhere_now_is_undone() {
    let fixture = Fixture::new(
        &[item("a.jpg", Some(SUMMER)), item("b.jpg", Some(SUMMER))],
        &["a.jpg"],
        &[],
    );
    let root = fixture.root.clone();
    let (a, b) = (root.join("a.jpg"), root.join("b.jpg"));
    let moves = vec![
        // A crash came once both were linked; then a was relinked, and b
        // removed from the library.
        FileMove {
            item: fixture.ids[0],
            from: RelativePath::new("a.jpg").expect("path"),
            to: RelativePath::new("2024/07/14/a.jpg").expect("path"),
            file: identity(&a),
            sidecar: Some(identity(&sidecar_path(&a))),
        },
        FileMove {
            item: fixture.ids[1],
            from: RelativePath::new("b.jpg").expect("path"),
            to: RelativePath::new("2024/07/14/b.jpg").expect("path"),
            file: identity(&b),
            sidecar: None,
        },
    ];
    fs::create_dir_all(root.join("2024/07/14")).expect("day");
    for file_move in &moves {
        link(&Disk, &root, file_move).expect("linked");
    }
    let (journaled, relinked) = (moves.clone(), fixture.ids[0]);
    let removed = fixture.ids[1];
    fixture
        .library
        .run(move |opened| {
            opened.store.journal_moves(&journaled)?;
            opened
                .store
                .relink(&[(relinked, RelativePath::new("elsewhere.jpg").expect("path"))])?;
            opened.store.remove_missing(&[removed], |_| true)
        })
        .recv_blocking()
        .expect("library")
        .expect("changed");

    // In either mode, the journal is settled.
    let report = fixture.run(&Disk).expect("settled");

    assert_eq!(report.moved, 0);
    assert_eq!(
        tree(&root).into_keys().collect::<Vec<_>>(),
        ["a.jpg", "a.jpg.xmp", "b.jpg"]
    );
    assert_eq!(fixture.paths()[&fixture.ids[0]], "elsewhere.jpg");
    assert!(fixture.journal().is_empty());
}

#[test]
fn a_paused_run_waits_and_a_stopped_one_ends() {
    let fixture = Fixture::new(
        &[item("a.jpg", Some(SUMMER)), item("b.jpg", Some(SPRING))],
        &[],
        &[],
    );
    fixture.keep_organised(true);
    let (pause, stop) = (Arc::new(AtomicBool::new(true)), AtomicBool::new(true));

    // Stopped before it began: nothing moves.
    let report = run(&fixture.library, &Disk, &pause, &stop, &|_| {}).expect("stopped");
    assert!(report.stopped);
    assert_eq!(fixture.paths()[&fixture.ids[0]], "a.jpg");

    stop.store(false, Ordering::Relaxed);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (library, paused, progress) = (
        fixture.library.clone(),
        Arc::clone(&pause),
        Arc::clone(&seen),
    );
    let running = thread::spawn(move || {
        let stop = AtomicBool::new(false);
        run(&library, &Disk, &paused, &stop, &|done| {
            progress.lock().expect("progress").push(done);
        })
    });
    thread::sleep(Duration::from_millis(300));
    assert_eq!(fixture.paths()[&fixture.ids[0]], "a.jpg", "paused");
    pause.store(false, Ordering::Relaxed);
    let report = running.join().expect("ran").expect("organised");

    assert_eq!((report.moved, report.stopped), (2, false));
    assert_eq!(
        *seen.lock().expect("progress"),
        [
            Progress {
                done: 0,
                total: 2,
                moved: 0
            },
            Progress {
                done: 2,
                total: 2,
                moved: 2
            },
        ]
    );
}

#[test]
fn a_run_stops_once_the_library_folder_changed() {
    let fixture = Fixture::new(
        &[item("a.jpg", Some(SUMMER)), item("b.jpg", Some(SPRING))],
        &["a.jpg"],
        &[],
    );
    fixture.keep_organised(true);
    let before = tree(&fixture.root);
    let elsewhere = fixture.root.with_file_name("elsewhere");
    fs::create_dir(&elsewhere).expect("another folder");
    let (pause, stop) = (AtomicBool::new(false), AtomicBool::new(false));

    // The folder changes between the plan of the run and its first batch.
    let report = run(&fixture.library, &Disk, &pause, &stop, &|_| {
        let elsewhere = elsewhere.clone();
        fixture
            .library
            .run(move |opened| {
                opened.store.change_library_root(&elsewhere)?;
                opened.root = Some(elsewhere);
                StoreResult::Ok(())
            })
            .recv_blocking()
            .expect("library")
            .expect("changed");
    })
    .expect("ran");

    assert!(report.stopped);
    assert_eq!(report.moved, 0);
    assert_eq!(tree(&fixture.root), before, "nothing moved");
    assert_eq!(fixture.paths()[&fixture.ids[0]], "a.jpg");
    assert!(fixture.journal().is_empty());
}

#[test]
fn a_name_is_removed_only_while_the_files_other_name_holds_it() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let (old, new, aside) = (
        dir.path().join("old.jpg"),
        dir.path().join("new.jpg"),
        dir.path().join(".aside"),
    );
    fs::write(&old, b"bytes").expect("write");
    let file = identity(&old);

    // The new name is gone: the old one stays, the only one left.
    assert!(files::remove(&Disk, &old, &aside, &new, file).is_err());
    assert_eq!(fs::read(&old).expect("kept"), b"bytes");
    assert!(!aside.exists());

    // Another file at the new name does not hold it either.
    fs::write(&new, b"other").expect("write");
    assert!(files::remove(&Disk, &old, &aside, &new, file).is_err());
    assert!(old.exists());

    fs::remove_file(&new).expect("remove");
    fs::hard_link(&old, &new).expect("link");
    assert_eq!(
        files::remove(&Disk, &old, &aside, &new, file).ok(),
        Some(true)
    );
    assert!(!old.exists() && !aside.exists());
    assert_eq!(fs::read(&new).expect("moved"), b"bytes");
}

/// A disk that names no picture a second time and renames nothing: a
/// sidecar is linked, its picture is not, and no name is removed.
struct Stuck;

impl FileSystem for Stuck {
    fn kind(&self, folder: &Path) -> io::Result<u32> {
        Disk.kind(folder)
    }
    fn make_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.make_folder(folder)
    }
    fn remove_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.remove_folder(folder)
    }
    fn write_new(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        Disk.write_new(path, bytes)
    }
    fn link(&self, from: &Path, to: &Path) -> io::Result<()> {
        if from.extension().is_some_and(|extension| extension == "jpg") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Disk.link(from, to)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        // The check of the disk passes: only pictures are stuck.
        if from.ends_with("file") {
            return Disk.rename(from, to);
        }
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
    fn unlink(&self, path: &Path) -> io::Result<()> {
        Disk.unlink(path)
    }
    fn sync_folder(&self, folder: &Path) -> io::Result<()> {
        Disk.sync_folder(folder)
    }
}

#[test]
fn a_move_that_cannot_be_settled_stays_journaled_until_a_run_settles_it() {
    let fixture = Fixture::new(&[item("a/x.jpg", Some(SUMMER))], &["a/x.jpg"], &[]);
    fixture.keep_organised(true);
    let first = fixture.paths();

    // The sidecar got its new name, the picture did not, and the
    // sidecar's new name cannot be removed: the move is not settled.
    // The run after plans no second move for the item.
    for _ in 0..2 {
        let report = fixture.run(&Stuck).expect("run");
        assert_eq!(report.moved, 0);
        assert!(!report.failed.is_empty());
        assert_eq!(fixture.journal().len(), 1);
        assert_eq!(fixture.paths(), first);
        assert!(fixture.root.join("2024/07/14/x.jpg.xmp").exists());
    }

    // A disk that works again settles it, then moves the picture.
    let report = fixture.run(&Disk).expect("settled");
    assert_eq!(report.moved, 1);
    assert!(report.failed.is_empty());
    assert!(fixture.journal().is_empty());
    assert_eq!(
        tree(&fixture.root).into_keys().collect::<Vec<_>>(),
        ["2024/07/14/x.jpg", "2024/07/14/x.jpg.xmp"]
    );
}

#[test]
fn a_file_in_a_folder_linked_from_outside_the_library_stays() {
    let fixture = Fixture::new(&[item("inside/a.jpg", Some(SUMMER))], &[], &[]);
    // Beside the library folder, on the same disk, and linked into it.
    let outside = fixture.root.parent().expect("parent").join("outside");
    fs::create_dir_all(outside.join("deep")).expect("folders");
    fs::write(outside.join("deep/b.jpg"), b"outside").expect("write");
    std::os::unix::fs::symlink(&outside, fixture.root.join("linked")).expect("link");
    let linked = fixture
        .library
        .run(|opened| {
            opened
                .store
                .insert_items(&[item("linked/deep/b.jpg", Some(SUMMER))])
        })
        .recv_blocking()
        .expect("library")
        .expect("insert")[0];
    fixture.keep_organised(true);

    let report = fixture.run(&Disk).expect("organised");

    assert_eq!((report.moved, report.failed.len()), (1, 1));
    assert_eq!(fixture.paths()[&linked], "linked/deep/b.jpg");
    assert_eq!(
        fs::read(outside.join("deep/b.jpg")).expect("kept"),
        b"outside"
    );
    assert!(!fixture.root.join("2024/07/14/b.jpg").exists());
    assert!(fixture.journal().is_empty());
}
