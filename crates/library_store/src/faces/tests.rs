// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::collections::BTreeSet;
use std::time::Duration;

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize};
use glister_faces::people::{MATCH_IOU, UserFacts};
use glister_faces::synthetic::{
    Detector, Model, PHOTOS, Random, Scene, UserAction, detection, random_action, rect,
};

use super::*;

const MODEL: &str = "model";
const SFACE: Thresholds = Thresholds::SFACE;

fn item(index: u64, kind: MediaKind) -> MediaItem {
    MediaItem {
        kind,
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

/// A library of `count` photos, ids 1 to `count`, with People on.
fn library(count: u64) -> LibraryStore {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let items: Vec<MediaItem> = (1..=count).map(|i| item(i, MediaKind::Photo)).collect();
    store.insert_items(&items).expect("insert");
    store.set_people_enabled(true).expect("enable");
    store
}

fn id(photo: u64) -> MediaItemId {
    MediaItemId::new(photo as i64).expect("positive")
}

/// A detection whose values are all distinct, to catch swapped columns.
fn odd_face(slot: u64) -> Face {
    let vector: Vec<f32> = (0..128)
        .map(|i| (i as f32 * 0.37 + slot as f32).sin())
        .collect();
    let mut face = detection(rect(slot), Embedding::normalized(vector).expect("non-zero"));
    face.landmarks = std::array::from_fn(|i| Point {
        x: 0.1 + i as f32 * 0.013,
        y: 0.2 + i as f32 * 0.017,
    });
    face.score = 0.912_345;
    face.quality = Quality {
        size: 123.456,
        sharpness: 78.9,
        frontality: 0.654_321,
    };
    face
}

type MachinePass = dyn FnOnce(&mut FaceSet);

/// Runs `pass` as a machine pass would, through the same write.
fn run_machine_pass(store: &mut LibraryStore, pass: impl FnOnce(&mut FaceSet)) -> StoreResult<()> {
    let transaction = store.connection.transaction()?;
    let before = load(&transaction)?;
    let mut after = before.clone();
    pass(&mut after);
    write_machine_pass(&transaction, &before, &after, &[])?;
    transaction.commit()?;
    Ok(())
}

#[test]
fn people_is_off_by_default_and_stores_nothing_while_off() {
    let mut store = library(1);
    store.set_people_enabled(false).expect("disable");
    let fresh = LibraryStore::open_in_memory().expect("store");
    assert_eq!(fresh.people_enabled(), Ok(false));

    let stored = store.record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0)])]);

    assert_eq!(stored, Ok(false));
    assert_eq!(store.face_stats(MODEL).map(|stats| stats.faces), Ok(0));
    assert_eq!(store.unscanned_photos(MODEL).map(|p| p.len()), Ok(1));
}

#[test]
fn a_scan_round_trips_bit_for_bit() {
    let mut store = library(2);
    let faces = vec![odd_face(0), odd_face(2)];

    assert_eq!(
        store.record_face_scans(MODEL, &SFACE, &[(id(1), faces.clone()), (id(2), vec![])]),
        Ok(true)
    );

    let mut expected = FaceSet::new();
    expected.rescan(1, MODEL, faces);
    expected.rescan(2, MODEL, vec![]);
    expected.recompute(MODEL, &SFACE);
    assert_eq!(store.face_set(), Ok(expected));
    // Reopened from scratch, ids continue after the stored ones.
    assert_eq!(store.face_set().map(|set| set.next_face_id()), Ok(3));
}

