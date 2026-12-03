// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::geometry::Point;
use crate::quality::Quality;

const DIMS: usize = 32;

/// SplitMix64: a tiny deterministic generator, so a failure names its seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// Uniform in −1..1.
    fn signed(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }

    fn vector(&mut self) -> Vec<f32> {
        (0..DIMS).map(|_| self.signed()).collect()
    }
}

/// A sample of `identity`: about 0.87 similar to other samples of it, and
/// near 0 to other identities.
fn sample(identity: &[f32], random: &mut Random) -> Embedding {
    let norm = identity.iter().map(|v| v * v).sum::<f32>().sqrt();
    Embedding::normalized(
        identity
            .iter()
            .map(|v| v / norm + 0.12 * random.signed())
            .collect(),
    )
    .expect("non-zero")
}

/// Four non-overlapping face slots across a photo.
fn rect(slot: u64) -> Rect {
    Rect {
        x: 0.05 + 0.24 * slot as f32,
        y: 0.3,
        width: 0.15,
        height: 0.2,
    }
}

fn detection(bounds: Rect, embedding: Embedding) -> Face {
    Face {
        bounds,
        landmarks: [Point { x: 0.0, y: 0.0 }; 5],
        score: 0.95,
        quality: Quality {
            size: 200.0,
            sharpness: 300.0,
            frontality: 0.9,
        },
        embedding,
    }
}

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
        set.rescan(photo, detections);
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
    set.recompute(&Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, auto(7));
    assert_eq!(
        stored(&set, 4).assignment,
        None,
        "rejected: never auto-assigned"
    );
    set.recompute(&Thresholds::SFACE);
    assert_eq!(stored(&set, 3).assignment, auto(7));
    assert_eq!(stored(&set, 1).assignment, user(7));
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
    set.recompute(&Thresholds::SFACE);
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
    set.recompute(&Thresholds::SFACE);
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
    set.recompute(&Thresholds::SFACE);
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
    let suggestions = set.recompute(&Thresholds::SFACE);
    assert!(suggestions.is_empty(), "no people, nothing to suggest");
    let clustered: Vec<&StoredFace> = set.faces().filter(|face| face.cluster.is_some()).collect();
    assert_eq!(clustered.len(), 3);
    let photos: BTreeSet<PhotoId> = clustered.iter().map(|face| face.photo).collect();
    assert_eq!(photos.len(), 3);
    let id = clustered[0].cluster;

    // A fourth photo joins the group, which keeps its id.
    set.rescan(4, vec![detection(rect(0), carol.clone())]);
    set.recompute(&Thresholds::SFACE);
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
    assert!(set.recompute(&Thresholds::SFACE).is_empty());

    // Someone named from a looser picture (similarity 0.45): below the
    // automatic threshold, above the suggestion one.
    set.rescan(5, vec![detection(rect(0), unit(&[0.0, 0.0, 2.0, 1.0]))]);
    assign(&mut set, 5, 3);
    let suggestions = set.recompute(&Thresholds::SFACE);
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].person, 3);
    assert_eq!(stored(&set, 1).assignment, None);

    // No suggestion once one of the faces was said not to be that person.
    set.apply(Correction::Reject { face: 2, person: 3 })
        .expect("face exists");
    assert!(set.recompute(&Thresholds::SFACE).is_empty());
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
        vec![
            detection(rect(0), alice.clone()),
            detection(rect(1), alice.clone()),
        ],
    );
    assert_eq!(set.faces().count(), 2, "no new face at the suppressed spot");
    assert_eq!(set.face(1).expect("kept").status, Status::NotAFace);
    // Nothing detected: the user's fact stays, the plain face goes.
    set.rescan(1, Vec::new());
    let left: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    assert_eq!(left, vec![1]);
    assert_eq!(set.face(1).expect("kept").analysis, None);
}

/// Every user fact, keyed by face.
#[derive(Debug, PartialEq)]
struct UserFacts {
    faces: BTreeMap<FaceId, (Origin, Status, Option<PersonId>, Option<Rect>)>,
    rejections: BTreeSet<(FaceId, PersonId)>,
}

fn user_facts(set: &FaceSet) -> UserFacts {
    UserFacts {
        faces: set
            .faces()
            .filter(|face| set.has_user_facts(face))
            .map(|face| {
                let drawn = (face.origin == Origin::User).then_some(face.bounds);
                (
                    face.id,
                    (face.origin, face.status, face.user_person(), drawn),
                )
            })
            .collect(),
        rejections: set.rejections().clone(),
    }
}

