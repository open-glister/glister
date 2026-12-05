// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use super::*;
use crate::synthetic::{
    DIMS, Detector, Model, Random, Scene, UserAction, detection, random_action, rect,
};
/// The embedder of most tests.
const MODEL: &str = "model";

/// Scans (photo, slot, embedding) faces; ids follow photo then slot order.
fn library(faces: &[(PhotoId, u64, &Embedding)]) -> FaceSet {
    let mut by_photo: BTreeMap<PhotoId, Vec<Face>> = BTreeMap::new();
    for &(photo, slot, embedding) in faces {
        by_photo
            .entry(photo)
            .or_default()
            .push(detection(rect(slot), embedding.clone()));
    }
    let mut set = FaceSet::new();
    for (photo, detections) in by_photo {
        set.rescan(photo, MODEL, detections);
    }
    set
}

fn unit(values: &[f32]) -> Embedding {
    let mut vector = vec![0.0; DIMS];
    vector[..values.len()].copy_from_slice(values);
    Embedding::normalized(vector).expect("non-zero")
}

fn assign(set: &mut FaceSet, face: FaceId, person: PersonId) {
    set.apply(Correction::Assign { face, person })
        .expect("face exists");
}

fn stored(set: &FaceSet, face: FaceId) -> &StoredFace {
    set.face(face).expect("face exists")
}

fn auto(person: PersonId) -> Option<Assignment> {
    Some(Assignment {
        person,
        by: AssignedBy::Machine,
    })
}

fn user(person: PersonId) -> Option<Assignment> {
    Some(Assignment {
        person,
        by: AssignedBy::User,
    })
}

#[test]
fn similar_faces_follow_confirmed_ones_and_rejections_stick() {
    let alice = unit(&[1.0]);
    let near = unit(&[1.0, 0.3]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice), (3, 0, &near), (4, 0, &near)]);
    assign(&mut set, 1, 7);
    assign(&mut set, 2, 7);
    set.apply(Correction::Reject { face: 4, person: 7 })
        .expect("face exists");
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, auto(7));
    assert_eq!(
        stored(&set, 4).assignment,
        None,
        "rejected: never auto-assigned"
    );
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, auto(7));
    assert_eq!(stored(&set, 1).assignment, user(7));
}

#[test]
fn a_side_on_face_follows_its_person_but_joins_no_group() {
    let alice = unit(&[1.0]);
    let near = unit(&[1.0, 0.3]);
    let bob = unit(&[0.0, 1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice)]);
    // Ids 3 to 5 look like Alice, 6 to 8 like nobody named.
    for (photo, embedding) in [
        (3, &near),
        (4, &near),
        (5, &near),
        (6, &bob),
        (7, &bob),
        (8, &bob),
    ] {
        let mut face = detection(rect(0), embedding.clone());
        face.quality.frontality = 0.1;
        set.rescan(photo, MODEL, vec![face]);
    }
    assign(&mut set, 1, 7);
    assign(&mut set, 2, 7);
    set.recompute(MODEL, &Thresholds::SFACE);
    for face in 3..=5 {
        assert!(!stored(&set, face).is_clusterable(MODEL));
        assert_eq!(stored(&set, face).assignment, auto(7));
    }
    for face in 6..=8 {
        assert_eq!(stored(&set, face).assignment, None);
        assert_eq!(
            stored(&set, face).cluster,
            None,
            "side-on faces form no group"
        );
    }
}

#[test]
fn one_wrong_exemplar_does_not_capture_faces() {
    let alice = unit(&[1.0]);
    let bob = unit(&[0.0, 1.0]);
    // Three exemplars of Alice, plus Bob's face wrongly named Alice.
    let mut set = library(&[
        (1, 0, &alice),
        (2, 0, &alice),
        (3, 0, &alice),
        (4, 0, &bob),
        (5, 0, &bob),
    ]);
    for face in 1..=4 {
        assign(&mut set, face, 7);
    }
    set.recompute(MODEL, &Thresholds::SFACE);
    // Bob's other face matches one exemplar exactly: top-3 mean 1/3.
    assert_eq!(stored(&set, 5).assignment, None);
}