#[test]
fn photos_are_listed_until_scanned_by_the_active_embedder() {
    let mut store = LibraryStore::open_in_memory().expect("store");
    let mut trashed = item(3, MediaKind::Photo);
    trashed.trashed_at_unix = Some(10);
    let ids = store
        .insert_items(&[
            item(1, MediaKind::Photo),
            item(2, MediaKind::Video),
            trashed,
            item(4, MediaKind::Photo),
        ])
        .expect("insert");
    store.set_people_enabled(true).expect("enable");
    let listed = |store: &LibraryStore, embedder: &str| -> Vec<MediaItemId> {
        store
            .unscanned_photos(embedder)
            .expect("list")
            .into_iter()
            .map(|photo| photo.id)
            .collect()
    };
    // Photos only, outside the Trash, newest first.
    assert_eq!(listed(&store, "old"), [ids[3], ids[0]]);

    store
        .record_face_scans("old", &SFACE, &[(ids[0], vec![])])
        .expect("record");
    assert_eq!(listed(&store, "old"), [ids[3]]);
    assert_eq!(listed(&store, "new"), [ids[3], ids[0]]);

    // A photo deleted while it was analysed is skipped.
    store
        .connection
        .execute("DELETE FROM media_items WHERE id = ?1", [ids[3].get()])
        .expect("delete");
    assert_eq!(
        store.record_face_scans("old", &SFACE, &[(ids[3], vec![odd_face(0)])]),
        Ok(true)
    );
    assert_eq!(store.face_stats("old").map(|stats| stats.faces), Ok(0));
}

#[test]
fn a_machine_pass_never_writes_a_user_fact() {
    let mut store = library(1);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0), odd_face(1)])])
        .expect("record");
    let person = store.create_person("A").expect("person");
    store
        .apply_face_corrections(&[Correction::Assign { face: 1, person }])
        .expect("assign");
    let stored = store.face_set().expect("load");

    let changes: [Box<MachinePass>; 3] = [
        Box::new(|set| set.apply(Correction::NotAFace { face: 2 }).expect("face")),
        Box::new(move |set| {
            set.apply(Correction::Reject { face: 1, person })
                .expect("face");
        }),
        // A rescan of another photo's faces is fine, but forgetting the
        // named face of this one is not: rebuild the set without it.
        Box::new(|set| {
            let kept: Vec<StoredFace> = set.faces().filter(|f| f.id != 1).cloned().collect();
            let mut rebuilt = FaceSet::with_next_face_id(set.next_face_id());
            for face in kept {
                rebuilt.insert(face);
            }
            *set = rebuilt;
        }),
    ];
    for change in changes {
        assert_eq!(
            run_machine_pass(&mut store, change),
            Err(StoreError::MachinePassChangedUserFacts)
        );
        assert_eq!(store.face_set().as_ref(), Ok(&stored), "nothing written");
    }
    // Machine state alone goes through.
    run_machine_pass(&mut store, |set| {
        set.rescan(1, MODEL, vec![odd_face(0)]);
    })
    .expect("machine state only");
    assert_eq!(store.face_set().map(|set| set.faces().count()), Ok(1));
}

