// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Items whose original is missing, moved or deleted outside Glister, on
//! the library thread.
//!
//! Relinking points an item at the file the user found for it, inside the
//! library folder, then every other item missing from the same folder at
//! the same place under the folder it was found in, if a file is there
//! with the size the library records: a folder moved by hand is found
//! whole from one of its files. Only the library's paths change; no file
//! is moved or written, and an item whose original is where the library
//! expects it is never relinked.
//!
//! Removing from the library forgets items whose original is missing,
//! and only those: each file is looked for again as its item goes, and
//! nothing at all goes while the library folder is not there.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use glister_domain::{MediaItemId, RelativePath};
use glister_library_store::{LibraryStore, StoredFile};
use glister_media::ThumbnailCache;

use crate::source::{item_id, thumbnail_key};

/// An item pointed at another file.
#[derive(Debug, PartialEq, Eq)]
pub struct Moved {
    pub id: MediaItemId,
    pub before: RelativePath,
    pub after: RelativePath,
}

/// Whether nothing is at `path`, not even a broken link. An error other
/// than "not found" (a folder that cannot be read) is not "missing".
pub fn is_missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// The library folder `root`, canonical, if it is there: unavailable (an
/// unmounted drive), every file in it would look missing.
pub fn available_root(root: &Path) -> Result<PathBuf, String> {
    match fs::canonicalize(root) {
        Ok(canonical) if canonical.is_dir() => Ok(canonical),
        Ok(_) => Err(format!(
            "The library folder {} is not a folder.",
            root.display()
        )),
        Err(error) => Err(format!(
            "The library folder {} is not available ({error}).",
            root.display()
        )),
    }
}

/// The items among `files` whose original is missing from the library
/// folder `root`. One stat each; refused while the folder is not there.
pub fn missing(root: &Path, files: &[StoredFile]) -> Result<Vec<MediaItemId>, String> {
    let root = available_root(root)?;
    Ok(files
        .iter()
        .filter(|file| is_missing(&file.path.resolve(&root)))
        .map(|file| file.id)
        .collect())
}

/// Removes from the library those of `items` whose original is missing
/// from the library folder `root`, and their thumbnails from `cache`. No
/// file is touched. Returns the items removed.
pub fn remove_missing(
    store: &mut LibraryStore,
    root: &Path,
    cache: &ThumbnailCache,
    items: &[MediaItemId],
) -> Result<Vec<MediaItemId>, String> {
    let root = available_root(root)?;
    let removed = store
        .remove_missing(items, |stored| is_missing(&root.join(stored)))
        .map_err(|error| format!("Cannot remove from the library: {error}"))?;
    let thumbnails_kept = removed
        .iter()
        .filter(|item| cache.remove(&thumbnail_key(item_id(**item))).is_err())
        .count();
    if thumbnails_kept > 0 {
        eprintln!("glister: {thumbnails_kept} cached thumbnails of removed items stay");
    }
    Ok(removed)
}

/// The folder `lost` was in and the one `found` is in, as far up as their
/// paths agree from the file name: `2019/05/a.jpg` found at
/// `Old/2019/05/a.jpg` moved from the root to `Old`. `None` when the file
/// names differ.
fn moved_folder(lost: &RelativePath, found: &RelativePath) -> Option<(PathBuf, PathBuf)> {
    let lost: Vec<_> = lost.as_path().components().collect();
    let found: Vec<_> = found.as_path().components().collect();
    let same = lost
        .iter()
        .rev()
        .zip(found.iter().rev())
        .take_while(|(lost, found)| lost == found)
        .count();
    (same > 0).then(|| {
        (
            lost[..lost.len() - same].iter().collect(),
            found[..found.len() - same].iter().collect(),
        )
    })
}

