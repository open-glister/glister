// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize};
use glister_faces::Face;
use glister_faces::people::{Correction, Thresholds};
use glister_faces::synthetic::{Model, Random, detection, rect, sample};

use super::*;

const MODEL: &str = "model";

fn photo(index: u64) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(format!("{index}.jpg")).expect("relative path"),
        file_size: 1,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: index as i64,
        import_batch: index as i64,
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

fn id(photo: u64) -> MediaItemId {
    MediaItemId::new(photo as i64).expect("positive")
}

/// Six photos: identity 0 in slot 0 of each, identity 1 in slot 1 of the
/// first four. Face ids follow photo then slot: photo `p` holds faces
/// `2p - 1` (identity 0) for `p` ≤ 4, interleaved with identity 1.
fn scanned_library() -> LibraryStore {
    let mut store = LibraryStore::open_in_memory().expect("store");
    scan_library(&mut store);
    store
}

/// Fills `store` as [`scanned_library`] describes.
fn scan_library(store: &mut LibraryStore) {
    let items: Vec<MediaItem> = (1..=6).map(photo).collect();
    store.insert_items(&items).expect("insert");
    store.set_people_enabled(true).expect("enable");
    store
        .record_face_scans(MODEL, &Thresholds::SFACE, &scans())
        .expect("record");
}

/// The detections of [`scanned_library`]'s photos: the same each time.
fn scans() -> Vec<(MediaItemId, Vec<Face>)> {
    let mut random = Random(7);
    let model = Model::new(MODEL, 2, &mut random);
    (1..=6)
        .map(|p| {
            let mut faces = vec![detection(rect(0), sample(&model.centres[0], &mut random))];
            if p <= 4 {
                faces.push(detection(rect(1), sample(&model.centres[1], &mut random)));
            }
            (id(p), faces)
        })
        .collect()
}

/// `person`'s cover, and whether the user chose it.
fn cover(store: &LibraryStore, person: PersonId) -> (Option<FaceId>, bool) {
    let people = store.people().expect("people");
    let summary = people
        .iter()
        .find(|summary| summary.id == person)
        .expect("the person");
    (
        summary.cover.as_ref().map(|cover| cover.face),
        summary.cover_chosen,
    )
}

/// The face in `slot` of photo `item`.
fn face_at(store: &LibraryStore, item: u64, slot: u64) -> FaceId {
    store
        .item_faces(id(item))
        .expect("faces")
        .into_iter()
        .find(|face| (face.face.bounds.x - rect(slot).x).abs() < 0.001)
        .expect("a face in that slot")
        .face
        .face
}

#[test]
fn people_and_groups_list_their_photos_and_a_cover() {
    let mut store = scanned_library();
    let groups = store.unnamed_groups().expect("groups");
    assert_eq!(
        groups.iter().map(|group| group.faces).collect::<Vec<_>>(),
        [6, 4]
    );
    assert_eq!(groups[0].suggestion, None);

    // Naming one face of the first group: the rest follow automatically,
    // and the face named by hand becomes the cover.
    let named = face_at(&store, 3, 0);
    let person = store.name_faces("A", &[named]).expect("name");
    store
        .recompute_faces(MODEL, &Thresholds::SFACE)
        .expect("recompute");
    let people = store.people().expect("people");
    assert_eq!(people.len(), 1);
    assert_eq!(
        (people[0].id, people[0].name.as_str(), people[0].hidden),
        (person, "A", false)
    );
    assert_eq!(people[0].photos, 6);
    let cover = people[0].cover.as_ref().expect("a cover");
    assert_eq!((cover.face, cover.item), (named, id(3)));
    assert_eq!(cover.path, RelativePath::new("3.jpg").expect("path"));
    assert_eq!(store.person_faces(person).map(|faces| faces.len()), Ok(6));
    let groups = store.unnamed_groups().expect("groups");
    assert_eq!(groups.len(), 1);
    let group = store.group_faces(groups[0].cluster).expect("group");
    assert_eq!(group.len(), 4);
    assert!(group.iter().all(|face| face.person.is_none()));
    // Newest photo first.
    assert_eq!(group[0].face.item, id(4));

    // A photo in the Trash counts nowhere.
    store
        .connection
        .execute(
            "UPDATE media_items SET trashed_at_unix = 1 WHERE id = 4",
            [],
        )
        .expect("trash");
    let mut items = store.person_items(person).expect("items");
    items.sort();
    assert_eq!(items, [id(1), id(2), id(3), id(5), id(6)]);
    assert_eq!(store.people().expect("people")[0].photos, 5);
    assert_eq!(store.unnamed_groups().expect("groups")[0].faces, 3);
}