/// Issue #56: the recompute computes without the write lock, so a
/// correction made meanwhile is stored at once; the recompute, now stale,
/// writes nothing over it, and the next one starts from it.
#[test]
fn a_correction_made_during_a_recompute_is_stored_at_once_and_survives_it() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("library.db");
    let mut store = LibraryStore::open(&path).expect("store");
    let items: Vec<MediaItem> = (1..=3).map(|i| item(i, MediaKind::Photo)).collect();
    store.insert_items(&items).expect("insert");
    store.set_people_enabled(true).expect("enable");
    // The same face on three photos; the first two are Ada.
    let scans: Vec<_> = (1..=3)
        .map(|photo| (id(photo), vec![odd_face(0)]))
        .collect();
    store
        .record_face_scans(MODEL, &SFACE, &scans)
        .expect("record");
    let face_on = |store: &LibraryStore, photo: u64| -> StoredFace {
        let set = store.face_set().expect("load");
        let face = set
            .faces()
            .find(|face| face.photo == photo)
            .expect("a face");
        face.clone()
    };
    let (first, second, third) = (
        face_on(&store, 1).id,
        face_on(&store, 2).id,
        face_on(&store, 3).id,
    );
    let ada = store.create_person("Ada").expect("person");
    let bob = store.create_person("Bob").expect("person");
    store
        .apply_face_corrections(&[
            Correction::Assign {
                face: first,
                person: ada,
            },
            Correction::Assign {
                face: second,
                person: ada,
            },
        ])
        .expect("named");

    // A recompute reads the faces and works out that the third is Ada...
    let before = store.face_set().expect("snapshot");
    let mut after = before.clone();
    let suggestions = after.recompute(MODEL, &SFACE);
    let machine = Some(Assignment {
        person: ada,
        by: AssignedBy::Machine,
    });
    assert_eq!(after.face(third).expect("face").assignment, machine);
    // ...while the user says it is Bob, from another connection that would
    // fail at once if the recompute held the write lock.
    let mut window = LibraryStore::open(&path).expect("window");
    window.set_busy_timeout(Duration::ZERO).expect("timeout");
    window
        .apply_face_corrections(&[Correction::Assign {
            face: third,
            person: bob,
        }])
        .expect("stored at once");
    let bobs = Some(Assignment {
        person: bob,
        by: AssignedBy::User,
    });
    assert_eq!(face_on(&store, 3).assignment, bobs, "visible at once");

    // The stale result is not written over the correction.
    assert_eq!(
        store.write_recompute(&before, &after, &suggestions),
        Ok(false)
    );
    assert_eq!(face_on(&store, 3).assignment, bobs);
    // The next recompute starts from it.
    assert_eq!(store.recompute_faces(MODEL, &SFACE), Ok(true));
    assert_eq!(face_on(&store, 3).assignment, bobs);
    assert_eq!(
        store.face_set().map(|set| set.rejections().clone()),
        Ok(BTreeSet::new()),
        "the third face was never Ada's to the user"
    );
}

/// A scanner batch whose recompute fails, here on a trigger standing for
/// a busy database, is stored all the same: the scanner goes on.
#[test]
fn a_batch_whose_recompute_fails_is_stored() {
    let mut store = library(3);
    store
        .connection
        .execute_batch(
            "CREATE TEMP TRIGGER no_clusters BEFORE UPDATE OF cluster_id ON faces \
             WHEN NEW.cluster_id IS NOT NULL BEGIN SELECT RAISE(ABORT, 'busy'); END;",
        )
        .expect("trigger");
    // The same face on three photos: the recompute groups them.
    let scans: Vec<_> = (1..=3)
        .map(|photo| (id(photo), vec![odd_face(0)]))
        .collect();

    assert_eq!(store.record_face_scans(MODEL, &SFACE, &scans), Ok(true));

    let set = store.face_set().expect("load");
    assert_eq!(set.faces().count(), 3, "the batch is stored");
    assert!(
        set.faces().all(|face| face.cluster.is_none()),
        "not recomputed"
    );
    assert_eq!(
        store.unscanned_photos(MODEL).map(|photos| photos.len()),
        Ok(0)
    );
    store
        .connection
        .execute_batch("DROP TRIGGER no_clusters;")
        .expect("drop");
    assert_eq!(store.recompute_faces(MODEL, &SFACE), Ok(true));
    let set = store.face_set().expect("load");
    assert!(
        set.faces().all(|face| face.cluster.is_some()),
        "recomputed later"
    );
}