/// Points `item`, whose original is missing from the library folder
/// `root`, at `chosen`, a file the user found inside it; then the other
/// items missing from the same folder, as the module says. Returns the
/// items moved, `item` first.
pub fn relink(
    store: &mut LibraryStore,
    root: &Path,
    item: MediaItemId,
    chosen: &Path,
) -> Result<Vec<Moved>, String> {
    let root = available_root(root)?;
    let chosen = fs::canonicalize(chosen)
        .map_err(|error| format!("Cannot read {}: {error}.", chosen.display()))?;
    if !chosen.is_file() {
        return Err(format!("{} is not a file.", chosen.display()));
    }
    let Some(found) = chosen.strip_prefix(&root).ok().and_then(RelativePath::new) else {
        return Err(format!(
            "Choose a file inside the library folder, {}.",
            root.display()
        ));
    };
    let store_error = |error| format!("Cannot relink: {error}");
    let files = store.stored_files().map_err(store_error)?;
    let Some(lost) = files.iter().find(|file| file.id == item) else {
        return Err("That item is no longer in the library.".to_owned());
    };
    if !is_missing(&lost.path.resolve(&root)) {
        return Err("Its original is where the library expects it.".to_owned());
    }
    let held: HashSet<&RelativePath> = files.iter().map(|file| &file.path).collect();
    if held.contains(&found) {
        return Err("That file is already in the library, as another photo or video.".to_owned());
    }
    let mut moves = vec![(item, lost.path.clone(), found.clone())];
    if let Some((from, to)) = moved_folder(&lost.path, &found) {
        for file in files.iter().filter(|file| file.id != item) {
            let Some(candidate) = file
                .path
                .as_path()
                .strip_prefix(&from)
                .ok()
                .and_then(|rest| RelativePath::new(to.join(rest)))
            else {
                continue;
            };
            // The same size as recorded: the same file, as far as a stat
            // tells; and never an item whose original is still there.
            if !held.contains(&candidate)
                && fs::metadata(candidate.resolve(&root))
                    .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.size)
                && is_missing(&file.path.resolve(&root))
            {
                moves.push((file.id, file.path.clone(), candidate));
            }
        }
    }
    let wanted: Vec<(MediaItemId, RelativePath)> = moves
        .iter()
        .map(|(id, _, after)| (*id, after.clone()))
        .collect();
    let moved: HashSet<MediaItemId> = store
        .relink(&wanted)
        .map_err(store_error)?
        .into_iter()
        .collect();
    Ok(moves
        .into_iter()
        .filter(|(id, _, _)| moved.contains(id))
        .map(|(id, before, after)| Moved { id, before, after })
        .collect())
}

