// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Every test works in a temporary folder of its own: the library root,
//! files outside it, and the thumbnail cache.

use std::os::unix::fs::{PermissionsExt, symlink};

use glister_domain::{
    CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, TRASH_RETENTION_SECONDS,
};

use super::*;

/// 2026-11-28 00:00:00 UTC.
const NOW: i64 = 1_795_824_000;

/// A library root with its database and thumbnail cache, in a temporary
/// folder that also holds `outside/`, a folder outside the root.
struct Library {
    folder: tempfile::TempDir,
    store: LibraryStore,
    cache: ThumbnailCache,
}

impl Library {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("temporary folder");
        fs::create_dir_all(folder.path().join("root")).expect("root");
        fs::create_dir_all(folder.path().join("outside")).expect("outside");
        Self {
            cache: ThumbnailCache::new(folder.path().join("cache")),
            store: LibraryStore::open_in_memory().expect("store"),
            folder,
        }
    }

    fn root(&self) -> PathBuf {
        self.folder.path().join("root")
    }

    fn outside(&self) -> PathBuf {
        self.folder.path().join("outside")
    }

    /// A photo at `path` under the root, in the Trash since `trashed_at`;
    /// its file is not made.
    fn trashed(&mut self, path: &str, trashed_at: i64) -> MediaItemId {
        let item = MediaItem {
            kind: MediaKind::Photo,
            path: RelativePath::new(path).expect("relative path"),
            file_size: 5,
            mime_type: "image/jpeg".to_owned(),
            captured: None,
            imported_at_unix: 0,
            import_batch: 0,
            pixel_size: PixelSize::new(4, 3),
            orientation: Orientation::Normal,
            video_duration: None,
            favourite: false,
            hidden: false,
            trashed_at_unix: Some(trashed_at),
            title: None,
            comment: None,
            event: None,
            facts: CaptureFacts::default(),
        };
        let id = self.store.insert_items(&[item]).expect("insert")[0];
        // Its thumbnail, as the pool caches it.
        let thumbnail = self.cache.path_for(&thumbnail_key(item_id(id)));
        fs::create_dir_all(thumbnail.parent().expect("cache folder")).expect("cache folder");
        fs::write(thumbnail, b"thumbnail").expect("thumbnail");
        id
    }

    /// A photo trashed now, with its file at `path` under the root.
    fn trashed_file(&mut self, path: &str) -> MediaItemId {
        let file = self.root().join(path);
        fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        fs::write(&file, b"photo").expect("file");
        self.trashed(path, NOW)
    }

    fn delete(&mut self, items: &[MediaItemId]) -> Result<Emptied, String> {
        let root = self.root();
        delete_for_good(&mut self.store, &root, &self.cache, items)
    }

    fn in_library(&self, item: MediaItemId) -> bool {
        self.store.item(item).expect("read").is_some()
    }

    fn has_thumbnail(&self, item: MediaItemId) -> bool {
        self.cache.path_for(&thumbnail_key(item_id(item))).exists()
    }
}

#[test]
fn a_file_is_deleted_then_its_record_and_thumbnail() {
    let mut library = Library::new();
    let item = library.trashed_file("2026/11/28/a.jpg");
    let kept = library.trashed_file("2026/11/28/b.jpg");

    let emptied = library.delete(&[item]).expect("deleted");

    assert_eq!(
        emptied,
        Emptied {
            deleted: vec![item],
            ..Emptied::default()
        }
    );
    assert!(!library.root().join("2026/11/28/a.jpg").exists());
    assert!(!library.in_library(item));
    assert!(!library.has_thumbnail(item));
    // Its neighbour, and the folders, stay.
    assert!(library.root().join("2026/11/28/b.jpg").exists());
    assert!(library.in_library(kept) && library.has_thumbnail(kept));
}

