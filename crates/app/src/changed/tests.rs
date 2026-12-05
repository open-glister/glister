// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The check for files changed outside Glister, in a library in a
//! temporary folder: what it finds, what it reads again, what the items
//! keep, the thumbnails it forgets, a missing file, a cancel, and what it
//! costs the library thread.

use std::{fs, path::PathBuf, time::Duration};

use glister_domain::{
    Album, AlbumId, CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, Tag, TagId,
};
use glister_media::{
    metadata::{self, CaptureModes, ImageFormat, PhotoMetadata},
    synthetic,
};

use super::*;
use crate::{
    folder_import::set_library_folder,
    source::{item_id, thumbnail_key},
};

/// A `width` × `height` JPEG, its pixels all `shade`.
fn jpeg(width: u16, height: u16, shade: u8) -> Vec<u8> {
    let metadata = PhotoMetadata {
        format: ImageFormat::Jpeg,
        width: width.into(),
        height: height.into(),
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
    let pixels = vec![shade; usize::from(width) * usize::from(height) * 3];
    synthetic::jpeg(&pixels, width, height, &metadata, None).expect("jpeg")
}

/// A photo at `path` with what is the user's own.
fn photo(path: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 1,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: None,
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: true,
        hidden: true,
        trashed_at_unix: None,
        title: Some("Title".to_owned()),
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// Sets the modification time of the file at `path` an hour later.
fn touch(path: &Path) {
    let modified = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("modified");
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(modified + Duration::from_hours(1)))
        .expect("touch");
}

/// A library in a temporary folder holding three 64 × 48 photos, in two
/// folders, read as the indexer reads them, the first in an album and a
/// tag, each with a cached thumbnail.
struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    library: Library,
    cache: ThumbnailCache,
    ids: Vec<MediaItemId>,
    album: AlbumId,
    tag: TagId,
}

const PATHS: [&str; 3] = ["2020/a.jpg", "2020/b.jpg", "2021/c.jpg"];

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().join("library");
        for (index, path) in PATHS.iter().enumerate() {
            let file = root.join(path);
            fs::create_dir_all(file.parent().expect("folder")).expect("folders");
            fs::write(&file, jpeg(64, 48, 40 * index as u8)).expect("photo");
        }
        let root = root.canonicalize().expect("canonical");
        let (library, opened) = Library::open(dir.path().join("library.db"), |_| Ok(()));
        opened.recv_blocking().expect("opened").expect("open");
        set_library_folder(&library, root.clone()).expect("library folder");
        let reading = root.clone();
        let (ids, album, tag) = library
            .run(move |opened| {
                let ids = opened.store.insert_items(&PATHS.map(photo))?;
                let album = Album {
                    name: "Album".to_owned(),
                    query: None,
                };
                let album = opened.store.create_album(&album, &ids[..1])?;
                let tag = Tag {
                    name: "Tag".to_owned(),
                    parent: None,
                };
                let tag = opened.store.create_tag(&tag, &ids[..1])?;
                let unread = opened.store.unread_files()?;
                let zone = TimeZone::UTC;
                let facts = facts::read_files(&reading, &unread, &zone);
                opened.store.record_file_facts(&facts, &zone)?;
                Ok::<_, glister_library_store::StoreError>((ids, album, tag))
            })
            .recv_blocking()
            .expect("library")
            .expect("set up");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        let fixture = Self {
            dir,
            root,
            library,
            cache,
            ids,
            album,
            tag,
        };
        for id in &fixture.ids {
            let thumbnail = fixture.thumbnail(*id);
            fs::create_dir_all(thumbnail.parent().expect("folder")).expect("cache folder");
            fs::write(thumbnail, b"a thumbnail").expect("thumbnail");
        }
        fixture
    }

    fn database(&self) -> PathBuf {
        self.dir.path().join("library.db")
    }

    fn file(&self, index: usize) -> PathBuf {
        self.root.join(PATHS[index])
    }

    fn thumbnail(&self, id: MediaItemId) -> PathBuf {
        self.cache.path_for(&thumbnail_key(item_id(id)))
    }

    fn item(&self, id: MediaItemId) -> MediaItem {
        self.library
            .run(move |opened| opened.store.item(id))
            .recv_blocking()
            .expect("library")
            .expect("item")
            .expect("in the library")
    }

    fn known_times(&self) -> Vec<Option<i64>> {
        let mut files = self
            .library
            .run(|opened| opened.store.read_files())
            .recv_blocking()
            .expect("library")
            .expect("files");
        files.sort_by_key(|file| file.id);
        files.into_iter().map(|file| file.modified_unix).collect()
    }

    fn check(&self, cancel: bool) -> Report {
        check(&self.library, &self.cache, &AtomicBool::new(cancel)).expect("checked")
    }
}