#[test]
fn a_photo_lists_its_faces_with_who_they_are() {
    let mut store = scanned_library();
    let first = face_at(&store, 1, 0);
    let second = face_at(&store, 1, 1);
    let person = store.name_faces("A", &[first]).expect("name");
    store
        .apply_face_corrections(&[Correction::Ignore { face: second }])
        .expect("ignore");

    let faces = store.item_faces(id(1)).expect("faces");

    assert_eq!(faces.len(), 2);
    assert_eq!(faces[0].face.face, first);
    assert_eq!(faces[0].person, Some((person, true)));
    assert_eq!((faces[1].status, faces[1].person), (Status::Ignored, None));
    // "Not a face" is left out.
    store
        .apply_face_corrections(&[Correction::NotAFace { face: second }])
        .expect("not a face");
    assert_eq!(store.item_faces(id(1)).map(|faces| faces.len()), Ok(1));
}

#[test]
fn naming_faces_is_all_or_nothing() {
    let mut store = scanned_library();
    let face = face_at(&store, 1, 0);

    assert_eq!(
        store.name_faces("A", &[face, 999]),
        Err(StoreError::UnknownFace(999))
    );
    assert_eq!(store.people(), Ok(Vec::new()));
    let person = store.name_faces("A", &[face]).expect("name");
    assert_eq!(
        store.item_faces(id(1)).expect("faces")[0].person,
        Some((person, true))
    );
}

#[test]
fn people_are_renamed_and_hidden() {
    let mut store = scanned_library();
    let person = store
        .name_faces("A", &[face_at(&store, 1, 0)])
        .expect("name");

    store.rename_person(person, "B").expect("rename");
    store.set_person_hidden(person, true).expect("hide");

    let people = store.people().expect("people");
    assert_eq!((people[0].name.as_str(), people[0].hidden), ("B", true));
    assert_eq!(
        store.rename_person(person + 1, "C"),
        Err(StoreError::UnknownPerson(person + 1))
    );
    assert_eq!(
        store.set_person_hidden(person + 1, true),
        Err(StoreError::UnknownPerson(person + 1))
    );
    // An empty name is refused by the schema.
    assert!(store.rename_person(person, "").is_err());
}

#[test]
fn a_chosen_main_face_stands_for_the_person_through_scans_and_reopening() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("library.db");
    let mut store = LibraryStore::open(&path).expect("store");
    scan_library(&mut store);
    let named = face_at(&store, 3, 0);
    let person = store.name_faces("A", &[named]).expect("name");
    store
        .recompute_faces(MODEL, &Thresholds::SFACE)
        .expect("recompute");
    assert_eq!(cover(&store, person), (Some(named), false));
    let chosen = face_at(&store, 5, 0);
    assert_eq!(
        store.item_faces(id(5)).expect("faces")[0].person,
        Some((person, false)),
        "found by the machine"
    );

    store.set_main_face(person, Some(chosen)).expect("choose");

    assert_eq!(cover(&store, person), (Some(chosen), true));
    // Choosing it says it is them.
    assert_eq!(
        store.item_faces(id(5)).expect("faces")[0].person,
        Some((person, true))
    );
    // A rescan by another model, and its recompute, keep it.
    store
        .record_face_scans("other model", &Thresholds::SFACE, &scans())
        .expect("rescan");
    store
        .recompute_faces("other model", &Thresholds::SFACE)
        .expect("recompute");
    assert_eq!(cover(&store, person), (Some(chosen), true));
    // In the Trash, the automatic choice stands in until it comes back.
    let trash = |store: &LibraryStore, trashed: Option<i64>| {
        store
            .connection
            .execute(
                "UPDATE media_items SET trashed_at_unix = ?1 WHERE id = 5",
                [trashed],
            )
            .expect("trash");
    };
    trash(&store, Some(1));
    assert_eq!(cover(&store, person), (Some(named), false));
    trash(&store, None);
    drop(store);
    let mut store = LibraryStore::open(&path).expect("reopen");
    assert_eq!(cover(&store, person), (Some(chosen), true));

    store.set_main_face(person, None).expect("automatic");
    assert_eq!(cover(&store, person), (Some(named), false));
}