#[test]
fn a_person_appears_once_per_photo() {
    let alice = unit(&[1.0]);
    let close = unit(&[1.0, 0.1]);
    let closer = unit(&[1.0, 0.05]);
    // Ids: 1 (photo 1); 2, 3 (photo 8); 4, 5 (photo 9).
    let mut set = library(&[
        (1, 0, &alice),
        (8, 0, &alice),
        (8, 1, &close),
        (9, 0, &close),
        (9, 1, &closer),
    ]);
    assign(&mut set, 1, 7);
    assign(&mut set, 2, 7);
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(
        stored(&set, 3).assignment,
        None,
        "Alice is already in photo 8"
    );
    assert_eq!(
        stored(&set, 4).assignment,
        None,
        "the closer face in photo 9 wins"
    );
    assert_eq!(stored(&set, 5).assignment, auto(7));
}

#[test]
fn ambiguous_faces_stay_unassigned() {
    let alice = unit(&[1.0, 0.0]);
    let bob = unit(&[0.9, 0.44]);
    let between = unit(&[1.0, 0.2]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &bob), (3, 0, &between)]);
    assign(&mut set, 1, 7);
    assign(&mut set, 2, 8);
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(
        stored(&set, 3).assignment,
        None,
        "within the margin of two people"
    );
}

#[test]
fn clusters_never_join_two_faces_of_one_photo_and_keep_their_ids() {
    let carol = unit(&[0.0, 0.0, 1.0]);
    // Photo 1 shows Carol twice (a mirror, say): a cannot-link anyway.
    let mut set = library(&[
        (1, 0, &carol),
        (1, 1, &carol),
        (2, 0, &carol),
        (3, 0, &carol),
    ]);
    let suggestions = set.recompute(MODEL, &Thresholds::SFACE);
    assert!(suggestions.is_empty(), "no people, nothing to suggest");
    let clustered: Vec<&StoredFace> = set.faces().filter(|face| face.cluster.is_some()).collect();
    assert_eq!(clustered.len(), 3);
    let photos: BTreeSet<PhotoId> = clustered.iter().map(|face| face.photo).collect();
    assert_eq!(photos.len(), 3);
    let id = clustered[0].cluster;

    // A fourth photo joins the group, which keeps its id.
    set.rescan(4, MODEL, vec![detection(rect(0), carol.clone())]);
    set.recompute(MODEL, &Thresholds::SFACE);
    let ids: BTreeSet<Option<ClusterId>> = set
        .faces()
        .filter(|face| face.cluster.is_some())
        .map(|face| face.cluster)
        .collect();
    assert_eq!(ids, BTreeSet::from([id]));
    assert_eq!(set.faces().filter(|face| face.cluster.is_some()).count(), 4);
}

#[test]
fn clusters_are_offered_to_the_person_they_resemble() {
    let dave = unit(&[0.0, 0.0, 0.0, 1.0]);
    let mut set = library(&[(1, 0, &dave), (2, 0, &dave), (3, 0, &dave)]);
    // A user-drawn box has no analysis yet: it takes no part.
    set.draw(9, rect(0));
    assert!(set.recompute(MODEL, &Thresholds::SFACE).is_empty());

    // Someone named from a looser picture (similarity 0.45): below the
    // automatic threshold, above the suggestion one.
    set.rescan(
        5,
        MODEL,
        vec![detection(rect(0), unit(&[0.0, 0.0, 2.0, 1.0]))],
    );
    assign(&mut set, 5, 3);
    let suggestions = set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].person, 3);
    assert_eq!(stored(&set, 1).assignment, None);

    // No suggestion once one of the faces was said not to be that person.
    set.apply(Correction::Reject { face: 2, person: 3 })
        .expect("face exists");
    assert!(set.recompute(MODEL, &Thresholds::SFACE).is_empty());
}