#[test]
fn people_ids_are_never_reused_and_merges_delete_the_merged() {
    let mut store = library(1);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0)])])
        .expect("record");
    let a = store.create_person("A").expect("person");
    let b = store.create_person("B").expect("person");
    store
        .apply_face_corrections(&[
            Correction::Assign { face: 1, person: b },
            Correction::Merge { from: b, into: a },
            Correction::DeletePerson { person: a },
        ])
        .expect("corrections");
    let people: i64 = store
        .connection
        .query_row("SELECT COUNT(*) FROM persons", [], |row| row.get(0))
        .expect("count");
    assert_eq!(people, 0);
    assert!(store.create_person("C").expect("person") > b);
    // Merging into someone deleted fails, and keeps the merged person.
    let c = store.create_person("D").expect("person");
    assert_eq!(
        store.apply_face_corrections(&[Correction::Merge { from: c, into: a }]),
        Err(StoreError::UnknownPerson(a))
    );
    assert_eq!(store.face_stats(MODEL).map(|stats| stats.people), Ok(2));
    // A failing correction leaves everything as it was.
    let before = store.face_set().expect("load");
    assert_eq!(
        store.apply_face_corrections(&[
            Correction::Ignore { face: 1 },
            Correction::Ignore { face: 99 }
        ]),
        Err(StoreError::UnknownFace(99))
    );
    assert_eq!(store.face_set(), Ok(before));
}

/// Issue #37 through the database: every pass is stored and read back,
/// and must equal the same passes made in memory, while corrections
/// survive rescans and an embedder change.
#[test]
fn corrections_survive_rescans_and_an_embedder_change_through_the_database() {
    for seed in 0..16 {
        let mut random = Random(seed);
        let identities = 6;
        let old = Model::new("old", identities, &mut random);
        let new = Model::new("new", identities, &mut random);
        let scene = Scene::new(&mut random, identities);
        let mut store = library(PHOTOS);
        let mut mirror = FaceSet::new();
        let mut people: Vec<PersonId> = (0..5)
            .map(|i| store.create_person(&format!("P{i}")).expect("person"))
            .collect();

        let check = |store: &LibraryStore, mirror: &FaceSet, step: &str| {
            assert_eq!(
                store.face_set().as_ref(),
                Ok(mirror),
                "seed {seed}: {step}: stored state differs"
            );
        };
        let scan = |store: &mut LibraryStore,
                    mirror: &mut FaceSet,
                    model: &Model,
                    detector: Detector,
                    photos: std::ops::RangeInclusive<u64>,
                    random: &mut Random| {
            let scans = scene.scan(model, detector, photos, random);
            // Several batches, as the scanner stores them.
            for batch in scans.chunks(7) {
                let items: Vec<(MediaItemId, Vec<Face>)> = batch
                    .iter()
                    .map(|(photo, faces)| (id(*photo), faces.clone()))
                    .collect();
                assert_eq!(
                    store.record_face_scans(model.name, &SFACE, &items),
                    Ok(true)
                );
                for (photo, faces) in batch {
                    mirror.rescan(*photo, model.name, faces.clone());
                }
                let mut suggestions = mirror.recompute(model.name, &SFACE);
                suggestions.sort_by_key(|suggestion| suggestion.cluster);
                assert_eq!(store.face_suggestions(), Ok(suggestions), "seed {seed}");
            }
        };

        scan(
            &mut store,
            &mut mirror,
            &old,
            Detector::Steady,
            1..=PHOTOS,
            &mut random,
        );
        check(&store, &mirror, "first scan");
        for _ in 0..40 {
            let faces: Vec<FaceId> = mirror.faces().map(|face| face.id).collect();
            match random_action(&faces, &people, &mut random) {
                UserAction::Correct(correction) => {
                    store
                        .apply_face_corrections(&[correction])
                        .expect("correction");
                    mirror.apply(correction).expect("listed face");
                    let gone = match correction {
                        Correction::Merge { from, into } if from != into => Some(from),
                        Correction::DeletePerson { person } => Some(person),
                        _ => None,
                    };
                    for slot in people.iter_mut().filter(|slot| Some(**slot) == gone) {
                        *slot = store.create_person("New").expect("person");
                    }
                }
                UserAction::Draw { photo, bounds } => {
                    let drawn = store.draw_face(id(photo), bounds).expect("draw");
                    assert_eq!(drawn, mirror.draw(photo, bounds), "seed {seed}");
                }
            }
            if random.below(4) == 0 {
                store.recompute_faces(old.name, &SFACE).expect("recompute");
                mirror.recompute(old.name, &SFACE);
            }
            check(&store, &mirror, "correction");
        }
        store.recompute_faces(old.name, &SFACE).expect("recompute");
        mirror.recompute(old.name, &SFACE);
        let facts: UserFacts = mirror.user_facts();
        assert!(!facts.faces.is_empty(), "seed {seed}: no correction stored");

        let steps = [
            (&old, Detector::Missing, 1..=PHOTOS, "rescan"),
            (&new, Detector::Missing, 1..=15, "partial embedder change"),
            (&new, Detector::Missing, 16..=PHOTOS, "embedder change"),
            (&new, Detector::Shrinking, 1..=PHOTOS, "shrunken boxes"),
        ];
        for (model, detector, photos, step) in steps {
            scan(
                &mut store,
                &mut mirror,
                model,
                detector,
                photos,
                &mut random,
            );
            check(&store, &mirror, step);
            assert_eq!(
                store.face_set().map(|set| set.user_facts()),
                Ok(facts.clone()),
                "seed {seed}: {step}"
            );
        }
        assert!(store.unscanned_photos(new.name).expect("list").is_empty());
        assert_eq!(
            store.unscanned_photos(old.name).map(|photos| photos.len()),
            Ok(PHOTOS as usize)
        );
    }
}

