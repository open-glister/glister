// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The library folder of a library in a temporary folder: the files found
//! in it added where they are, and the folder changed once moved.

use std::{io, path::Path};

use glister_domain::MediaItem;

use super::{
    super::tests::{Fixture, SUMMER, library_item, photo, write},
    *,
};
use crate::organise::files::Disk;

/// A disk no one may ask anything.
struct Untouchable;

impl FileSystem for Untouchable {
    fn kind(&self, _: &Path) -> io::Result<u32> {
        Err(io::Error::other("touched"))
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

impl Fixture {
    fn all_items(&self) -> Vec<MediaItem> {
        let mut items: Vec<MediaItem> = self
            .library
            .run(|opened| {
                let ids: Vec<MediaItemId> = opened
                    .store
                    .stored_files()?
                    .into_iter()
                    .map(|file| file.id)
                    .collect();
                ids.into_iter()
                    .map(|id| opened.store.item(id).map(|item| item.expect("item")))
                    .collect::<Result<Vec<_>, _>>()
            })
            .recv_blocking()
            .expect("library")
            .expect("items");
        items.sort_by(|a, b| a.path.cmp(&b.path));
        items
    }

    fn root_now(&self) -> Option<PathBuf> {
        self.library
            .run(|opened| opened.root.clone())
            .recv_blocking()
            .expect("library")
    }

    fn keep_organised(&self) {
        self.library
            .run(|opened| opened.store.set_keep_organised(true))
            .recv_blocking()
            .expect("library")
            .expect("set");
    }
}

fn scan(fixture: &Fixture) -> Scan {
    scan_library_folder(&fixture.library, &AtomicBool::new(false), &|_| {}).expect("scan")
}

fn add(fixture: &Fixture, scan: &Scan) -> Added {
    add_found(&fixture.library, scan, 2_000, &AtomicBool::new(false)).expect("add")
}

#[test]
fn files_found_in_the_library_folder_are_added_where_they_are() {
    let fixture = Fixture::new();
    let held = photo(SUMMER, 10);
    write(&fixture.root.join("a.jpg"), &held);
    fixture.insert(vec![library_item("a.jpg", held.len() as u64)]);
    write(&fixture.root.join("Holiday/b.jpg"), &photo(SUMMER, 20));
    // A copy of an item's file, a document, and a hidden folder's photo.
    write(&fixture.root.join("Holiday/copy of a.jpg"), &held);
    write(&fixture.root.join("Holiday/notes.txt"), b"notes");
    write(&fixture.root.join(".cache/c.jpg"), &photo(SUMMER, 30));
    let files = |root: &Path| {
        let mut found = Vec::new();
        let mut folders = vec![root.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).expect("list") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    found.push((path.clone(), fs::read(&path).expect("read")));
                }
            }
        }
        found.sort();
        found
    };
    let before = files(&fixture.root);

    let found = scan(&fixture);

    assert_eq!(
        found
            .new
            .iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>(),
        [PathBuf::from("Holiday/b.jpg")]
    );
    assert_eq!((found.in_library, found.unsupported), (1, 1));

    let added = add(&fixture, &found);

    assert_eq!(
        added,
        Added {
            added: 1,
            unreadable: 0,
            cancelled: false
        }
    );
    let items = fixture.all_items();
    assert_eq!(items.len(), 2);
    let b = items
        .iter()
        .find(|item| item.path == RelativePath::new("Holiday/b.jpg").expect("path"))
        .expect("added");
    // Read as the indexer reads it: its date, its size.
    assert_eq!(
        b.captured
            .and_then(|captured| crate::folder_import::wall_clock_date(captured.local)),
        Some((2024, 7, 14))
    );
    assert_eq!(b.pixel_size, glister_domain::PixelSize::new(64, 48));
    assert_eq!(b.import_batch, 2_000);
    let unread = fixture
        .library
        .run(|opened| opened.store.unread_files())
        .recv_blocking()
        .expect("library")
        .expect("unread");
    assert!(unread.iter().all(|file| file.path != b.path), "read once");
    // Nothing moved, nothing copied.
    assert_eq!(files(&fixture.root), before);
    // Found again, it is held.
    assert!(scan(&fixture).new.is_empty());
}

#[test]
fn a_file_an_item_holds_by_the_time_it_is_added_is_not_added_twice() {
    let fixture = Fixture::new();
    write(&fixture.root.join("b.jpg"), &photo(SUMMER, 20));
    let found = scan(&fixture);
    assert_eq!(found.new.len(), 1);
    fixture.insert(vec![library_item("b.jpg", 1)]);

    assert_eq!(add(&fixture, &found).added, 0);

    assert_eq!(fixture.all_items().len(), 1);
}