#[test]
fn moving_merging_and_deleting_people() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice), (3, 0, &alice)]);
    assign(&mut set, 1, 7);
    // Moving face 1 from 7 to 8 also says it is not 7.
    assign(&mut set, 1, 8);
    assert!(set.rejections().contains(&(1, 7)));
    set.apply(Correction::Reject { face: 2, person: 8 })
        .expect("face exists");
    assign(&mut set, 3, 7);

    // Merging 7 into 8 moves face 3; "not 7" on face 1 would become
    // "not 8", contradicting the user's assignment, so it is dropped.
    set.apply(Correction::Merge { from: 7, into: 8 })
        .expect("no face involved");
    assert_eq!(stored(&set, 3).assignment, user(8));
    assert_eq!(stored(&set, 1).assignment, user(8));
    assert_eq!(set.rejections(), &BTreeSet::from([(2, 8)]));

    set.apply(Correction::DeletePerson { person: 8 })
        .expect("no face involved");
    assert!(set.faces().all(|face| face.assignment.is_none()));
    assert!(set.rejections().is_empty());
    assert_eq!(
        set.apply(Correction::Ignore { face: 99 }),
        Err(UnknownFace(99))
    );
}

#[test]
fn not_a_face_suppresses_redetection_and_survives_a_missed_one() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (1, 1, &alice)]);
    set.apply(Correction::NotAFace { face: 1 })
        .expect("face exists");
    set.rescan(
        1,
        MODEL,
        vec![
            detection(rect(0), alice.clone()),
            detection(rect(1), alice.clone()),
        ],
    );
    assert_eq!(set.faces().count(), 2, "no new face at the suppressed spot");
    assert_eq!(set.face(1).expect("kept").status, Status::NotAFace);
    // Nothing detected: the user's fact stays, the plain face goes.
    set.rescan(1, MODEL, Vec::new());
    let left: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    assert_eq!(left, vec![1]);
}

#[test]
fn an_inactive_named_face_keeps_its_name_but_neither_shows_nor_counts_it() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice), (3, 0, &alice)]);
    assign(&mut set, 1, 7);
    assign(&mut set, 2, 7);
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, auto(7));

    for inactive in [
        Correction::Ignore { face: 1 },
        Correction::NotAFace { face: 1 },
    ] {
        set.apply(inactive).expect("face");
        set.recompute(MODEL, &Thresholds::SFACE);
        assert_eq!(stored(&set, 1).assignment, user(7), "the name is kept");
        assert_eq!(stored(&set, 1).person(), None, "but not shown");
        assert_eq!(stored(&set, 1).cluster, None);
    }
    // Face 2 alone still names photo 3's face; with it inactive too, the
    // inactive faces are no exemplars.
    assert_eq!(stored(&set, 3).assignment, auto(7));
    set.apply(Correction::Ignore { face: 2 }).expect("face");
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, None);

    set.apply(Correction::Restore { face: 1 }).expect("face");
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 1).person(), Some(7), "restored with its name");
    assert_eq!(stored(&set, 3).assignment, auto(7));
}

#[test]
fn a_rescan_reads_only_its_photos_faces() {
    // Faces of other photos, overlapping the same boxes, stay untouched.
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice)]);
    let before = stored(&set, 2).clone();
    set.rescan(1, MODEL, Vec::new());
    assert!(set.face(1).is_none());
    assert_eq!(set.face(2), Some(&before));
    set.rescan(1, MODEL, vec![detection(rect(0), alice.clone())]);
    assert_eq!(set.faces().filter(|face| face.photo == 1).count(), 1);
    assert_eq!(set.by_photo.get(&2).map(BTreeSet::len), Some(1));
    assert_eq!(set.by_photo.get(&1).map(BTreeSet::len), Some(1));
}

