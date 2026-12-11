// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::path::Path;

use glister_domain::{Album, CaptureFacts, CaptureTime, LocalDateTime, MediaItem, MediaKind, Tag};
use glister_faces::people::{MATCH_IOU, Thresholds};
use glister_faces::synthetic::{detection, rect};
use glister_faces::{Face, embed::Embedding};

use super::*;

const MODEL: &str = "model";

fn path(path: &str) -> RelativePath {
    RelativePath::new(path).expect("relative path")
}

fn photo(at: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: path(at),
        file_size: 10,
        mime_type: "image/jpeg".to_owned(),
        captured: Some(CaptureTime {
            local: LocalDateTime::from_seconds(1_000_000),
            utc_offset: None,
        }),
        imported_at_unix: 5,
        import_batch: 5,
        pixel_size: PixelSize::new(400, 300),
        orientation: Orientation::Rotate90,
        video_duration: None,
        favourite: true,
        hidden: true,
        trashed_at_unix: None,
        title: Some("Title".to_owned()),
        comment: Some("Comment".to_owned()),
        event: None,
        facts: CaptureFacts {
            camera_model: Some("Camera".to_owned()),
            modes: CaptureModes::MOTION_PHOTO,
            ..CaptureFacts::default()
        },
    }
}

fn identity(inode: u64) -> FileIdentity {
    FileIdentity { device: 7, inode }
}

fn new_file() -> NewFile {
    NewFile {
        file_size: 99,
        mime_type: "image/png".to_owned(),
        pixel_size: PixelSize::new(800, 600),
        orientation: Orientation::Normal,
        video_duration: None,
        capture_modes: CaptureModes::empty(),
        content_hash: ContentHash([3; 32]),
        modified_unix: Some(1_800_000_000),
    }
}

fn replacing(item: MediaItemId, from: &str, to: &str) -> Replacement {
    Replacement {
        item,
        from: path(from),
        to: path(to),
        placed: Some(PlacedFile {
            temporary: path(".glister-import-x.png"),
            file: identity(1),
        }),
        sidecar: Some(identity(2)),
    }
}

/// A library holding one photo with everything that makes it the user's.
fn library() -> (LibraryStore, MediaItemId) {
    let mut store = LibraryStore::open_in_memory().expect("store");
    store
        .connection
        .execute("INSERT INTO events (id, name) VALUES (1, 'Trip')", [])
        .expect("event");
    let mut item = photo("2020/a.jpg");
    item.event = glister_domain::EventId::new(1);
    let id = store.insert_items(&[item]).expect("insert")[0];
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
    (store, id)
}

fn count(store: &LibraryStore, sql: &str) -> i64 {
    store
        .connection
        .query_row(sql, [], |row| row.get(0))
        .expect("count")
}

fn hash_of(store: &LibraryStore, id: MediaItemId) -> Option<Vec<u8>> {
    store
        .connection
        .query_row(
            "SELECT content_hash FROM media_items WHERE id = ?1",
            [id.get()],
            |row| row.get(0),
        )
        .expect("hash")
}

fn replace(store: &mut LibraryStore, id: MediaItemId, to: &str) -> MediaItemId {
    store
        .journal_replacement(&replacing(id, "2020/a.jpg", to))
        .expect("journal");
    store
        .replace_file(
            id,
            &new_file(),
            Orientation::Normal,
            NewPicture::Another,
            100,
        )
        .expect("replaced")
}