#[test]
fn an_item_in_the_library_but_not_in_the_trash_is_never_deleted() {
    let mut library = Library::new();
    let item = library.trashed_file("a.jpg");
    library.store.restore_from_trash(&[item]).expect("restored");

    let emptied = library.delete(&[item]).expect("nothing deleted");

    assert_eq!(emptied, Emptied::default());
    assert!(library.root().join("a.jpg").exists());
    assert!(library.in_library(item));
}

#[test]
fn a_missing_file_still_loses_its_record() {
    let mut library = Library::new();
    let item = library.trashed("gone/a.jpg", NOW);

    let emptied = library.delete(&[item]).expect("deleted");

    assert_eq!(emptied.deleted, [item]);
    assert_eq!(emptied.missing, 1);
    assert!(!library.in_library(item));
}

#[test]
fn a_file_that_cannot_be_deleted_stays_in_the_trash() {
    let mut library = Library::new();
    let item = library.trashed_file("locked/a.jpg");
    let folder = library.root().join("locked");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).expect("read-only");
    // A privileged user deletes anyway: nothing to test then.
    let privileged = fs::write(folder.join("probe"), b"").is_ok();

    let emptied = library.delete(&[item]);

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("writable");
    if privileged {
        return;
    }
    let emptied = emptied.expect("nothing deleted");
    assert!(emptied.deleted.is_empty());
    assert_eq!((emptied.failed, emptied.kept()), (1, 1));
    assert!(folder.join("a.jpg").exists());
    assert!(library.in_library(item) && library.has_thumbnail(item));
}

#[test]
fn a_symbolic_link_or_a_folder_is_refused_and_left_alone() {
    let mut library = Library::new();
    let target = library.outside().join("target.jpg");
    fs::write(&target, b"not ours").expect("target");
    symlink(&target, library.root().join("link.jpg")).expect("link");
    let link = library.trashed("link.jpg", NOW);
    fs::create_dir_all(library.root().join("folder.jpg/inside")).expect("folder");
    let folder = library.trashed("folder.jpg", NOW);

    let emptied = library.delete(&[link, folder]).expect("nothing deleted");

    assert!(emptied.deleted.is_empty());
    assert_eq!(emptied.refused, 2);
    assert!(target.exists());
    assert!(fs::symlink_metadata(library.root().join("link.jpg")).is_ok());
    assert!(library.root().join("folder.jpg/inside").is_dir());
    assert!(library.in_library(link) && library.in_library(folder));
}

#[test]
fn a_folder_linked_outside_the_root_is_never_followed() {
    let mut library = Library::new();
    let target = library.outside().join("a.jpg");
    fs::write(&target, b"not ours").expect("target");
    symlink(library.outside(), library.root().join("linked")).expect("linked folder");
    let item = library.trashed("linked/a.jpg", NOW);

    let emptied = library.delete(&[item]).expect("nothing deleted");

    assert_eq!((emptied.deleted.len(), emptied.refused), (0, 1));
    assert!(target.exists());
    assert!(library.in_library(item));
}

#[test]
fn only_plain_relative_paths_are_followed() {
    let library = Library::new();
    let root = fs::canonicalize(library.root()).expect("root");
    let escaping = library.outside().join("a.jpg");
    fs::write(&escaping, b"not ours").expect("file");

    for stored in ["../outside/a.jpg", "/etc/hostname", ""] {
        assert_eq!(
            delete_file(&root, Path::new(stored)),
            FileDeletion::Refused,
            "{stored}"
        );
    }
    assert_eq!(
        delete_file(&root, &escaping),
        FileDeletion::Refused,
        "absolute"
    );
    assert!(escaping.exists());
}

#[test]
fn a_library_root_reached_through_a_link_works_as_itself() {
    let mut library = Library::new();
    let item = library.trashed_file("a.jpg");
    let linked_root = library.folder.path().join("linked-root");
    symlink(library.root(), &linked_root).expect("linked root");

    let emptied = delete_for_good(&mut library.store, &linked_root, &library.cache, &[item])
        .expect("deleted");

    assert_eq!(emptied.deleted, [item]);
    assert!(!library.root().join("a.jpg").exists());
}