#[test]
fn a_duplicate_removed_hands_its_named_faces_to_the_copy_kept() {
    let alice = unit(&[1.0]);
    let bob = unit(&[0.0, 1.0]);
    let carol = unit(&[0.0, 0.0, 1.0]);
    let turn = |rect: Rect| rect.turned_clockwise();
    // Photo 1, the copy removed; photo 2, kept, shows its picture turned a
    // quarter turn clockwise. Faces 1 to 3 in photo 1, 4 and 5 in photo 2.
    let mut set = FaceSet::new();
    let mut alice_in_copy = detection(rect(0), alice.clone());
    alice_in_copy.landmarks[0] = Point { x: 0.1, y: 0.4 };
    set.rescan(
        1,
        MODEL,
        vec![
            alice_in_copy,
            detection(rect(1), bob.clone()),
            detection(rect(2), carol.clone()),
        ],
    );
    let kept_detections = vec![
        detection(turn(rect(0)), alice.clone()),
        detection(turn(rect(1)), bob.clone()),
    ];
    set.rescan(2, MODEL, kept_detections.clone());
    // Alice named in the copy only; Bob in both, otherwise; Carol in neither.
    assign(&mut set, 1, 7);
    set.apply(Correction::Reject { face: 1, person: 8 })
        .expect("face");
    assign(&mut set, 2, 8);
    assign(&mut set, 5, 9);

    assert_eq!(set.adopt_user_faces(1, 2, 1), vec![1]);
    let moved = stored(&set, 1);
    assert_eq!((moved.photo, moved.assignment), (2, user(7)));
    assert!(moved.bounds.iou(&turn(rect(0))) > 0.999);
    let analysis = &moved.analysis.as_ref().expect("analysed").face;
    assert!(analysis.bounds.iou(&turn(rect(0))) > 0.999);
    let eye = analysis.landmarks[0];
    assert!((eye.x - 0.6).abs() < 1e-6 && (eye.y - 0.1).abs() < 1e-6);
    assert!(set.rejections().contains(&(1, 8)));
    assert!(
        set.face(4).is_none(),
        "the kept photo's plain face of Alice goes"
    );
    assert_eq!(stored(&set, 5).assignment, user(9), "the kept name stays");
    assert_eq!(
        stored(&set, 2).photo,
        1,
        "and the copy's stays with the copy"
    );
    assert_eq!(
        stored(&set, 3).photo,
        1,
        "machine state stays with the copy"
    );

    // A later scan of the kept photo matches the face moved: no new face.
    set.rescan(2, MODEL, kept_detections);
    let kept: Vec<FaceId> = set
        .faces()
        .filter(|face| face.photo == 2)
        .map(|face| face.id)
        .collect();
    assert_eq!(kept, vec![1, 5]);
    assert_eq!(stored(&set, 1).assignment, user(7));
}

/// A square box of `side` centred on (0.5, 0.5).
fn square(side: f32) -> Rect {
    Rect {
        x: 0.5 - side / 2.0,
        y: 0.5 - side / 2.0,
        width: side,
        height: side,
    }
}

#[test]
fn not_a_face_suppresses_smaller_and_larger_redetections() {
    let noise = unit(&[0.0, 1.0]);
    let mut set = FaceSet::new();
    set.rescan(1, MODEL, vec![detection(square(0.100), noise.clone())]);
    set.apply(Correction::NotAFace { face: 1 })
        .expect("face exists");
    // IoU 0.46 with the dismissed box: no match, still the same object.
    set.rescan(1, MODEL, vec![detection(square(0.068), noise.clone())]);
    let ids: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    assert_eq!(ids, vec![1], "the shrunken re-detection is suppressed");
    assert_eq!(
        stored(&set, 1).bounds,
        square(0.100),
        "the dismissed box stays"
    );

    // A plain face left over from before (an older version, say) matches
    // the next re-detection better than the dismissed box: the dismissed
    // box still wins, and the plain face goes.
    set.insert(StoredFace {
        id: 2,
        photo: 1,
        bounds: square(0.068),
        origin: Origin::Detector,
        status: Status::Face,
        assignment: None,
        cluster: None,
        analysis: None,
    });
    set.rescan(1, MODEL, vec![detection(square(0.078), noise.clone())]);
    let ids: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    assert_eq!(ids, vec![1]);
    // Larger re-detections too.
    set.rescan(1, MODEL, vec![detection(square(0.150), noise.clone())]);
    assert_eq!(set.faces().count(), 1);

    // A face the user named wins over the dismissed box: two user facts.
    let named = set.draw(1, square(0.078));
    assign(&mut set, named, 7);
    set.rescan(1, MODEL, vec![detection(square(0.078), noise)]);
    assert!(stored(&set, named).analysis_by(MODEL).is_some());
    assert_eq!(set.faces().count(), 2);
}