#[test]
fn a_replaced_item_keeps_what_is_its_own_and_takes_the_new_files_facts() {
    let (mut store, id) = library();
    let before = store.item(id).expect("item").expect("exists");

    let file = replace(&mut store, id, "2020/a.png");

    let after = store.item(id).expect("item").expect("exists");
    // The item's own.
    assert_eq!(after.captured, before.captured);
    assert!(after.favourite && after.hidden);
    assert_eq!(after.title, before.title);
    assert_eq!(after.comment, before.comment);
    assert_eq!(after.event, before.event);
    assert_eq!(after.facts.camera_model, before.facts.camera_model);
    assert_eq!(after.imported_at_unix, before.imported_at_unix);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM album_items"), 1);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM item_tags"), 1);
    assert!(
        store
            .edited_facts(id)
            .expect("edited")
            .contains(EditedFacts::CAPTURE_TIME)
    );
    // The new file's.
    assert_eq!(after.path, path("2020/a.png"));
    assert_eq!(after.file_size, 99);
    assert_eq!(after.mime_type, "image/png");
    assert_eq!(after.pixel_size, PixelSize::new(800, 600));
    assert_eq!(after.orientation, Orientation::Normal);
    assert_eq!(after.facts.modes, CaptureModes::empty());
    assert_eq!(hash_of(&store, id), Some(vec![3; 32]));
    // Looked at again.
    assert_eq!(count(&store, "SELECT COUNT(*) FROM picture_signatures"), 0);
    assert_eq!(store.journaled_replacements(), Ok(Vec::new()));

    // The old file waits in the Trash, as an item of its own.
    let old = store.item(file).expect("item").expect("exists");
    assert_eq!(old.path, before.path);
    assert_eq!(old.trashed_at_unix, Some(100));
    assert_eq!(old.file_size, before.file_size);
    assert_eq!(old.pixel_size, before.pixel_size);
    assert_eq!(old.orientation, Orientation::Rotate90);
    assert_eq!(old.facts.modes, CaptureModes::MOTION_PHOTO);
    assert_eq!(old.captured, before.captured);
    assert!(!old.favourite && !old.hidden && old.title.is_none() && old.event.is_none());
    assert_eq!(hash_of(&store, file), Some(vec![1; 32]));
    assert_eq!(store.replaced_files(), Ok(vec![file]));
    assert_eq!(
        store.replaced_file(file),
        Ok(Some(ReplacedFile {
            file,
            file_path: path("2020/a.jpg"),
            item: id,
            item_path: path("2020/a.png"),
        }))
    );
    let trash: Vec<MediaItemId> = store
        .trash()
        .expect("trash")
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(trash, vec![file]);
}

#[test]
fn putting_back_swaps_the_files_and_again_swaps_them_back() {
    let (mut store, id) = library();
    let before = store.item(id).expect("item").expect("exists");
    let file = replace(&mut store, id, "2020/a-1.jpg");
    let replaced = store.item(id).expect("item").expect("exists");

    // Restoring it is refused but as its item's file.
    assert_eq!(store.restore_from_trash(&[file]), Ok(Vec::new()));
    // Not journaled: refused.
    assert_eq!(
        store.put_back(file, Orientation::Normal, 200),
        Err(StoreError::ReplacementChanged(id.get()))
    );
    let back = Replacement {
        item: id,
        from: path("2020/a-1.jpg"),
        to: path("2020/a.jpg"),
        placed: None,
        sidecar: None,
    };
    store.journal_replacement(&back).expect("journal");
    assert_eq!(store.put_back(file, Orientation::Normal, 200), Ok(id));

    let item = store.item(id).expect("item").expect("exists");
    assert_eq!(item.path, before.path);
    assert_eq!(item.pixel_size, before.pixel_size);
    assert_eq!(item.orientation, before.orientation);
    assert_eq!(item.facts.modes, before.facts.modes);
    assert_eq!(hash_of(&store, id), Some(vec![1; 32]));
    assert!(item.favourite && item.trashed_at_unix.is_none());
    let other = store.item(file).expect("item").expect("exists");
    assert_eq!(other.path, replaced.path);
    assert_eq!(other.mime_type, "image/png");
    assert_eq!(other.trashed_at_unix, Some(200));
    assert_eq!(store.journaled_replacements(), Ok(Vec::new()));

    // Again: the new file is the item's once more.
    store
        .journal_replacement(&Replacement {
            from: path("2020/a.jpg"),
            to: path("2020/a-1.jpg"),
            ..back
        })
        .expect("journal");
    assert_eq!(store.put_back(file, Orientation::Normal, 300), Ok(id));
    assert_eq!(
        store.item(id).expect("item").expect("exists").path,
        replaced.path
    );
    assert_eq!(
        store.item(file).expect("item").expect("exists").path,
        before.path
    );
}

#[test]
fn putting_back_the_file_of_an_item_in_the_trash_restores_the_item() {
    let (mut store, id) = library();
    let file = replace(&mut store, id, "2020/a-1.jpg");
    store.move_to_trash(&[id], 150).expect("trash");
    store
        .journal_replacement(&Replacement {
            item: id,
            from: path("2020/a-1.jpg"),
            to: path("2020/a.jpg"),
            placed: None,
            sidecar: None,
        })
        .expect("journal");

    assert_eq!(store.put_back(file, Orientation::Normal, 200), Ok(id));

    let item = store.item(id).expect("item").expect("exists");
    assert_eq!(
        (item.path, item.trashed_at_unix),
        (path("2020/a.jpg"), None)
    );
    let other = store.item(file).expect("item").expect("exists");
    assert_eq!(other.trashed_at_unix, Some(200));
}

