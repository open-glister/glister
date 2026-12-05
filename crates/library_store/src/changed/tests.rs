// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{
    Album, CaptureFacts, ContentHash, MediaItem, MediaKind, Orientation, PixelSize, Tag,
};
use glister_faces::embed::Embedding;
use glister_faces::people::Thresholds;
use glister_faces::synthetic::{detection, rect};

use super::*;

const MODEL: &str = "model";
/// When the files were read.
const READ: i64 = 1_700_000_000;

fn path(path: &str) -> RelativePath {
    RelativePath::new(path).expect("relative path")
}

fn photo(at: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: path(at),
        file_size: 10,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: 5,
        import_batch: 5,
        pixel_size: PixelSize::new(400, 300),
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

/// What reading a file of `size` bytes, `width` × `height`, modified at
/// `modified`, finds.
fn facts(size: u64, modified: i64, width: u32, height: u32) -> FileFacts {
    FileFacts {
        file_size: Some(size),
        modified_unix: Some(modified),
        pixel_size: PixelSize::new(width, height),
        ..FileFacts::default()
    }
}

fn count(store: &LibraryStore, sql: &str) -> i64 {
    store
        .connection
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

fn modified(store: &LibraryStore, id: MediaItemId) -> Option<i64> {
    store
        .connection
        .query_row(
            "SELECT file_modified_unix FROM media_items WHERE id = ?1",
            [id.get()],
            |row| row.get(0),
        )
        .expect("modified")
}

/// A library holding photos at `paths`, the first one read at [`READ`]
/// with what makes it the user's: an album, a tag, a named face, its
/// content hash and its signature.
fn library(paths: &[&str]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = paths.iter().map(|at| photo(at)).collect();
    let ids = store.insert_items(&items).expect("insert");
    let id = ids[0];
    store
        .record_file_facts(&[(id, facts(10, READ, 400, 300))], &TimeZone::UTC)
        .expect("read");
    store
        .create_album(
            &Album {
                name: "Album".to_owned(),
                query: None,
            },
            &[id],
        )
        .expect("album");
    store
        .create_tag(
            &Tag {
                name: "Tag".to_owned(),
                parent: None,
            },
            &[id],
        )
        .expect("tag");
    store
        .record_content_hashes(&[(id, ContentHash([1; 32]))])
        .expect("hash");
    store
        .record_signatures(&[(id, Some([0; crate::SIGNATURE_BYTES]))])
        .expect("signature");
    store.set_people_enabled(true).expect("people");
    let face = detection(
        rect(0),
        Embedding::normalized(vec![1.0; 128]).expect("non-zero"),
    );
    store
        .record_face_scans(MODEL, &Thresholds::SFACE, &[(id, vec![face])])
        .expect("scan");
    let named = store
        .face_set()
        .expect("faces")
        .faces()
        .next()
        .expect("a face")
        .id;
    store.name_faces("Ada", &[named]).expect("named");
    (store, ids)
}

#[test]
fn only_files_read_are_listed_with_their_size_and_time() {
    let (store, ids) = library(&["2020/a.jpg", "2020/b.jpg"]);

    let files = store.read_files().expect("files");

    assert_eq!(
        files,
        vec![StoredFile {
            id: ids[0],
            kind: MediaKind::Photo,
            path: path("2020/a.jpg"),
            size: 10,
            modified_unix: Some(READ),
        }]
    );
}

#[test]
fn a_changed_file_is_read_again_and_its_item_keeps_what_is_its_own() {
    let (mut store, ids) = library(&["2020/a.jpg"]);
    let id = ids[0];

    let recorded = store
        .record_checked_files(
            &[],
            &[(id, path("2020/a.jpg"), facts(20, READ + 60, 300, 400))],
            &TimeZone::UTC,
        )
        .expect("recorded");

    assert_eq!(recorded, vec![id]);
    let item = store.item(id).expect("item").expect("exists");
    // The file's facts, read again.
    assert_eq!(item.file_size, 20);
    assert_eq!(item.pixel_size, PixelSize::new(300, 400));
    assert_eq!(modified(&store, id), Some(READ + 60));
    // The item's own.
    assert!(item.favourite && item.hidden);
    assert_eq!(item.title.as_deref(), Some("Title"));
    assert_eq!(item.comment.as_deref(), Some("Comment"));
    assert_eq!(count(&store, "SELECT COUNT(*) FROM album_items"), 1);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM item_tags"), 1);
    let set = store.face_set().expect("faces");
    let faces: Vec<_> = set.faces().collect();
    assert_eq!(faces.len(), 1);
    assert!(faces[0].person().is_some(), "the face keeps its name");
    // What was made from its bytes, forgotten to be made again.
    assert_eq!(
        count(
            &store,
            "SELECT COUNT(*) FROM media_items WHERE content_hash IS NOT NULL"
        ),
        0
    );
    assert_eq!(count(&store, "SELECT COUNT(*) FROM picture_signatures"), 0);
    let unscanned: Vec<MediaItemId> = store
        .unscanned_photos(MODEL)
        .expect("unscanned")
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    assert_eq!(unscanned, vec![id]);
}

#[test]
fn a_known_time_stays_and_an_item_pointed_elsewhere_is_left() {
    let (mut store, ids) = library(&["2020/a.jpg", "2020/b.jpg"]);
    let (a, b) = (ids[0], ids[1]);
    store
        .connection
        .execute("UPDATE media_items SET file_modified_unix = NULL", [])
        .expect("as before version 27");

    // The first time seen, the time is kept; afterwards it stays.
    store
        .record_checked_files(&[(a, path("2020/a.jpg"), READ)], &[], &TimeZone::UTC)
        .expect("first");
    store
        .record_checked_files(&[(a, path("2020/a.jpg"), READ + 1)], &[], &TimeZone::UTC)
        .expect("second");
    assert_eq!(modified(&store, a), Some(READ));

    // Seen at a path it no longer has: nothing is recorded.
    let recorded = store
        .record_checked_files(
            &[(b, path("2020/old.jpg"), READ)],
            &[(a, path("2020/old.jpg"), facts(20, READ + 60, 300, 400))],
            &TimeZone::UTC,
        )
        .expect("recorded");
    assert_eq!(recorded, Vec::new());
    assert_eq!(modified(&store, b), None);
    let item = store.item(a).expect("item").expect("exists");
    assert_eq!(item.file_size, 10);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM picture_signatures"), 1);
}
