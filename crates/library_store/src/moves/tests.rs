// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::path::{Path, PathBuf};

use glister_domain::{
    CaptureFacts, CaptureTime, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize,
};

use super::*;

fn path(path: &str) -> RelativePath {
    RelativePath::new(path).expect("relative path")
}

fn photo(at: &str, captured: Option<i64>) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: path(at),
        file_size: 10,
        mime_type: "image/jpeg".to_owned(),
        captured: captured.map(|seconds| CaptureTime {
            local: LocalDateTime::from_seconds(seconds),
            utc_offset: None,
        }),
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(4000, 3000),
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

fn identity(inode: u64) -> FileIdentity {
    FileIdentity {
        device: u64::MAX - 1,
        inode,
    }
}

fn path_of(store: &LibraryStore, id: MediaItemId) -> RelativePath {
    store.item(id).expect("item").expect("exists").path
}

#[test]
fn a_new_library_leaves_its_files_alone_until_told() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    assert_eq!(store.keep_organised(), Ok(false));

    store.set_keep_organised(true).expect("on");
    assert_eq!(store.keep_organised(), Ok(true));
    store.set_keep_organised(false).expect("off");
    assert_eq!(store.keep_organised(), Ok(false));
}

#[test]
fn the_items_to_file_leave_out_the_trash() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let ids = store
        .insert_items(&[
            photo("a.jpg", Some(1_000)),
            photo("b.jpg", None),
            photo("c.jpg", None),
        ])
        .expect("insert");
    store.move_to_trash(&[ids[2]], 5).expect("trash");

    let mut placed = store.placed_items().expect("placed");
    placed.sort_by_key(|item| item.id);
    assert_eq!(
        placed,
        [
            PlacedItem {
                id: ids[0],
                path: path("a.jpg"),
                captured: Some(LocalDateTime::from_seconds(1_000)),
            },
            PlacedItem {
                id: ids[1],
                path: path("b.jpg"),
                captured: None,
            },
        ]
    );
    let some = store.placed_items_of(&[ids[1], ids[2]]).expect("some");
    assert_eq!(
        some.iter().map(|item| item.id).collect::<Vec<_>>(),
        [ids[1]]
    );
}

#[test]
fn a_journaled_move_is_kept_until_forgotten() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let ids = store
        .insert_items(&[photo("a.jpg", None), photo("b.jpg", None)])
        .expect("insert");
    let moves = [
        FileMove {
            item: ids[0],
            from: path("a.jpg"),
            to: path("2024/07/14/a.jpg"),
            file: identity(u64::MAX),
            sidecar: Some(identity(7)),
        },
        FileMove {
            item: ids[1],
            from: path("b.jpg"),
            to: path("2024/07/14/b.jpg"),
            file: identity(3),
            sidecar: None,
        },
    ];

    store.journal_moves(&moves).expect("journal");

    // The full range of an identity comes back.
    assert_eq!(store.journaled_moves(), Ok(moves.to_vec()));
    assert!(
        store.journal_moves(&moves[..1]).is_err(),
        "one move at a time per item"
    );
    assert_eq!(store.journaled_moves(), Ok(moves.to_vec()));
    store.forget_moves(&[ids[0]]).expect("forget");
    assert_eq!(store.journaled_moves(), Ok(moves[1..].to_vec()));
}

#[test]
fn an_item_points_at_its_moved_file_only_from_either_end_of_the_move() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let ids = store
        .insert_items(&[
            photo("a.jpg", None),
            photo("b.jpg", None),
            photo("c.jpg", None),
            photo("2024/c.jpg", None),
        ])
        .expect("insert");

    let pointed = store
        .point_moved(&[
            // Moved: the item points at its new path.
            (ids[0], path("2024/a.jpg"), path("a.jpg")),
            // Not moved: it stays.
            (ids[1], path("b.jpg"), path("2024/b.jpg")),
            // Another item holds the path: left as it is.
            (ids[2], path("2024/c.jpg"), path("c.jpg")),
            // It points at neither path (relinked meanwhile): left.
            (ids[3], path("2025/c.jpg"), path("2024/x.jpg")),
        ])
        .expect("point");

    assert_eq!(pointed, [ids[0], ids[1]]);
    assert_eq!(path_of(&store, ids[0]), path("2024/a.jpg"));
    assert_eq!(path_of(&store, ids[1]), path("b.jpg"));
    assert_eq!(path_of(&store, ids[2]), path("c.jpg"));
    assert_eq!(path_of(&store, ids[3]), path("2024/c.jpg"));
}

#[test]
fn the_library_root_changes_to_where_the_files_are_now() {
    let mut store = LibraryStore::open_in_memory().expect("store");

    store
        .change_library_root(Path::new("/photos"))
        .expect("a first root");
    assert_eq!(store.library_root(), Ok(Some(PathBuf::from("/photos"))));
    store
        .change_library_root(Path::new("/media/disk/photos"))
        .expect("moved");
    assert_eq!(
        store.library_root(),
        Ok(Some(PathBuf::from("/media/disk/photos")))
    );
    assert!(store.change_library_root(Path::new("photos")).is_err());
}