#[test]
fn a_replacement_not_as_journaled_changes_nothing() {
    let (mut store, id) = library();
    // Nothing journaled.
    assert_eq!(
        store.replace_file(id, &new_file(), Orientation::Normal, NewPicture::Another, 1),
        Err(StoreError::ReplacementChanged(id.get()))
    );
    // Journaled from another path.
    store
        .journal_replacement(&replacing(id, "2020/b.jpg", "2020/a.png"))
        .expect("journal");
    assert_eq!(
        store.replace_file(id, &new_file(), Orientation::Normal, NewPicture::Another, 1),
        Err(StoreError::ReplacementChanged(id.get()))
    );
    store.forget_replacement(id).expect("forget");
    // In the Trash.
    store.move_to_trash(&[id], 1).expect("trash");
    store
        .journal_replacement(&replacing(id, "2020/a.jpg", "2020/a.png"))
        .expect("journal");
    assert_eq!(
        store.replace_file(id, &new_file(), Orientation::Normal, NewPicture::Another, 1),
        Err(StoreError::ReplacementChanged(id.get()))
    );
    assert_eq!(
        store.item(id).expect("item").expect("exists").path,
        path("2020/a.jpg")
    );
    assert_eq!(count(&store, "SELECT COUNT(*) FROM media_items"), 1);
    // Still journaled, for the caller to undo.
    assert_eq!(store.journaled_replacements().expect("journal").len(), 1);
}

#[test]
fn the_journal_keeps_what_it_is_given() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let id = store.insert_items(&[photo("a.jpg")]).expect("insert")[0];
    let placed = replacing(id, "a.jpg", "a.png");
    store.journal_replacement(&placed).expect("journal");
    assert_eq!(store.journaled_replacements(), Ok(vec![placed.clone()]));
    // One under way per item.
    assert!(store.journal_replacement(&placed).is_err());
    store.forget_replacement(id).expect("forget");
    let back = Replacement {
        placed: None,
        sidecar: None,
        ..placed
    };
    store.journal_replacement(&back).expect("journal");
    assert_eq!(store.journaled_replacements(), Ok(vec![back]));
}

#[test]
fn emptying_the_trash_takes_the_replaced_file_alone_and_its_item_frees_it() {
    let (mut store, id) = library();
    let file = replace(&mut store, id, "2020/a.png");
    let mut asked = Vec::new();
    let deleted = store
        .delete_from_trash(&[file, id], |item, stored: &Path| {
            asked.push((item, stored.to_owned()));
            true
        })
        .expect("emptied");
    assert_eq!(deleted, vec![file]);
    assert_eq!(asked, vec![(file, Path::new("2020/a.jpg").to_owned())]);
    assert!(store.item(id).expect("item").is_some());
    assert_eq!(store.replaced_files(), Ok(Vec::new()));

    // The item deleted for good, its replaced file is a plain one.
    let (mut store, id) = library();
    let file = replace(&mut store, id, "2020/a.png");
    store.move_to_trash(&[id], 150).expect("trash");
    assert_eq!(store.delete_from_trash(&[id], |_, _| true), Ok(vec![id]));
    assert_eq!(store.replaced_files(), Ok(Vec::new()));
    assert_eq!(store.restore_from_trash(&[file]), Ok(vec![file]));
}

#[test]
fn edits_go_with_the_file_they_were_made_on() {
    let (mut store, id) = library();
    let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
    store
        .set_edits(id, crop, glister_domain::Orientation::Normal)
        .expect("edit");
    let edits = |store: &LibraryStore| -> Vec<(MediaItemId, String)> {
        let mut edits: Vec<_> = store
            .edited_photos()
            .expect("edits")
            .into_iter()
            .map(|photo| (photo.item, photo.transformations))
            .collect();
        edits.sort_by_key(|(item, _)| item.get());
        edits
    };

    let written = store.sidecars_due().expect("due");
    store
        .record_sidecars(&[(id, written[0].wanted.clone())])
        .expect("written");

    let file = replace(&mut store, id, "2020/a.png");
    // The crop is the old file's, and comes back out of the item's
    // sidecar; the old file gets none.
    assert_eq!(edits(&store), [(file, crop.to_owned())]);
    let due: Vec<_> = store
        .sidecars_due()
        .expect("due")
        .into_iter()
        .map(|due| {
            (
                due.id,
                due.wanted.transformations,
                due.written.transformations,
            )
        })
        .collect();
    assert_eq!(due, [(id, None, Some(crop.to_owned()))]);

    // The new file edited too: putting back swaps both.
    let exposure = "[adjustments]\nexposure=1\n\n";
    store
        .set_edits(id, exposure, glister_domain::Orientation::Normal)
        .expect("edit the new file");
    store
        .journal_replacement(&Replacement {
            item: id,
            from: path("2020/a.png"),
            to: path("2020/a.jpg"),
            placed: None,
            sidecar: None,
        })
        .expect("journal");
    store
        .put_back(file, Orientation::Normal, 200)
        .expect("put back");
    assert_eq!(
        edits(&store),
        [(id, crop.to_owned()), (file, exposure.to_owned())]
    );
}