#[cfg(test)]
mod tests {
    use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize};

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

    /// Writes `size` bytes at `at` under `root`.
    fn write(root: &Path, at: &str, size: usize) {
        let file = root.join(at);
        fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        fs::write(file, vec![0; size]).expect("write");
    }

    fn stored(store: &LibraryStore, id: MediaItemId) -> RelativePath {
        store
            .stored_files()
            .expect("files")
            .into_iter()
            .find(|file| file.id == id)
            .expect("the item")
            .path
    }

    #[test]
    fn one_file_found_relinks_the_folder_moved_by_hand() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = fs::canonicalize(dir.path()).expect("root");
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[
                // Moved to Old/2019 by hand, but for 2019/05/kept.jpg.
                photo("2019/05/a.jpg", 10),
                photo("2019/06/b.jpg", 11),
                photo("2019/05/kept.jpg", 12),
                // Found with another size: another file.
                photo("2019/05/edited.jpg", 13),
                // Not found under Old.
                photo("2019/07/lost.jpg", 14),
                // Elsewhere in the folder moved: the whole root.
                photo("2020/c.jpg", 15),
                // Already in the library at the place found.
                photo("2019/05/twin.jpg", 16),
                photo("Old/2019/05/twin.jpg", 16),
            ])
            .expect("insert");
        write(&root, "Old/2019/05/a.jpg", 10);
        write(&root, "Old/2019/06/b.jpg", 11);
        write(&root, "2019/05/kept.jpg", 12);
        write(&root, "Old/2019/05/kept.jpg", 12);
        write(&root, "Old/2019/05/edited.jpg", 99);
        write(&root, "Old/2020/c.jpg", 15);
        write(&root, "Old/2019/05/twin.jpg", 16);

        let moved =
            relink(&mut store, &root, ids[0], &root.join("Old/2019/05/a.jpg")).expect("relinked");
        assert_eq!(
            moved,
            vec![
                Moved {
                    id: ids[0],
                    before: path("2019/05/a.jpg"),
                    after: path("Old/2019/05/a.jpg"),
                },
                Moved {
                    id: ids[1],
                    before: path("2019/06/b.jpg"),
                    after: path("Old/2019/06/b.jpg"),
                },
                Moved {
                    id: ids[5],
                    before: path("2020/c.jpg"),
                    after: path("Old/2020/c.jpg"),
                },
            ]
        );
        assert_eq!(stored(&store, ids[1]), path("Old/2019/06/b.jpg"));
        assert_eq!(stored(&store, ids[2]), path("2019/05/kept.jpg"));
        assert_eq!(stored(&store, ids[3]), path("2019/05/edited.jpg"));
        assert_eq!(stored(&store, ids[4]), path("2019/07/lost.jpg"));
        assert_eq!(stored(&store, ids[6]), path("2019/05/twin.jpg"));

        let refused = |item, at: &str| {
            relink(
                &mut LibraryStore::open_in_memory().expect("store"),
                &root,
                item,
                &root.join(at),
            )
            .expect_err("refused")
        };
        assert_eq!(
            refused(ids[0], "Old/2019/05/a.jpg"),
            "That item is no longer in the library."
        );
        assert_eq!(
            relink(
                &mut store,
                &root,
                ids[2],
                &root.join("Old/2019/05/kept.jpg")
            ),
            Err("Its original is where the library expects it.".to_owned())
        );
        assert_eq!(
            relink(
                &mut store,
                &root,
                ids[6],
                &root.join("Old/2019/05/twin.jpg")
            ),
            Err("That file is already in the library, as another photo or video.".to_owned())
        );
        let outside = tempfile::tempdir().expect("temp dir");
        write(outside.path(), "lost.jpg", 14);
        assert!(
            relink(&mut store, &root, ids[4], &outside.path().join("lost.jpg"))
                .expect_err("outside")
                .starts_with("Choose a file inside the library folder, ")
        );
        // A file with another name: that item alone.
        write(&root, "Found/renamed.jpg", 1);
        let moved =
            relink(&mut store, &root, ids[4], &root.join("Found/renamed.jpg")).expect("relinked");
        assert_eq!(moved.len(), 1);
        assert_eq!(stored(&store, ids[4]), path("Found/renamed.jpg"));
    }

    #[test]
    fn only_missing_originals_are_listed_and_removed_and_never_without_the_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("Pictures");
        let mut store = LibraryStore::open_in_memory().expect("store");
        let ids = store
            .insert_items(&[photo("a.jpg", 1), photo("b/c.jpg", 1), photo("d.jpg", 1)])
            .expect("insert");
        let files = store.stored_files().expect("files");
        let cache = ThumbnailCache::new(dir.path().join("cache"));
        // The folder is not there (an unmounted drive): every file would
        // look missing.
        assert!(missing(&root, &files).is_err());
        assert!(remove_missing(&mut store, &root, &cache, &ids).is_err());
        assert_eq!(store.stored_files().expect("files").len(), 3);

        write(&root, "a.jpg", 1);
        let mut gone = missing(&root, &files).expect("listed");
        gone.sort();
        assert_eq!(gone, vec![ids[1], ids[2]]);
        // Asked for all three: the one on disk stays, and its file.
        let removed = remove_missing(&mut store, &root, &cache, &ids).expect("removed");
        assert_eq!(removed, vec![ids[1], ids[2]]);
        assert_eq!(store.stored_files().expect("files").len(), 1);
        assert!(root.join("a.jpg").is_file());
    }

    #[test]
    fn the_folder_moved_is_where_the_paths_part() {
        let moved = |lost, found| moved_folder(&path(lost), &path(found));
        assert_eq!(
            moved("2019/05/a.jpg", "Old/2019/05/a.jpg"),
            Some((PathBuf::new(), PathBuf::from("Old")))
        );
        assert_eq!(
            moved("Trips/2019/a.jpg", "2019/a.jpg"),
            Some((PathBuf::from("Trips"), PathBuf::new()))
        );
        assert_eq!(
            moved("a/b/x.jpg", "c/x.jpg"),
            Some((PathBuf::from("a/b"), PathBuf::from("c")))
        );
        assert_eq!(moved("a/x.jpg", "a/y.jpg"), None);
    }
}