#[test]
fn a_file_gone_since_the_scan_is_not_added() {
    let fixture = Fixture::new();
    write(&fixture.root.join("b.jpg"), &photo(SUMMER, 20));
    let found = scan(&fixture);
    fs::remove_file(fixture.root.join("b.jpg")).expect("remove");

    assert_eq!(add(&fixture, &found).unreadable, 1);

    assert!(fixture.all_items().is_empty());
}

/// A fixture whose library holds `a.jpg` and `Old/b.jpg`, and a folder
/// beside its library folder to move it to.
fn moved_library() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    for (path, shade) in [("a.jpg", 1), ("Old/b.jpg", 2)] {
        let bytes = photo(SUMMER, shade);
        write(&fixture.root.join(path), &bytes);
        fixture.insert(vec![library_item(path, bytes.len() as u64)]);
    }
    let elsewhere = fixture.root.with_file_name("elsewhere");
    (fixture, elsewhere)
}

fn copy_tree(from: &Path, to: &Path) {
    for path in ["a.jpg", "Old/b.jpg"] {
        write(&to.join(path), &fs::read(from.join(path)).expect("read"));
    }
}

#[test]
fn a_library_folder_moved_or_copied_elsewhere_is_followed() {
    // Moved: the old folder is gone.
    let (fixture, elsewhere) = moved_library();
    fs::rename(&fixture.root, &elsewhere).expect("move");

    change_library_folder(&fixture.library, elsewhere.clone(), &Disk).expect("changed");

    let canonical = elsewhere.canonicalize().expect("canonical");
    assert_eq!(fixture.root_now(), Some(canonical.clone()));
    let stored = fixture
        .library
        .run(|opened| opened.store.library_root())
        .recv_blocking()
        .expect("library")
        .expect("root");
    assert_eq!(stored, Some(canonical));
    assert_eq!(fixture.all_items().len(), 2, "every item kept, as it was");

    // Copied to another disk, the old one kept.
    let (fixture, elsewhere) = moved_library();
    copy_tree(&fixture.root, &elsewhere);

    change_library_folder(&fixture.library, elsewhere.clone(), &Disk).expect("changed");

    assert_eq!(
        fixture.root_now(),
        Some(elsewhere.canonicalize().expect("canonical"))
    );
}

#[test]
fn a_folder_without_the_library_files_is_refused() {
    let (fixture, elsewhere) = moved_library();
    let old = fixture.root_now();
    copy_tree(&fixture.root, &elsewhere);
    fs::remove_file(elsewhere.join("Old/b.jpg")).expect("remove");

    assert_eq!(
        change_library_folder(&fixture.library, elsewhere.clone(), &Disk),
        Err(FolderChangeError::FilesLeft(1))
    );
    assert_eq!(fixture.root_now(), old);

    // A file of another size at its path is another file.
    write(&elsewhere.join("Old/b.jpg"), b"another file");
    assert_eq!(
        change_library_folder(&fixture.library, elsewhere.clone(), &Disk),
        Err(FolderChangeError::FilesLeft(1))
    );
    assert_eq!(fixture.root_now(), old);
    fs::remove_file(elsewhere.join("Old/b.jpg")).expect("remove");

    // The old folder gone, a folder without any of the files.
    fs::remove_file(elsewhere.join("a.jpg")).expect("remove");
    fs::rename(&fixture.root, fixture.root.with_file_name("gone")).expect("unmount");
    assert_eq!(
        change_library_folder(&fixture.library, elsewhere.clone(), &Disk),
        Err(FolderChangeError::NoFilesThere)
    );
    assert_eq!(
        change_library_folder(&fixture.library, elsewhere.join("none"), &Disk),
        Err(FolderChangeError::Missing(elsewhere.join("none")))
    );
    assert_eq!(fixture.root_now(), old);
}

#[test]
fn an_organised_library_moves_only_to_a_disk_that_can_move_files() {
    let (fixture, elsewhere) = moved_library();
    copy_tree(&fixture.root, &elsewhere);
    let old = fixture.root_now();

    // Its files left alone, the disk is not even asked.
    let (other, other_elsewhere) = moved_library();
    copy_tree(&other.root, &other_elsewhere);
    change_library_folder(&other.library, other_elsewhere, &Untouchable).expect("changed");

    fixture.keep_organised();
    assert!(matches!(
        change_library_folder(&fixture.library, elsewhere.clone(), &Untouchable),
        Err(FolderChangeError::Unsupported(_))
    ));
    assert_eq!(fixture.root_now(), old);
    change_library_folder(&fixture.library, elsewhere, &Disk).expect("changed");
}