#[test]
fn face_ids_are_never_reused() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (1, 1, &alice)]);
    // A rescan drops face 2, the highest id.
    set.rescan(1, MODEL, vec![detection(rect(0), alice.clone())]);
    assert!(set.face(2).is_none());
    set.rescan(2, MODEL, vec![detection(rect(0), alice.clone())]);
    assert!(set.face(2).is_none(), "a deleted id stays deleted");
    assert!(set.face(3).is_some());
    // A correction aimed at the deleted face fails instead of moving.
    assert_eq!(
        set.apply(Correction::Assign { face: 2, person: 7 }),
        Err(UnknownFace(2))
    );
    // The high-water mark survives a reload after the highest face went.
    set.rescan(2, MODEL, Vec::new());
    let mut reloaded = FaceSet::with_next_face_id(set.next_face_id());
    for face in set.faces() {
        reloaded.insert(face.clone());
    }
    assert_eq!(reloaded.draw(3, rect(0)), 4);
    assert_eq!(FaceSet::with_next_face_id(9).draw(1, rect(0)), 9);
}

#[test]
fn a_missed_confirmed_face_stays_an_exemplar() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice)]);
    assign(&mut set, 1, 7);
    // The same model misses Alice's only named face.
    set.rescan(1, MODEL, Vec::new());
    assert!(stored(&set, 1).analysis_by(MODEL).is_some());
    assert_eq!(set.unembedded(MODEL).count(), 0);
    set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 2).assignment, auto(7));
}

#[test]
fn embeddings_of_different_models_are_never_compared() {
    let alice = unit(&[1.0]);
    let mut set = library(&[(1, 0, &alice), (2, 0, &alice), (3, 0, &alice)]);
    assign(&mut set, 1, 7);
    // A partial swap: photos 2 and 3 are on the new model, whose vectors
    // happen to equal the old one's. Alice's only exemplar is still old.
    set.rescan(2, "new", vec![detection(rect(0), alice.clone())]);
    set.rescan(3, "new", vec![detection(rect(0), alice.clone())]);
    assert!(set.recompute("new", &Thresholds::SFACE).is_empty());
    assert_eq!(stored(&set, 2).assignment, None);
    assert_eq!(stored(&set, 2).cluster, None);
    // The new model misses the named face: it is listed for re-embedding
    // from its box, then takes part again.
    set.rescan(1, "new", Vec::new());
    let unembedded: Vec<FaceId> = set.unembedded("new").map(|face| face.id).collect();
    assert_eq!(unembedded, vec![1]);
    set.embed(
        1,
        Analysis {
            embedder: "new".into(),
            face: detection(rect(0), alice.clone()),
        },
    )
    .expect("face exists");
    assert_eq!(set.unembedded("new").count(), 0);
    set.recompute("new", &Thresholds::SFACE);
    assert_eq!(stored(&set, 2).assignment, auto(7));
}

#[test]
fn a_cluster_is_not_offered_to_someone_already_in_one_of_its_photos() {
    let dave = unit(&[0.0, 0.0, 0.0, 1.0]);
    // Similarity 0.45 to Dave: a suggestion, not an automatic match.
    let looser = unit(&[0.0, 0.0, 2.0, 1.0]);
    // Ids 1 to 4: an unnamed Dave cluster, and 3 named from a fourth photo.
    let mut set = library(&[(1, 0, &dave), (2, 0, &dave), (3, 0, &dave), (5, 0, &looser)]);
    assign(&mut set, 4, 3);
    let suggestions = set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].person, 3);

    // Ids 1 to 4: the same, but 3 is named beside Dave in photo 2.
    let mut set = library(&[(1, 0, &dave), (2, 0, &dave), (2, 1, &looser), (3, 0, &dave)]);
    assign(&mut set, 3, 3);
    let suggestions = set.recompute(MODEL, &Thresholds::SFACE);
    assert_eq!(stored(&set, 2).cluster, stored(&set, 1).cluster);
    assert!(suggestions.is_empty(), "{suggestions:?}");
}