/// The photo of [`library`] made again at half its size, stored as it is.
fn shrunk_file() -> NewFile {
    NewFile {
        pixel_size: PixelSize::new(200, 150),
        orientation: Orientation::Rotate90,
        ..new_file()
    }
}

/// The same picture stored as the old file stores it: edits restated by
/// naming the turn and the two widths after them.
const SAME: NewPicture = NewPicture::Same {
    edits: |edits, turn, from, to| {
        Some(format!(
            "{edits}{}:{}>{}",
            turn.exif(),
            from.width(),
            to.width()
        ))
    },
};

#[test]
fn the_same_picture_made_again_keeps_its_looks_and_its_edits_restated() {
    let (mut store, id) = library();
    store.set_people_enabled(true).expect("people");
    let face = detection(
        rect(0),
        Embedding::normalized(vec![1.0; 128]).expect("non-zero"),
    );
    store
        .record_face_scans(MODEL, &Thresholds::SFACE, &[(id, vec![face])])
        .expect("scan");
    let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
    store
        .set_edits(id, crop, Orientation::Rotate90)
        .expect("edit");
    let edits = |store: &LibraryStore, item: MediaItemId| {
        store
            .edited_photo(item)
            .expect("edits")
            .map(|photo| photo.transformations)
    };

    store
        .journal_replacement(&replacing(id, "2020/a.jpg", "2020/a.jxl"))
        .expect("journal");
    let file = store
        .replace_file(id, &shrunk_file(), Orientation::Normal, SAME, 100)
        .expect("replaced");

    // Scanned still: its faces are not looked for again.
    assert!(store.unscanned_photos(MODEL).expect("unscanned").is_empty());
    assert_eq!(store.face_set().expect("faces").faces().count(), 1);
    // Its edits in the new file's pixels; the old file's as they were.
    assert_eq!(edits(&store, id), Some(format!("{crop}1:400>200")));
    assert_eq!(edits(&store, file), Some(crop.to_owned()));

    // Put back, the item has its file's edits again.
    store
        .journal_replacement(&Replacement {
            item: id,
            from: path("2020/a.jxl"),
            to: path("2020/a.jpg"),
            placed: None,
            sidecar: None,
        })
        .expect("journal");
    store
        .put_back(file, Orientation::Normal, 200)
        .expect("put back");
    assert_eq!(edits(&store, id), Some(crop.to_owned()));
}

#[test]
fn edits_that_cannot_follow_the_same_picture_refuse_the_replacement() {
    let (mut store, id) = library();
    store
        .set_edits(id, "[crop]\n", Orientation::Rotate90)
        .expect("edit");
    store
        .journal_replacement(&replacing(id, "2020/a.jpg", "2020/a.jxl"))
        .expect("journal");
    let refused = Err(StoreError::EditsCannotFollow(id.get()));
    let upright = NewFile {
        orientation: Orientation::Normal,
        ..shrunk_file()
    };
    let never = NewPicture::Same {
        edits: |_, _, _, _| None,
    };
    assert_eq!(
        store.replace_file(id, &shrunk_file(), Orientation::Normal, never, 100),
        refused
    );
    assert_eq!(
        store.item(id).expect("item").expect("exists").path,
        path("2020/a.jpg")
    );

    // A photo without edits is replaced by either.
    let (mut store, id) = library();
    store
        .journal_replacement(&replacing(id, "2020/a.jpg", "2020/a.jxl"))
        .expect("journal");
    store
        .replace_file(id, &upright, Orientation::Normal, never, 100)
        .expect("replaced");
}

/// A detection near `rect(0)`, overlapping it by at least
/// [`MATCH_IOU`].
fn face_near_the_first() -> Face {
    let mut bounds = rect(0);
    bounds.x += 0.01;
    assert!(bounds.iou(&rect(0)) >= MATCH_IOU);
    detection(
        bounds,
        Embedding::normalized(vec![1.0; 128]).expect("non-zero"),
    )
}