#[test]
fn an_unavailable_library_folder_changes_nothing() {
    let mut library = Library::new();
    let item = library.trashed("a.jpg", NOW);
    let unmounted = library.folder.path().join("unmounted");

    let refused = delete_for_good(&mut library.store, &unmounted, &library.cache, &[item]);

    assert!(refused.is_err());
    assert!(library.in_library(item) && library.has_thumbnail(item));
}

#[test]
fn a_batch_deletes_what_it_can_and_keeps_the_rest() {
    let mut library = Library::new();
    let deleted = library.trashed_file("a.jpg");
    let missing = library.trashed("b.jpg", NOW);
    let locked = library.trashed_file("locked/c.jpg");
    fs::create_dir_all(library.root().join("d.jpg")).expect("folder");
    let folder = library.trashed("d.jpg", NOW);
    let last = library.trashed_file("e.jpg");
    let locked_folder = library.root().join("locked");
    fs::set_permissions(&locked_folder, fs::Permissions::from_mode(0o555)).expect("read-only");
    let privileged = fs::write(locked_folder.join("probe"), b"").is_ok();

    let emptied = library.delete(&[deleted, missing, locked, folder, last]);

    fs::set_permissions(&locked_folder, fs::Permissions::from_mode(0o755)).expect("writable");
    if privileged {
        return;
    }
    let mut emptied = emptied.expect("partly deleted");
    emptied.deleted.sort_unstable();
    assert_eq!(
        emptied,
        Emptied {
            deleted: vec![deleted, missing, last],
            missing: 1,
            refused: 1,
            failed: 1,
            sidecars_kept: 0,
        }
    );
    assert!(library.root().join("locked/c.jpg").exists());
    assert!(!library.root().join("e.jpg").exists());
    let trash: Vec<MediaItemId> = library
        .store
        .trash()
        .expect("trash")
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(trash.len(), 2);
    assert!(trash.contains(&locked) && trash.contains(&folder));
}

#[test]
fn the_trash_empties_itself_thirty_days_after_by_the_clock_given() {
    let mut library = Library::new();
    let due = NOW - TRASH_RETENTION_SECONDS;
    let file = |library: &Library, name: &str| {
        fs::write(library.root().join(name), b"photo").expect("file");
    };
    for name in ["old.jpg", "recent.jpg", "future.jpg"] {
        file(&library, name);
    }
    let old = library.trashed("old.jpg", due);
    let recent = library.trashed("recent.jpg", due + 1);
    let future = library.trashed("future.jpg", NOW + 3600);
    let root = library.root();

    let emptied = empty_expired(&mut library.store, &root, &library.cache, NOW).expect("emptied");

    assert_eq!(emptied.deleted, [old]);
    assert!(!root.join("old.jpg").exists());
    assert!(root.join("recent.jpg").exists() && root.join("future.jpg").exists());
    assert!(library.in_library(recent) && library.in_library(future));

    // A clock set back a year deletes nothing early.
    let emptied = empty_expired(
        &mut library.store,
        &root,
        &library.cache,
        NOW - 365 * 24 * 3600,
    )
    .expect("emptied");
    assert!(emptied.deleted.is_empty());
    assert!(root.join("recent.jpg").exists() && root.join("future.jpg").exists());

    // 30 days on, the recent one is due, and the one trashed "in the
    // future" 30 days after its own date.
    let emptied = empty_expired(
        &mut library.store,
        &root,
        &library.cache,
        NOW + TRASH_RETENTION_SECONDS,
    )
    .expect("emptied");
    assert_eq!(emptied.deleted, [recent]);
    assert!(root.join("future.jpg").exists());
    let emptied = empty_expired(
        &mut library.store,
        &root,
        &library.cache,
        NOW + 3600 + TRASH_RETENTION_SECONDS,
    )
    .expect("emptied");
    assert_eq!(emptied.deleted, [future]);
    assert!(!root.join("future.jpg").exists());
}