/// What the machine must never do, whatever the user said.
fn check_invariants(set: &FaceSet, embedder: &str, seed: u64) {
    let mut people_in_photo: BTreeMap<(PhotoId, PersonId), Vec<AssignedBy>> = BTreeMap::new();
    let mut cluster_photos: BTreeMap<ClusterId, Vec<PhotoId>> = BTreeMap::new();
    for face in set.faces() {
        if let Some(assignment) = face.assignment {
            assert!(
                face.status == Status::Face || assignment.by == AssignedBy::User,
                "seed {seed}: machine assigned a non-face"
            );
            assert!(
                !set.rejections().contains(&(face.id, assignment.person)),
                "seed {seed}: face {} assigned to a person it was rejected for",
                face.id
            );
            if face.status == Status::Face {
                people_in_photo
                    .entry((face.photo, assignment.person))
                    .or_default()
                    .push(assignment.by);
            }
        }
        if let Some(cluster) = face.cluster {
            assert!(
                face.assignment.is_none() && face.is_clusterable(embedder),
                "seed {seed}: face {} clustered",
                face.id
            );
            cluster_photos.entry(cluster).or_default().push(face.photo);
        }
    }
    for ((photo, person), by) in people_in_photo {
        assert!(
            !by.contains(&AssignedBy::Machine) || by.len() == 1,
            "seed {seed}: machine put person {person} twice in photo {photo}"
        );
    }
    for (cluster, photos) in cluster_photos {
        let distinct: BTreeSet<_> = photos.iter().collect();
        assert_eq!(
            distinct.len(),
            photos.len(),
            "seed {seed}: cluster {cluster} repeats a photo"
        );
        assert!(
            photos.len() >= 3,
            "seed {seed}: cluster {cluster} too small"
        );
    }
}

/// Runs `model` over the photos in `photos`, one rescan each.
fn scan(
    set: &mut FaceSet,
    scene: &Scene,
    model: &Model,
    detector: Detector,
    photos: RangeInclusive<PhotoId>,
    random: &mut Random,
) {
    for (photo, detections) in scene.scan(model, detector, photos, random) {
        set.rescan(photo, model.name, detections);
    }
}

fn random_correction(set: &mut FaceSet, random: &mut Random) {
    let faces: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    match random_action(&faces, &[1, 2, 3, 4, 5], random) {
        UserAction::Correct(correction) => set.apply(correction).expect("listed face"),
        UserAction::Draw { photo, bounds } => {
            set.draw(photo, bounds);
        }
    }
}

/// Ids seen so far: one that disappeared must never come back.
#[derive(Default)]
struct IdLedger {
    seen: BTreeSet<FaceId>,
    alive: BTreeSet<FaceId>,
}

impl IdLedger {
    fn check(&mut self, set: &FaceSet, seed: u64) {
        let alive: BTreeSet<FaceId> = set.faces().map(|face| face.id).collect();
        for id in &alive {
            assert!(
                self.alive.contains(id) || !self.seen.contains(id),
                "seed {seed}: face id {id} reused"
            );
        }
        self.seen.extend(&alive);
        self.alive = alive;
    }
}