#[test]
fn deleting_all_face_data_leaves_nothing_behind() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("library.db");
    let marker = odd_face(1);
    let pattern = floats_to_db(&marker.embedding.as_slice()[..8]);
    // A face that a rescan replaces before the deletion.
    let replaced = odd_face(3);
    let replaced_pattern = floats_to_db(&replaced.embedding.as_slice()[..8]);
    {
        let mut store = LibraryStore::open(&path).expect("store");
        store
            .insert_items(&[item(1, MediaKind::Photo)])
            .expect("insert");
        store.set_people_enabled(true).expect("enable");
        store
            .record_face_scans(MODEL, &SFACE, &[(id(1), vec![replaced])])
            .expect("record");
        store
            .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0), marker])])
            .expect("record");
        let person = store.create_person("A").expect("person");
        store
            .apply_face_corrections(&[
                Correction::Assign { face: 2, person },
                Correction::Reject { face: 3, person },
            ])
            .expect("corrections");
        // A reader on another connection, as the window's library thread.
        let reader = LibraryStore::open(&path).expect("second connection");
        assert_eq!(reader.face_stats(MODEL).map(|stats| stats.faces), Ok(2));

        assert_eq!(store.delete_all_face_data(), Ok(true));

        for table in [
            "faces",
            "persons",
            "face_rejections",
            "face_suggestions",
            "face_scans",
        ] {
            let rows: i64 = store
                .connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("count");
            assert_eq!(rows, 0, "{table}");
        }
        assert_eq!(store.people_enabled(), Ok(false));
        assert_eq!(store.face_set().map(|set| set.next_face_id()), Ok(4));
        assert!(store.item(id(1)).expect("read").is_some());
        drop(reader);
    }
    let bytes = std::fs::read(&path).expect("database file");
    for pattern in [pattern, replaced_pattern] {
        assert!(
            !bytes.windows(pattern.len()).any(|window| window == pattern),
            "an embedding is still in the file"
        );
    }
    assert!(!folder.path().join("library.db-wal").exists());
}

/// A correction queued behind "Delete all face data" stores nothing.
#[test]
fn no_correction_is_stored_once_people_is_off() {
    let mut store = library(1);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0)])])
        .expect("record");
    assert_eq!(store.delete_all_face_data(), Ok(true));

    assert_eq!(store.draw_face(id(1), rect(0)), Err(StoreError::PeopleOff));
    assert_eq!(store.name_faces("A", &[]), Err(StoreError::PeopleOff));
    assert_eq!(store.set_main_face(1, None), Err(StoreError::PeopleOff));
    assert_eq!(
        store.apply_face_corrections(&[Correction::Ignore { face: 1 }]),
        Err(StoreError::PeopleOff)
    );
    let stats = store.face_stats(MODEL).expect("stats");
    assert_eq!((stats.faces, stats.people), (0, 0));
}