#[test]
fn a_named_face_keeps_its_name_once_the_new_file_is_scanned() {
    let (mut store, id) = library();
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
    let person = store.name_faces("Ada", &[named]).expect("named");

    replace(&mut store, id, "2020/a.png");

    let unscanned: Vec<MediaItemId> = store
        .unscanned_photos(MODEL)
        .expect("unscanned")
        .into_iter()
        .map(|photo| photo.id)
        .collect();
    assert_eq!(unscanned, vec![id]);
    store
        .record_face_scans(
            MODEL,
            &Thresholds::SFACE,
            &[(id, vec![face_near_the_first()])],
        )
        .expect("rescan");
    let set = store.face_set().expect("faces");
    let faces: Vec<_> = set.faces().collect();
    assert_eq!(faces.len(), 1);
    assert_eq!(faces[0].id, named);
    assert_eq!(faces[0].person(), Some(person));
    assert_eq!(faces[0].bounds, face_near_the_first().bounds);
}

#[test]
fn a_photo_rotated_in_glister_stays_turned_once_replaced() {
    let (mut store, id) = library();
    let turned = store
        .rotate(&[id], glister_domain::QuarterTurn::Clockwise, &[])
        .expect("rotate")[0]
        .after
        .orientation;
    assert_eq!(turned, Orientation::Rotate180);

    replace(&mut store, id, "2020/a.png");

    // The new file says upright; the item is still as the user turned it.
    let after = store.item(id).expect("item").expect("exists");
    assert_eq!(after.orientation, turned);
    assert!(
        store
            .edited_facts(id)
            .expect("edited")
            .contains(EditedFacts::ORIENTATION)
    );
}

#[test]
fn the_same_picture_stored_turned_shows_as_it_did_with_its_edits_turned() {
    let (mut store, id) = library();
    let crop = "[crop]\nleft=1\ntop=2\nright=30\nbottom=40\n\n";
    store
        .set_edits(id, crop, Orientation::Rotate90)
        .expect("edit");
    // The file says a quarter turn; the user turned it a quarter more.
    let shown = store
        .rotate(&[id], glister_domain::QuarterTurn::Clockwise, &[])
        .expect("rotate")[0]
        .after
        .orientation;
    assert_eq!(shown, Orientation::Rotate180);

    // Made again upright: the file's quarter turn is in its pixels now.
    let upright = NewFile {
        orientation: Orientation::Normal,
        ..shrunk_file()
    };
    store
        .journal_replacement(&replacing(id, "2020/a.jpg", "2020/a.jxl"))
        .expect("journal");
    let file = store
        .replace_file(id, &upright, Orientation::Rotate90, SAME, 100)
        .expect("replaced");

    // Only the user's quarter turn is left to make, and the edits were
    // given the turn.
    let after = store.item(id).expect("item").expect("exists");
    assert_eq!(after.orientation, Orientation::Rotate90);
    let edits = store.edited_photo(id).expect("edits").expect("edited");
    assert_eq!(edits.transformations, format!("{crop}6:400>200"));

    // Put back, the turn goes the other way: shown as before, with the
    // edits its file had.
    store
        .journal_replacement(&Replacement {
            item: id,
            from: path("2020/a.jxl"),
            to: path("2020/a.jpg"),
            placed: None,
            sidecar: None,
        })
        .expect("journal");
    store
        .put_back(file, Orientation::Rotate270, 200)
        .expect("put back");
    let after = store.item(id).expect("item").expect("exists");
    assert_eq!(after.orientation, Orientation::Rotate180);
    let edits = store.edited_photo(id).expect("edits").expect("edited");
    assert_eq!(edits.transformations, crop);
}

#[test]
fn a_photo_rotated_after_its_file_was_replaced_stays_turned_once_put_back() {
    let (mut store, id) = library();
    let file = replace(&mut store, id, "2020/a.png");
    // Turned upside down from what the new file says, which is neither
    // file's own orientation.
    let mut turned = Orientation::Normal;
    for _ in 0..2 {
        turned = store
            .rotate(&[id], glister_domain::QuarterTurn::Clockwise, &[])
            .expect("rotate")[0]
            .after
            .orientation;
    }
    let original = store.item(file).expect("item").expect("exists").orientation;
    assert_ne!(turned, original);

    store
        .journal_replacement(&Replacement {
            item: id,
            from: path("2020/a.png"),
            to: path("2020/a.jpg"),
            placed: None,
            sidecar: None,
        })
        .expect("journal");
    store
        .put_back(file, Orientation::Normal, 200)
        .expect("put back");

    let after = store.item(id).expect("item").expect("exists");
    assert_eq!(after.orientation, turned);
}