#[test]
fn a_main_face_that_stops_being_theirs_falls_back_to_the_automatic_choice() {
    let mut store = scanned_library();
    let named = face_at(&store, 3, 0);
    let person = store.name_faces("A", &[named]).expect("name");
    let other = store
        .name_faces("B", &[face_at(&store, 1, 1)])
        .expect("name");
    let chosen = face_at(&store, 5, 0);
    // As on their page, which shows only their faces.
    let choose = |store: &mut LibraryStore| {
        store
            .apply_face_corrections(&[Correction::Assign {
                face: chosen,
                person,
            }])
            .expect("theirs");
        store.set_main_face(person, Some(chosen)).expect("choose");
        assert_eq!(cover(store, person), (Some(chosen), true));
    };

    choose(&mut store);
    store
        .apply_face_corrections(&[Correction::Assign {
            face: chosen,
            person: other,
        }])
        .expect("reassign");
    assert_eq!(cover(&store, person), (Some(named), false));
    // The choice is gone, not waiting for the face to come back.
    store
        .apply_face_corrections(&[Correction::Assign {
            face: chosen,
            person,
        }])
        .expect("give back");
    assert_eq!(cover(&store, person), (Some(named), false));

    choose(&mut store);
    store
        .apply_face_corrections(&[Correction::Reject {
            face: chosen,
            person,
        }])
        .expect("not them");
    assert_eq!(cover(&store, person), (Some(named), false));

    choose(&mut store);
    store
        .apply_face_corrections(&[Correction::NotAFace { face: chosen }])
        .expect("not a face");
    store
        .apply_face_corrections(&[Correction::Restore { face: chosen }])
        .expect("restore");
    assert_eq!(cover(&store, person), (Some(named), false));

    // Neither an unknown face nor an unknown person changes anything.
    assert_eq!(
        store.set_main_face(person, Some(999)),
        Err(StoreError::UnknownFace(999))
    );
    assert_eq!(
        store.set_main_face(999, Some(chosen)),
        Err(StoreError::UnknownPerson(999))
    );
    assert_eq!(cover(&store, person), (Some(named), false));

    choose(&mut store);
    store.delete_all_face_data().expect("delete");
    let chosen_left: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM persons WHERE main_face_id IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(chosen_left, 0);
}

#[test]
fn a_main_face_chosen_after_a_correction_leaves_the_correction_standing() {
    let mut store = scanned_library();
    let named = face_at(&store, 3, 0);
    let person = store.name_faces("A", &[named]).expect("name");
    let face = face_at(&store, 5, 0);
    store
        .apply_face_corrections(&[Correction::Assign { face, person }])
        .expect("theirs");
    let rejections = |store: &LibraryStore| -> i64 {
        store
            .connection
            .query_row("SELECT COUNT(*) FROM face_rejections", [], |row| row.get(0))
            .expect("count")
    };

    // "Not them", then a "Use as main face" queued before the page refreshed.
    store
        .apply_face_corrections(&[Correction::Reject { face, person }])
        .expect("not them");
    assert_eq!(
        store.set_main_face(person, Some(face)),
        Err(StoreError::FaceChanged(face))
    );
    assert_ne!(
        store.item_faces(id(5)).expect("faces")[0].person,
        Some((person, true))
    );
    assert_eq!(rejections(&store), 1, "the correction stands");
    assert_eq!(cover(&store, person), (Some(named), false));

    // The same for a face ignored meanwhile.
    store
        .apply_face_corrections(&[Correction::Ignore { face: named }])
        .expect("ignore");
    assert_eq!(
        store.set_main_face(person, Some(named)),
        Err(StoreError::FaceChanged(named))
    );
}