#[test]
fn a_detection_matching_a_kept_box_is_described_by_that_box() {
    // The analysis of a drawn face takes the drawn box, so one box is
    // stored per face.
    let mut store = library(1);
    let drawn = rect(0);
    store.draw_face(id(1), drawn).expect("draw");
    let mut moved = odd_face(0);
    moved.bounds.x += 0.01;
    assert!(moved.bounds.iou(&drawn) >= MATCH_IOU);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![moved])])
        .expect("record");
    let set = store.face_set().expect("load");
    let face = set.face(1).expect("drawn face");
    assert_eq!(face.bounds, drawn);
    assert_eq!(face.analysis_by(MODEL).map(|face| face.bounds), Some(drawn));
}

/// Issue #58: boxes the user drew, and the other corrections, stay through
/// every machine pass, a model change and a restart, and their photo keeps
/// listing them: drawn before or after its scan, over a face it found or
/// where it never finds one, embedded or not.
#[test]
fn drawn_boxes_survive_every_scan_a_model_change_and_a_restart() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("library.db");
    let mut store = LibraryStore::open(&path).expect("store");
    store
        .insert_items(&[item(1, MediaKind::Photo), item(2, MediaKind::Photo)])
        .expect("insert");
    store.set_people_enabled(true).expect("enable");
    // Before the scan, where the detector never sees a face.
    let unseen = store.draw_face(id(1), rect(3)).expect("draw");
    store
        .record_face_scans(
            MODEL,
            &SFACE,
            &[(id(1), vec![odd_face(0)]), (id(2), vec![odd_face(1)])],
        )
        .expect("scan");
    // After it: over a face it found, and beside it.
    let over = store.draw_face(id(2), rect(1)).expect("draw");
    let missed = store.draw_face(id(2), rect(2)).expect("draw");
    let person = store.name_faces("A", &[over]).expect("name");
    let listed = |store: &LibraryStore, item: u64| {
        store
            .item_faces(id(item))
            .expect("faces")
            .into_iter()
            .map(|face| (face.face.face, face.face.bounds))
            .collect::<Vec<_>>()
    };
    let detected = listed(&store, 1)
        .into_iter()
        .find(|&(face, _)| face != unseen)
        .expect("the detected face")
        .0;
    store
        .apply_face_corrections(&[
            Correction::Reject {
                face: missed,
                person,
            },
            Correction::NotAFace { face: detected },
        ])
        .expect("corrections");
    let facts = store.face_set().expect("load").user_facts();
    let kept = |store: &LibraryStore, step: &str| {
        assert_eq!(
            store.face_set().map(|set| set.user_facts()).as_ref(),
            Ok(&facts),
            "{step}"
        );
        assert!(listed(store, 1).contains(&(unseen, rect(3))), "{step}");
        let photo = listed(store, 2);
        for drawn in [(over, rect(1)), (missed, rect(2))] {
            assert!(photo.contains(&drawn), "{step}: {drawn:?} in {photo:?}");
        }
    };
    kept(&store, "drawn");

    // Embedded from their boxes, as the worker answers.
    let embedded: Vec<(FaceId, Face)> = store
        .unembedded_faces(MODEL)
        .expect("list")
        .into_iter()
        .map(|face| {
            let mut seen = odd_face(5);
            seen.bounds = face.bounds;
            (face.face, seen)
        })
        .collect();
    assert_eq!(embedded.len(), 3);
    store
        .record_face_embeddings(MODEL, &SFACE, &embedded)
        .expect("embed");
    kept(&store, "embedded");
    // Scanned again: the detector finds only the face under `over`.
    store
        .record_face_scans(
            MODEL,
            &SFACE,
            &[(id(1), vec![]), (id(2), vec![odd_face(1)])],
        )
        .expect("rescan");
    kept(&store, "rescanned");
    store.recompute_faces(MODEL, &SFACE).expect("recompute");
    kept(&store, "recomputed");
    // A new model scans every photo again, then embeds every box again.
    assert_eq!(store.unscanned_photos("new").map(|p| p.len()), Ok(2));
    store
        .record_face_scans(
            "new",
            &SFACE,
            &[(id(1), vec![odd_face(0)]), (id(2), vec![])],
        )
        .expect("scan with the new model");
    kept(&store, "new model");
    assert_eq!(store.unembedded_faces("new").map(|f| f.len()), Ok(3));
    drop(store);

    let store = LibraryStore::open(&path).expect("reopen");
    kept(&store, "restarted");
}