#[test]
fn files_changed_in_size_or_time_are_read_again_and_keep_what_is_theirs() {
    let fixture = Fixture::new();
    let [a, b, c] = fixture.ids[..] else {
        unreachable!("three photos")
    };
    let times = fixture.known_times();
    assert!(times.iter().all(Option::is_some), "read with their times");
    // Rewritten larger; only touched; left alone.
    fs::write(fixture.file(0), jpeg(96, 64, 200)).expect("rewrite");
    touch(&fixture.file(1));

    let mut report = fixture.check(false);

    report.changed.sort();
    assert_eq!(
        report,
        Report {
            changed: vec![a, b],
            cancelled: false
        }
    );
    let item = fixture.item(a);
    assert_eq!(item.pixel_size, PixelSize::new(96, 64));
    assert_eq!(
        item.file_size,
        fs::metadata(fixture.file(0)).expect("size").len()
    );
    // The item's own stays.
    assert!(item.favourite && item.hidden);
    assert_eq!(item.title.as_deref(), Some("Title"));
    let (album, tag) = (fixture.album, fixture.tag);
    let memberships = fixture
        .library
        .run(move |opened| {
            Ok::<_, glister_library_store::StoreError>((
                opened.store.album_items(album)?,
                opened.store.tag_items(tag)?,
            ))
        })
        .recv_blocking()
        .expect("library")
        .expect("memberships");
    assert_eq!(memberships, (vec![a], vec![a]));
    // The changed files' thumbnails are made again; the other's stays.
    assert!(!fixture.thumbnail(a).exists() && !fixture.thumbnail(b).exists());
    assert!(fixture.thumbnail(c).exists());
    let after = fixture.known_times();
    assert_eq!(after[2], times[2]);
    assert_eq!(after[1], times[1].map(|time| time + 3600));

    // Reported once.
    assert_eq!(fixture.check(false), Report::default());
}

#[test]
fn unchanged_files_are_left_alone_and_only_their_time_is_learnt() {
    let fixture = Fixture::new();
    let times = fixture.known_times();
    // As a library read before the times were kept (schema version 26).
    rusqlite::Connection::open(fixture.database())
        .and_then(|connection| {
            connection.execute("UPDATE media_items SET file_modified_unix = NULL", [])
        })
        .expect("times forgotten");
    assert!(fixture.known_times().iter().all(Option::is_none));
    let before: Vec<MediaItem> = fixture.ids.iter().map(|id| fixture.item(*id)).collect();

    assert_eq!(fixture.check(false), Report::default());

    let after: Vec<MediaItem> = fixture.ids.iter().map(|id| fixture.item(*id)).collect();
    assert_eq!(after, before);
    assert_eq!(fixture.known_times(), times);
    assert!(fixture.ids.iter().all(|id| fixture.thumbnail(*id).exists()));
}

#[test]
fn a_missing_file_is_not_a_changed_one() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.file(0)).expect("removed");

    assert_eq!(fixture.check(false), Report::default());

    assert_eq!(fixture.item(fixture.ids[0]).title.as_deref(), Some("Title"));
    assert!(fixture.thumbnail(fixture.ids[0]).exists());
}

#[test]
fn a_cancelled_check_records_nothing_and_the_next_one_finds_it() {
    let fixture = Fixture::new();
    let size = fixture.item(fixture.ids[0]).file_size;
    fs::write(fixture.file(0), jpeg(96, 64, 200)).expect("rewrite");

    assert_eq!(
        fixture.check(true),
        Report {
            changed: Vec::new(),
            cancelled: true
        }
    );
    assert_eq!(fixture.item(fixture.ids[0]).file_size, size);
    assert!(fixture.thumbnail(fixture.ids[0]).exists());

    assert_eq!(fixture.check(false).changed, vec![fixture.ids[0]]);
}

#[test]
fn the_library_is_asked_once_per_batch_of_a_folder_not_once_per_file() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let mut files = Vec::new();
    for folder in ["2020", "2021"] {
        fs::create_dir_all(dir.path().join(folder)).expect("folder");
        for number in 0..300 {
            let path = RelativePath::new(format!("{folder}/{number}.jpg")).expect("path");
            fs::write(path.resolve(dir.path()), b"bytes").expect("file");
            files.push(StoredFile {
                id: MediaItemId::new(files.len() as i64 + 1).expect("id"),
                kind: MediaKind::Photo,
                path,
                size: 5,
                modified_unix: None,
            });
        }
    }
    let check = |files: Vec<StoredFile>| {
        let mut batches = Vec::new();
        let report = check_files(
            dir.path(),
            files,
            &AtomicBool::new(false),
            &TimeZone::UTC,
            |seen| {
                assert!(seen.changed.is_empty());
                batches.push(seen.unchanged.len());
                Ok(Vec::new())
            },
        )
        .expect("checked");
        assert_eq!(report, Report::default());
        batches
    };

    // Times to learn: one job per batch of a folder.
    assert_eq!(check(files.clone()), vec![256, 44, 256, 44]);

    // All known and found as they were: none.
    for file in &mut files {
        let modified = fs::metadata(file.path.resolve(dir.path()))
            .and_then(|metadata| metadata.modified())
            .map(unix_seconds)
            .expect("modified");
        file.modified_unix = Some(modified);
    }
    assert_eq!(check(files), Vec::<usize>::new());
}