/// A recompute whose results are checked, and shown not to depend on any
/// embedding of another model.
fn recompute(set: &mut FaceSet, embedder: &str, seed: u64) {
    let mut scrambled = set.clone();
    for face in scrambled.faces.values_mut() {
        if let Some(analysis) = &mut face.analysis
            && analysis.embedder != embedder
        {
            analysis.face.embedding = unit(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        }
    }
    let suggestions = set.recompute(embedder, &Thresholds::SFACE);
    assert_eq!(
        scrambled.recompute(embedder, &Thresholds::SFACE),
        suggestions,
        "seed {seed}: another model's embeddings took part"
    );
    let decisions = |set: &FaceSet| -> Vec<(Option<Assignment>, Option<ClusterId>)> {
        set.faces()
            .map(|face| (face.assignment, face.cluster))
            .collect()
    };
    assert_eq!(
        decisions(&scrambled),
        decisions(set),
        "seed {seed}: another model's embeddings took part"
    );
    check_invariants(set, embedder, seed);

    let confirmed = set.confirmed_people();
    for suggestion in suggestions {
        for face in set
            .faces()
            .filter(|face| face.cluster == Some(suggestion.cluster))
        {
            assert!(
                !set.rejections().contains(&(face.id, suggestion.person)),
                "seed {seed}: cluster offered to a person one of its faces rejected"
            );
            assert!(
                !confirmed
                    .get(&face.photo)
                    .is_some_and(|people| people.contains(&suggestion.person)),
                "seed {seed}: cluster offered to a person already named in one of its photos"
            );
        }
    }
}

/// Named faces with an analysis by `embedder`.
fn named_and_embedded(set: &FaceSet, embedder: &str) -> BTreeSet<FaceId> {
    set.faces()
        .filter(|face| face.user_person().is_some() && face.analysis_by(embedder).is_some())
        .map(|face| face.id)
        .collect()
}

/// Issue #37: corrections survive a full re-run and a model swap.
#[test]
fn corrections_survive_reruns_and_model_swaps() {
    for seed in 0..64 {
        let mut random = Random(seed);
        let identities = 6;
        let old = Model::new("old", identities, &mut random);
        let new = Model::new("new", identities, &mut random);
        let scene = Scene::new(&mut random, identities);
        let mut set = FaceSet::new();
        let mut ids = IdLedger::default();
        scan(
            &mut set,
            &scene,
            &old,
            Detector::Steady,
            1..=30,
            &mut random,
        );
        recompute(&mut set, old.name, seed);
        ids.check(&set, seed);

        for _ in 0..40 {
            random_correction(&mut set, &mut random);
            ids.check(&set, seed);
            if random.below(4) == 0 {
                recompute(&mut set, old.name, seed);
            }
        }
        recompute(&mut set, old.name, seed);
        let facts = set.user_facts();
        let suppressed: Vec<(PhotoId, Rect)> = set
            .faces()
            .filter(|face| face.status == Status::NotAFace)
            .map(|face| (face.photo, face.bounds))
            .collect();

        recompute(&mut set, old.name, seed);
        assert_eq!(set.user_facts(), facts, "seed {seed}: re-run");

        // The same model, missing faces: named faces keep their embedding.
        let named = named_and_embedded(&set, old.name);
        scan(
            &mut set,
            &scene,
            &old,
            Detector::Missing,
            1..=30,
            &mut random,
        );
        ids.check(&set, seed);
        recompute(&mut set, old.name, seed);
        assert_eq!(set.user_facts(), facts, "seed {seed}: rescan");
        // A drawn box may gain one from a spurious detection.
        assert!(
            named_and_embedded(&set, old.name).is_superset(&named),
            "seed {seed}: a named face lost its embedding"
        );

        // A swap halfway through, then complete, then with shrunken boxes.
        scan(
            &mut set,
            &scene,
            &new,
            Detector::Missing,
            1..=15,
            &mut random,
        );
        ids.check(&set, seed);
        recompute(&mut set, new.name, seed);
        assert_eq!(set.user_facts(), facts, "seed {seed}: partial model swap");
        scan(
            &mut set,
            &scene,
            &new,
            Detector::Missing,
            16..=30,
            &mut random,
        );
        ids.check(&set, seed);
        recompute(&mut set, new.name, seed);
        assert_eq!(set.user_facts(), facts, "seed {seed}: model swap");
        scan(
            &mut set,
            &scene,
            &new,
            Detector::Shrinking,
            1..=30,
            &mut random,
        );
        ids.check(&set, seed);
        recompute(&mut set, new.name, seed);
        assert_eq!(set.user_facts(), facts, "seed {seed}: shrunken boxes");

        for (photo, bounds) in suppressed {
            let redetected = set.faces().filter(|face| {
                face.photo == photo
                    && face.status == Status::Face
                    && !set.has_user_facts(face)
                    && face.bounds.overlap_of_smaller(&bounds) >= SUPPRESS_OVERLAP
            });
            assert_eq!(
                redetected.count(),
                0,
                "seed {seed}: a suppressed face came back"
            );
        }
        // Old embeddings are left only where the user vouched for a face
        // the new model missed, and those faces are listed for re-embedding.
        let unembedded: BTreeSet<FaceId> = set.unembedded(new.name).map(|face| face.id).collect();
        for face in set.faces() {
            if face.status == Status::Face && face.analysis_by(new.name).is_none() {
                assert!(
                    unembedded.contains(&face.id),
                    "seed {seed}: face {} silently left behind",
                    face.id
                );
            }
        }
    }
}