#[test]
fn a_photo_takes_its_sidecar_along_and_no_other_file() {
    let mut library = Library::new();
    let item = library.trashed_file("a.jpg");
    let folder = library.root();
    for name in [
        "a.jpg.xmp",
        "a.xmp",
        "a.jpg.xmp.bak",
        ".a.jpg.xmp.glister-tmp",
    ] {
        fs::write(folder.join(name), b"xmp").expect("sidecar");
    }
    // A photo already gone still takes its sidecar along.
    let missing = library.trashed("b.jpg", NOW);
    fs::write(folder.join("b.jpg.xmp"), b"xmp").expect("sidecar");

    let emptied = library.delete(&[item, missing]).expect("deleted");

    assert_eq!((emptied.deleted.len(), emptied.missing), (2, 1));
    assert_eq!(emptied.sidecars_kept, 0);
    assert!(!folder.join("a.jpg.xmp").exists());
    assert!(!folder.join("b.jpg.xmp").exists());
    // Lightroom's name and every other file stay.
    for name in ["a.xmp", "a.jpg.xmp.bak", ".a.jpg.xmp.glister-tmp"] {
        assert!(folder.join(name).exists(), "{name}");
    }
}

#[test]
fn a_sidecar_stays_with_a_photo_that_stays() {
    let mut library = Library::new();
    let root = library.root();
    // Refused: the photo is a symbolic link.
    fs::write(library.outside().join("target.jpg"), b"not ours").expect("target");
    symlink(library.outside().join("target.jpg"), root.join("link.jpg")).expect("link");
    fs::write(root.join("link.jpg.xmp"), b"xmp").expect("sidecar");
    let link = library.trashed("link.jpg", NOW);
    // Failed: its folder is read-only.
    let locked = library.trashed_file("locked/a.jpg");
    fs::write(root.join("locked/a.jpg.xmp"), b"xmp").expect("sidecar");
    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o555)).expect("read-only");
    let privileged = fs::write(root.join("locked/probe"), b"").is_ok();

    let emptied = library.delete(&[link, locked]);

    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).expect("writable");
    let emptied = emptied.expect("nothing deleted");
    assert!(root.join("link.jpg.xmp").exists());
    assert!(library.in_library(link));
    if privileged {
        return;
    }
    assert_eq!((emptied.refused, emptied.failed), (1, 1));
    assert!(emptied.deleted.is_empty());
    assert!(root.join("locked/a.jpg.xmp").exists());
    assert!(library.in_library(locked));
}

#[test]
fn a_sidecar_that_is_a_link_or_a_folder_is_left_alone() {
    let mut library = Library::new();
    let root = library.root();
    let target = library.outside().join("a.xmp");
    fs::write(&target, b"not ours").expect("target");
    let linked = library.trashed_file("a.jpg");
    symlink(&target, root.join("a.jpg.xmp")).expect("linked sidecar");
    let folder = library.trashed_file("b.jpg");
    fs::create_dir_all(root.join("b.jpg.xmp/inside")).expect("folder sidecar");

    let emptied = library.delete(&[linked, folder]).expect("deleted");

    // The photos and their records go all the same.
    assert_eq!(emptied.deleted.len(), 2);
    assert_eq!(emptied.sidecars_kept, 2);
    assert!(!root.join("a.jpg").exists() && !root.join("b.jpg").exists());
    assert!(target.exists());
    assert!(fs::symlink_metadata(root.join("a.jpg.xmp")).is_ok());
    assert!(root.join("b.jpg.xmp/inside").is_dir());
}

#[test]
fn a_sidecar_that_cannot_be_deleted_leaves_the_photo_deleted() {
    let mut library = Library::new();
    // The longest name a folder takes: with ".xmp" added, the sidecar's is
    // too long for the file system, and deleting it fails.
    let name = format!("{}.jpg", "a".repeat(251));
    let item = library.trashed_file(&name);

    let emptied = library.delete(&[item]).expect("deleted");

    assert_eq!(emptied.deleted, [item]);
    assert_eq!(emptied.sidecars_kept, 1);
    assert!(!library.root().join(&name).exists());
    assert!(!library.in_library(item));
}
