// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{
    CaptureFacts, MediaItem, MediaItemId, MediaKind, Orientation, PixelSize, RelativePath,
};

use super::*;

fn path(path: &str) -> RelativePath {
    RelativePath::new(path).expect("relative path")
}

/// A photo at `at`, `size` bytes large.
fn photo(at: &str, size: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: path(at),
        file_size: size,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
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

fn library(paths: &[&str]) -> (LibraryStore, Vec<MediaItemId>) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = paths
        .iter()
        .enumerate()
        .map(|(index, at)| photo(at, 100 + index as u64))
        .collect();
    let ids = store.insert_items(&items).expect("insert");
    (store, ids)
}

fn paths(store: &LibraryStore) -> Vec<(MediaItemId, RelativePath)> {
    let mut files: Vec<(MediaItemId, RelativePath)> = store
        .stored_files()
        .expect("files")
        .into_iter()
        .map(|file| (file.id, file.path))
        .collect();
    files.sort();
    files
}

#[test]
fn every_file_is_listed_with_its_size() {
    let (store, ids) = library(&["a/1.jpg", "b/2.jpg"]);
    let mut files = store.stored_files().expect("files");
    files.sort_by_key(|file| file.id);
    assert_eq!(
        files,
        vec![
            StoredFile {
                id: ids[0],
                kind: MediaKind::Photo,
                path: path("a/1.jpg"),
                size: 100,
                modified_unix: None,
            },
            StoredFile {
                id: ids[1],
                kind: MediaKind::Photo,
                path: path("b/2.jpg"),
                size: 101,
                modified_unix: None,
            },
        ]
    );
}

#[test]
fn relinking_moves_paths_and_leaves_one_another_item_holds() {
    let (mut store, ids) = library(&["old/1.jpg", "old/2.jpg", "new/2.jpg"]);
    let moved = store
        .relink(&[(ids[0], path("new/1.jpg")), (ids[1], path("new/2.jpg"))])
        .expect("relink");
    assert_eq!(moved, vec![ids[0]]);
    assert_eq!(
        paths(&store),
        vec![
            (ids[0], path("new/1.jpg")),
            (ids[1], path("old/2.jpg")),
            (ids[2], path("new/2.jpg")),
        ]
    );
    // Back where it was: what undoes it.
    assert_eq!(
        store
            .relink(&[(ids[0], path("old/1.jpg"))])
            .expect("relink"),
        vec![ids[0]]
    );
    assert_eq!(paths(&store)[0], (ids[0], path("old/1.jpg")));
}

#[test]
fn only_items_found_missing_are_removed() {
    let (mut store, ids) = library(&["a.jpg", "b.jpg", "c.jpg"]);
    let mut asked = Vec::new();
    let removed = store
        .remove_missing(&ids[..2], |at| {
            asked.push(at.to_path_buf());
            at == std::path::Path::new("a.jpg")
        })
        .expect("removed");
    assert_eq!(removed, vec![ids[0]]);
    asked.sort();
    assert_eq!(
        asked,
        vec![std::path::PathBuf::from("a.jpg"), "b.jpg".into()]
    );
    assert_eq!(
        paths(&store),
        vec![(ids[1], path("b.jpg")), (ids[2], path("c.jpg"))]
    );
}