/// What the machine must never do, whatever the user said.
fn check_invariants(set: &FaceSet, seed: u64) {
    let mut people_in_photo: BTreeMap<(PhotoId, PersonId), Vec<AssignedBy>> = BTreeMap::new();
    let mut cluster_photos: BTreeMap<ClusterId, Vec<PhotoId>> = BTreeMap::new();
    for face in set.faces() {
        if let Some(assignment) = face.assignment {
            assert_eq!(face.status, Status::Face, "seed {seed}: assigned non-face");
            assert!(
                !set.rejections().contains(&(face.id, assignment.person)),
                "seed {seed}: face {} assigned to a person it was rejected for",
                face.id
            );
            people_in_photo
                .entry((face.photo, assignment.person))
                .or_default()
                .push(assignment.by);
        }
        if let Some(cluster) = face.cluster {
            assert!(
                face.assignment.is_none() && face.is_clusterable(),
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

/// Which identity sits in which slot of which photo.
struct Scene {
    photos: Vec<(PhotoId, Vec<(u64, usize)>)>,
}

impl Scene {
    fn new(random: &mut Random, identities: usize) -> Scene {
        let photos = (1..=30)
            .map(|photo| {
                let count = 1 + random.below(4) as usize;
                let mut slots: Vec<(u64, usize)> = Vec::new();
                while slots.len() < count {
                    let identity = random.below(identities as u64) as usize;
                    if slots.iter().all(|&(_, other)| other != identity) {
                        slots.push((slots.len() as u64, identity));
                    }
                }
                (photo, slots)
            })
            .collect();
        Scene { photos }
    }

    /// Runs a model, given by its identity vectors, over every photo.
    /// Boxes move a little; with `misses`, about one face in ten is missed
    /// and some photos get a spurious detection.
    fn scan(&self, set: &mut FaceSet, model: &[Vec<f32>], random: &mut Random, misses: bool) {
        for (photo, slots) in &self.photos {
            let mut detections = Vec::new();
            for &(slot, identity) in slots {
                if misses && random.below(10) == 0 {
                    continue;
                }
                let mut bounds = rect(slot);
                bounds.x += 0.01 * random.signed();
                bounds.y += 0.01 * random.signed();
                detections.push(detection(bounds, sample(&model[identity], random)));
            }
            // In a free slot: a detector never returns overlapping boxes.
            if misses && slots.len() < 4 && random.below(5) == 0 {
                let noise = Embedding::normalized(random.vector()).expect("non-zero");
                detections.push(detection(rect(3), noise));
            }
            set.rescan(*photo, detections);
        }
    }
}

fn random_correction(set: &mut FaceSet, random: &mut Random) {
    let ids: Vec<FaceId> = set.faces().map(|face| face.id).collect();
    let face = ids[random.below(ids.len() as u64) as usize];
    let person = 1 + random.below(5);
    let correction = match random.below(10) {
        0..=2 => Correction::Assign { face, person },
        3 | 4 => Correction::Reject { face, person },
        5 => Correction::NotAFace { face },
        6 => Correction::Ignore { face },
        7 => Correction::Restore { face },
        8 => Correction::Merge {
            from: person,
            into: 1 + random.below(5),
        },
        _ if random.below(2) == 0 => Correction::DeletePerson { person },
        _ => {
            set.draw(1 + random.below(30), rect(3));
            return;
        }
    };
    set.apply(correction).expect("listed face");
}

/// Issue #37: corrections survive a full re-run and a model swap.
#[test]
fn corrections_survive_reruns_and_model_swaps() {
    for seed in 0..64 {
        let mut random = Random(seed);
        let identities = 6;
        let old_model: Vec<Vec<f32>> = (0..identities).map(|_| random.vector()).collect();
        let new_model: Vec<Vec<f32>> = (0..identities).map(|_| random.vector()).collect();
        let scene = Scene::new(&mut random, identities);
        let mut set = FaceSet::new();
        scene.scan(&mut set, &old_model, &mut random, false);
        set.recompute(&Thresholds::SFACE);

        for _ in 0..40 {
            random_correction(&mut set, &mut random);
            if random.below(4) == 0 {
                set.recompute(&Thresholds::SFACE);
                check_invariants(&set, seed);
            }
        }
        set.recompute(&Thresholds::SFACE);
        check_invariants(&set, seed);
        let facts = user_facts(&set);
        let suppressed: Vec<(PhotoId, Rect)> = set
            .faces()
            .filter(|face| face.status == Status::NotAFace)
            .map(|face| (face.photo, face.bounds))
            .collect();

        set.recompute(&Thresholds::SFACE);
        assert_eq!(user_facts(&set), facts, "seed {seed}: re-run");

        scene.scan(&mut set, &old_model, &mut random, false);
        set.recompute(&Thresholds::SFACE);
        assert_eq!(user_facts(&set), facts, "seed {seed}: rescan");
        check_invariants(&set, seed);

        scene.scan(&mut set, &new_model, &mut random, true);
        set.recompute(&Thresholds::SFACE);
        assert_eq!(user_facts(&set), facts, "seed {seed}: model swap");
        check_invariants(&set, seed);

        for (photo, bounds) in suppressed {
            let redetected = set.faces().filter(|face| {
                face.photo == photo
                    && face.origin == Origin::Detector
                    && face.status == Status::Face
                    && face.bounds.iou(&bounds) >= MATCH_IOU
            });
            assert_eq!(
                redetected.count(),
                0,
                "seed {seed}: a suppressed face came back"
            );
        }
        // No embedding of the old model is left to mix with the new ones.
        let old_centres: Vec<Embedding> = old_model
            .iter()
            .map(|centre| Embedding::normalized(centre.clone()).expect("non-zero"))
            .collect();
        for face in set.faces() {
            if let Some(analysis) = &face.analysis {
                let closest = old_centres
                    .iter()
                    .map(|centre| analysis.embedding.similarity(centre))
                    .fold(f32::MIN, f32::max);
                assert!(
                    closest < 0.8,
                    "seed {seed}: face {} kept an old embedding",
                    face.id
                );
            }
        }
    }
}