#[test]
fn a_photo_that_crashed_the_worker_is_skipped_until_the_embedder_changes() {
    let mut store = library(2);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0)])])
        .expect("record");

    assert_eq!(store.record_failed_face_scan(id(1), "other"), Ok(true));
    assert_eq!(store.record_failed_face_scan(id(2), MODEL), Ok(true));

    let unscanned = |store: &LibraryStore, embedder| {
        store
            .unscanned_photos(embedder)
            .map(|photos| photos.iter().map(|photo| photo.id).collect::<Vec<_>>())
    };
    assert_eq!(unscanned(&store, "other"), Ok(vec![id(2)]));
    assert_eq!(unscanned(&store, MODEL), Ok(vec![id(1)]));
    let stats = store.face_stats("other").expect("stats");
    assert_eq!((stats.scanned_photos, stats.failed_photos), (0, 1));
    // The faces found before stay.
    assert_eq!(stats.faces, 1);
    // A later successful scan clears the failure.
    store
        .record_face_scans(MODEL, &SFACE, &[(id(2), vec![])])
        .expect("record");
    let stats = store.face_stats(MODEL).expect("stats");
    assert_eq!((stats.scanned_photos, stats.failed_photos), (1, 0));
    store.set_people_enabled(false).expect("off");
    assert_eq!(store.record_failed_face_scan(id(1), MODEL), Ok(false));
}

#[test]
fn drawn_boxes_are_embedded_once_their_photo_is_scanned() {
    let mut store = library(2);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(1), vec![odd_face(0)])])
        .expect("record");
    let drawn = store.draw_face(id(1), rect(2)).expect("draw");
    let waiting = store.draw_face(id(2), rect(2)).expect("draw");
    let person = store.create_person("A").expect("person");
    store
        .apply_face_corrections(&[Correction::Assign {
            face: drawn,
            person,
        }])
        .expect("name");
    let facts = store.face_set().expect("load").user_facts();

    let listed = store.unembedded_faces(MODEL).expect("list");

    assert_eq!(
        listed,
        [FaceToEmbed {
            face: drawn,
            item: id(1),
            path: RelativePath::new("1.jpg").expect("path"),
            bounds: rect(2),
        }]
    );
    // Photo 2's box waits for the photo's own scan.
    assert!(!listed.iter().any(|face| face.face == waiting));
    let mut seen = odd_face(2);
    seen.bounds = rect(2);
    assert_eq!(
        store.record_face_embeddings(MODEL, &SFACE, &[(drawn, seen.clone()), (999, seen)]),
        Ok(true)
    );
    assert_eq!(store.unembedded_faces(MODEL), Ok(Vec::new()));
    let set = store.face_set().expect("load");
    assert!(
        set.face(drawn)
            .and_then(|face| face.analysis_by(MODEL))
            .is_some()
    );
    assert_eq!(set.user_facts(), facts);
    store
        .record_face_scans(MODEL, &SFACE, &[(id(2), vec![])])
        .expect("record");
    assert_eq!(
        store
            .unembedded_faces(MODEL)
            .map(|faces| faces.iter().map(|face| face.face).collect::<Vec<_>>()),
        Ok(vec![waiting])
    );
}
