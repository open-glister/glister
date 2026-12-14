// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Faces, people and corrections: the pure logic behind the People view.
//!
//! The core invariant (design study §4.2) separates two kinds of state:
//!
//! - **User facts**: people (created only by the user), user assignments,
//!   "not this person" rejections, "not a face" and "ignored" statuses, and
//!   user-drawn boxes. Only [`FaceSet::apply`] and [`FaceSet::draw`] write
//!   them.
//! - **Machine state**: detector boxes, landmarks, scores and embeddings
//!   ([`FaceSet::rescan`]), automatic assignments and unnamed clusters
//!   ([`FaceSet::recompute`]). It is recomputed from the user facts at any
//!   time, so a re-run or a model change never loses a correction.
//!
//! Constraints honoured by the machine: a face is never assigned to a
//! person it was rejected for; a person appears at most once per photo, and
//! two faces of one photo never share an unnamed cluster (cannot-links);
//! faces the user assigned to one person are that person's exemplars
//! (must-links), and new faces are compared with several of them.
//! Unnamed clusters are disposable: nothing the user says is stored on one.
//!
//! Embeddings of different models are not comparable. Each analysis records
//! its embedder, and automatic decisions use only those of the active one:
//! during a model swap, faces still on the old model wait for their photo's
//! rescan, or for re-embedding from their box ([`FaceSet::unembedded`]).
//!
//! Face ids are never reused, so a correction made against a face that a
//! rescan has since deleted fails instead of landing on another face.
//!
//! [`FaceSet`] is the in-memory working set of a library's faces; the
//! database mirrors its user facts and machine state.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::embed::Embedding;
use crate::engine::Face;
use crate::geometry::{Point, Rect};

pub type FaceId = u64;
pub type PersonId = u64;
pub type PhotoId = u64;
pub type ClusterId = u64;

/// A rescan matches a new detection to an existing face at this overlap.
pub const MATCH_IOU: f32 = 0.5;
/// A detection is the object the user called "not a face" when this share
/// of the smaller of the two boxes overlaps the other ([`Rect::overlap_of_smaller`]),
/// so a re-detection that shrinks or grows stays suppressed.
pub const SUPPRESS_OVERLAP: f32 = 0.5;
/// Exemplars averaged when scoring a face against a person.
const TOP_EXEMPLARS: usize = 3;
/// DBSCAN density: a face with this many faces (itself included) within
/// the link threshold seeds a cluster.
const MIN_POINTS: usize = 3;
/// Smaller clusters are not shown.
const MIN_CLUSTER: usize = 3;
/// A new cluster keeps an old one's id above this overlap.
const KEEP_CLUSTER_JACCARD: f32 = 0.5;

/// Cosine-similarity thresholds of one embedding model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    /// Two faces link into an unnamed cluster at or above this.
    pub link: f32,
    /// A face joins a person automatically at or above this score...
    pub auto: f32,
    /// ...if it beats the next person's score by this much.
    pub margin: f32,
    /// A cluster is offered as "Is this X?" at or above this.
    pub suggest: f32,
}

impl Thresholds {
    /// SFace's, calibrated (#51) on a family library's corrections: an
    /// assignment that beats the next person by less than 0.10 was wrong
    /// one time in five, so the margin is wide and the score a little
    /// lower; groups stay pure down to a link of 0.72, where two people
    /// begin to merge at 0.70.
    pub const SFACE: Thresholds = Thresholds {
        link: 0.72,
        auto: 0.53,
        margin: 0.10,
        suggest: 0.36,
    };

    /// The thresholds of the embedder `id`, if this build knows it.
    pub fn of_embedder(id: &str) -> Option<Thresholds> {
        (id == crate::Models::EMBEDDER_ID).then_some(Thresholds::SFACE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Detector,
    /// Drawn by the user: the box is a user fact.
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Face,
    /// The user said this is not a face; re-detections here are suppressed.
    NotAFace,
    /// A real face the user does not want to name, e.g. a stranger.
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignedBy {
    Machine,
    User,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assignment {
    pub person: PersonId,
    pub by: AssignedBy,
}

/// What one embedding model saw in a face.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// Embedder identity, e.g. [`crate::Models::EMBEDDER_ID`]: only
    /// embeddings of one embedder are comparable.
    pub embedder: String,
    pub face: Face,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredFace {
    pub id: FaceId,
    pub photo: PhotoId,
    /// The box shown to the user, as fractions of the displayed picture.
    pub bounds: Rect,
    pub origin: Origin,
    pub status: Status,
    /// A user assignment stays while the face is inactive (not a face,
    /// ignored); show [`StoredFace::person`] instead.
    pub assignment: Option<Assignment>,
    /// Unnamed cluster, machine-owned.
    pub cluster: Option<ClusterId>,
    /// The latest analysis, possibly by an older model; `None` until
    /// embedded.
    pub analysis: Option<Analysis>,
}

impl StoredFace {
    /// The analysis, if by `embedder`.
    pub fn analysis_by(&self, embedder: &str) -> Option<&Face> {
        self.analysis
            .as_ref()
            .filter(|analysis| analysis.embedder == embedder)
            .map(|analysis| &analysis.face)
    }

    /// May serve as an exemplar or join an unnamed cluster: a face,
    /// embedded by the active model, of good enough quality.
    pub fn is_clusterable(&self, embedder: &str) -> bool {
        self.status == Status::Face && self.analysis_by(embedder).is_some_and(Face::is_clusterable)
    }

    /// May be assigned automatically: a face embedded by the active model,
    /// whatever its quality. Matching it against several of a person's
    /// exemplars is the stronger test; side-on or soft faces of people
    /// named often would otherwise never follow them.
    fn is_matchable(&self, embedder: &str) -> bool {
        self.status == Status::Face && self.analysis_by(embedder).is_some()
    }

    /// The person to show for this face: none while it is "not a face"
    /// or ignored, even if the user named it before.
    pub fn person(&self) -> Option<PersonId> {
        self.assignment
            .filter(|_| self.status == Status::Face)
            .map(|assignment| assignment.person)
    }

    fn user_person(&self) -> Option<PersonId> {
        self.assignment
            .filter(|assignment| assignment.by == AssignedBy::User)
            .map(|assignment| assignment.person)
    }
}

/// A user correction (design study §4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Correction {
    /// "This face is P": a Yes to "Is this P?", naming, moving or splitting.
    /// When the face belonged to another person, it is also "not" that one,
    /// so it never falls back to it.
    Assign {
        face: FaceId,
        person: PersonId,
    },
    /// "Not P": a No to "Is this P?". The face may still join others.
    Reject {
        face: FaceId,
        person: PersonId,
    },
    NotAFace {
        face: FaceId,
    },
    Ignore {
        face: FaceId,
    },
    /// Undoes [`Correction::NotAFace`] and [`Correction::Ignore`].
    Restore {
        face: FaceId,
    },
    /// `from`'s faces and rejections move to `into`; `from` is then gone.
    Merge {
        from: PersonId,
        into: PersonId,
    },
    /// The person's faces become unassigned and its rejections disappear.
    DeletePerson {
        person: PersonId,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct UnknownFace(pub FaceId);

/// "Is this X?" for a whole unnamed cluster.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Suggestion {
    pub cluster: ClusterId,
    pub person: PersonId,
    /// Average similarity between the cluster's faces and X's exemplars.
    pub similarity: f32,
}

/// Everything the user said, as [`FaceSet::user_facts`] lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserFacts {
    /// Faces with user facts, see [`FaceFacts`].
    pub faces: BTreeMap<FaceId, FaceFacts>,
    /// "Not this person": (face, person).
    pub rejections: BTreeSet<(FaceId, PersonId)>,
}

/// What the user said about one face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceFacts {
    pub origin: Origin,
    pub status: Status,
    /// The person the user assigned.
    pub person: Option<PersonId>,
    /// The box, when no rescan may move it: drawn by the user, or "not a
    /// face".
    pub bounds: Option<Rect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceSet {
    faces: BTreeMap<FaceId, StoredFace>,
    /// The faces of each photo, so that a rescan reads only its own.
    by_photo: BTreeMap<PhotoId, BTreeSet<FaceId>>,
    /// "Not this person" facts: (face, person).
    rejections: BTreeSet<(FaceId, PersonId)>,
    /// Ids below this were handed out once, maybe to faces since deleted.
    next_face: FaceId,
}

impl FaceSet {
    pub fn new() -> FaceSet {
        FaceSet::default()
    }

    /// An empty set that hands out ids from `next_face_id` on, as persisted
    /// by the library with [`FaceSet::next_face_id`].
    pub fn with_next_face_id(next_face_id: FaceId) -> FaceSet {
        FaceSet {
            next_face: next_face_id,
            ..FaceSet::default()
        }
    }

    /// The high-water mark to persist: no face ever had this id or above.
    pub fn next_face_id(&self) -> FaceId {
        self.next_face.max(1)
    }

    /// Adds a stored face as loaded from the library.
    pub fn insert(&mut self, face: StoredFace) {
        self.remove(face.id);
        self.next_face = self.next_face.max(face.id + 1);
        self.by_photo.entry(face.photo).or_default().insert(face.id);
        self.faces.insert(face.id, face);
    }

    fn remove(&mut self, id: FaceId) {
        let Some(face) = self.faces.remove(&id) else {
            return;
        };
        if let Some(ids) = self.by_photo.get_mut(&face.photo) {
            ids.remove(&id);
            if ids.is_empty() {
                self.by_photo.remove(&face.photo);
            }
        }
    }

    /// Adds a stored rejection as loaded from the library.
    pub fn insert_rejection(&mut self, face: FaceId, person: PersonId) {
        self.rejections.insert((face, person));
    }

    pub fn faces(&self) -> impl Iterator<Item = &StoredFace> {
        self.faces.values()
    }

    pub fn face(&self, id: FaceId) -> Option<&StoredFace> {
        self.faces.get(&id)
    }

    pub fn rejections(&self) -> &BTreeSet<(FaceId, PersonId)> {
        &self.rejections
    }

    /// Everything the user said: what no machine pass ([`FaceSet::rescan`],
    /// [`FaceSet::embed`], [`FaceSet::recompute`]) may change.
    pub fn user_facts(&self) -> UserFacts {
        UserFacts {
            faces: self
                .faces
                .values()
                .filter(|face| self.has_user_facts(face))
                .map(|face| {
                    let kept = face.origin == Origin::User || face.status == Status::NotAFace;
                    let facts = FaceFacts {
                        origin: face.origin,
                        status: face.status,
                        person: face.user_person(),
                        bounds: kept.then_some(face.bounds),
                    };
                    (face.id, facts)
                })
                .collect(),
            rejections: self.rejections.clone(),
        }
    }

    fn allocate_id(&mut self) -> FaceId {
        let id = self.next_face_id();
        self.next_face = id + 1;
        id
    }

    /// Whether a face carries anything the user said. Such a face survives
    /// every rescan, matched or not.
    pub fn has_user_facts(&self, face: &StoredFace) -> bool {
        face.origin == Origin::User
            || face.status != Status::Face
            || face.user_person().is_some()
            || self
                .rejections
                .range((face.id, PersonId::MIN)..=(face.id, PersonId::MAX))
                .next()
                .is_some()
    }

    /// A box the user drew around a face the detector missed. It carries
    /// no analysis until it is embedded, so it never drives automatic
    /// decisions until then.
    pub fn draw(&mut self, photo: PhotoId, bounds: Rect) -> FaceId {
        let id = self.allocate_id();
        self.insert(StoredFace {
            id,
            photo,
            bounds,
            origin: Origin::User,
            status: Status::Face,
            assignment: None,
            cluster: None,
            analysis: None,
        });
        id
    }

    /// Faces the user vouched for that the active embedder has not
    /// embedded: user-drawn boxes, and faces with user facts that a rescan
    /// missed after a model swap. Once their photo has been rescanned, embed
    /// them from their box and store the result with [`FaceSet::embed`];
    /// until then they take no part in automatic decisions.
    pub fn unembedded<'a>(&'a self, embedder: &'a str) -> impl Iterator<Item = &'a StoredFace> {
        self.faces.values().filter(move |face| {
            face.status == Status::Face
                && face.analysis_by(embedder).is_none()
                && self.has_user_facts(face)
        })
    }

    /// Stores an analysis computed from the face's own box; the box stays.
    pub fn embed(&mut self, face: FaceId, analysis: Analysis) -> Result<(), UnknownFace> {
        self.faces.get_mut(&face).ok_or(UnknownFace(face))?.analysis = Some(analysis);
        Ok(())
    }

    pub fn apply(&mut self, correction: Correction) -> Result<(), UnknownFace> {
        match correction {
            Correction::Assign { face, person } => {
                let stored = self.faces.get_mut(&face).ok_or(UnknownFace(face))?;
                if let Some(previous) = stored.assignment
                    && previous.person != person
                {
                    self.rejections.insert((face, previous.person));
                }
                stored.status = Status::Face;
                stored.assignment = Some(Assignment {
                    person,
                    by: AssignedBy::User,
                });
                self.rejections.remove(&(face, person));
            }
            Correction::Reject { face, person } => {
                let stored = self.faces.get_mut(&face).ok_or(UnknownFace(face))?;
                if stored.assignment.is_some_and(|a| a.person == person) {
                    stored.assignment = None;
                }
                self.rejections.insert((face, person));
            }
            Correction::NotAFace { face } => self.set_status(face, Status::NotAFace)?,
            Correction::Ignore { face } => self.set_status(face, Status::Ignored)?,
            Correction::Restore { face } => self.set_status(face, Status::Face)?,
            Correction::Merge { from, into } => self.merge(from, into),
            Correction::DeletePerson { person } => {
                for stored in self.faces.values_mut() {
                    if stored.assignment.is_some_and(|a| a.person == person) {
                        stored.assignment = None;
                    }
                }
                self.rejections.retain(|&(_, rejected)| rejected != person);
            }
        }
        Ok(())
    }

    /// "Not a face", "ignore" and "restore". A name the user gave stays
    /// while the face is inactive, unused and not shown ([`StoredFace::person`]),
    /// so that restoring the face brings it back; machine state goes.
    fn set_status(&mut self, face: FaceId, status: Status) -> Result<(), UnknownFace> {
        let stored = self.faces.get_mut(&face).ok_or(UnknownFace(face))?;
        stored.status = status;
        if status != Status::Face {
            if stored
                .assignment
                .is_some_and(|a| a.by == AssignedBy::Machine)
            {
                stored.assignment = None;
            }
            stored.cluster = None;
        }
        Ok(())
    }

    fn merge(&mut self, from: PersonId, into: PersonId) {
        if from == into {
            return;
        }
        let mut now_into = BTreeSet::new();
        for stored in self.faces.values_mut() {
            match stored.assignment {
                Some(Assignment {
                    person,
                    by: AssignedBy::User,
                }) if person == from || person == into => {
                    stored.assignment = Some(Assignment {
                        person: into,
                        by: AssignedBy::User,
                    });
                    now_into.insert(stored.id);
                }
                // Recomputed against the merged exemplars.
                Some(Assignment {
                    by: AssignedBy::Machine,
                    ..
                }) => stored.assignment = None,
                _ => {}
            }
        }
        // "Not A" becomes "not B", except where the user said "this is B".
        let moved: Vec<FaceId> = self
            .rejections
            .iter()
            .filter(|&&(_, person)| person == from)
            .map(|&(face, _)| face)
            .collect();
        for face in moved {
            self.rejections.remove(&(face, from));
            self.rejections.insert((face, into));
        }
        self.rejections
            .retain(|&(face, person)| !(person == into && now_into.contains(&face)));
    }

    /// Reconciles a photo's faces with a new analysis of it by `embedder`,
    /// the same model or a new one. New detections are matched to existing
    /// faces by box overlap, greedily from the best overlap at or above
    /// [`MATCH_IOU`] (design study §4.2):
    ///
    /// - matched: the face takes the new analysis; a detector box follows
    ///   the new detection, a user-drawn box stays;
    /// - "not a face": the box stays, and it claims every detection of the
    ///   same object ([`SUPPRESS_OVERLAP`]) that no face with user facts
    ///   matched, which is thereby suppressed. A plain face that matched
    ///   such a detection loses it;
    /// - unmatched, no user facts: deleted;
    /// - unmatched, with user facts: kept with its analysis. If that is by
    ///   an older model, the face is listed by [`FaceSet::unembedded`];
    /// - unmatched detection: a new face, with a never-used id.
    ///
    /// User facts are never touched. Machine assignments and clusters are
    /// left for [`FaceSet::recompute`].
    pub fn rescan(&mut self, photo: PhotoId, embedder: &str, detections: Vec<Face>) {
        let existing: Vec<FaceId> = self
            .by_photo
            .get(&photo)
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_default();
        let mut pairs = Vec::new();
        for &id in &existing {
            for (index, detection) in detections.iter().enumerate() {
                let overlap = self.faces[&id].bounds.iou(&detection.bounds);
                if overlap >= MATCH_IOU {
                    pairs.push((overlap, id, index));
                }
            }
        }
        // Best overlap first; ties in id then detection order.
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut owner: Vec<Option<FaceId>> = vec![None; detections.len()];
        let mut matched = BTreeSet::new();
        for (_, id, index) in pairs {
            if owner[index].is_none() && matched.insert(id) {
                owner[index] = Some(id);
            }
        }

        // Suppression overrides machine state, never user facts.
        let suppressed: Vec<&StoredFace> = existing
            .iter()
            .map(|id| &self.faces[id])
            .filter(|face| face.status == Status::NotAFace)
            .collect();
        for (index, detection) in detections.iter().enumerate() {
            if owner[index].is_some_and(|id| self.has_user_facts(&self.faces[&id])) {
                continue;
            }
            let claimant = suppressed
                .iter()
                .filter(|face| {
                    face.bounds.overlap_of_smaller(&detection.bounds) >= SUPPRESS_OVERLAP
                })
                .max_by(|a, b| {
                    let a_overlap = a.bounds.iou(&detection.bounds);
                    let b_overlap = b.bounds.iou(&detection.bounds);
                    a_overlap.total_cmp(&b_overlap).then(b.id.cmp(&a.id))
                });
            if let Some(face) = claimant {
                owner[index] = Some(face.id);
            }
        }

        // A face claiming several detections keeps the closest one.
        let mut closest: BTreeMap<FaceId, (f32, usize)> = BTreeMap::new();
        for (index, id) in owner.iter().enumerate() {
            if let Some(id) = *id {
                let overlap = self.faces[&id].bounds.iou(&detections[index].bounds);
                let best = closest.entry(id).or_insert((overlap, index));
                if overlap > best.0 {
                    *best = (overlap, index);
                }
            }
        }
        let mut detections: Vec<Option<Face>> = detections.into_iter().map(Some).collect();
        for (&id, &(_, index)) in &closest {
            let mut detection = detections[index].take().expect("one owner per detection");
            let face = self.faces.get_mut(&id).expect("listed above");
            if face.origin == Origin::Detector && face.status != Status::NotAFace {
                face.bounds = detection.bounds;
            } else {
                // The box stays: the analysis is of the face inside it, as
                // with `FaceEngine::embed_box`.
                detection.bounds = face.bounds;
            }
            face.analysis = Some(Analysis {
                embedder: embedder.to_owned(),
                face: detection,
            });
        }
        for id in existing {
            // No user facts, hence no rejections to drop either.
            if !closest.contains_key(&id) && !self.has_user_facts(&self.faces[&id]) {
                self.remove(id);
            }
        }
        for (index, detection) in detections.into_iter().enumerate() {
            let Some(detection) = detection else { continue };
            if owner[index].is_some() {
                continue; // Suppressed.
            }
            let id = self.allocate_id();
            self.insert(StoredFace {
                id,
                photo,
                bounds: detection.bounds,
                origin: Origin::Detector,
                status: Status::Face,
                assignment: None,
                cluster: None,
                analysis: Some(Analysis {
                    embedder: embedder.to_owned(),
                    face: detection,
                }),
            });
        }
    }

    /// Moves to `into` the faces of `from` that carry user facts, `from`
    /// being a copy of `into`'s picture that looks like it once turned
    /// `turns` quarter turns clockwise: a duplicate removed for `into`.
    /// Their boxes and analyses are turned to fit `into`; ids, names and
    /// rejections stay. A face of `into` the moved face matches
    /// ([`MATCH_IOU`]) is the same face: it goes if it carries no user
    /// facts; if it does, it stays as the user left it, and the face of
    /// `from` stays with `from`. Returns the faces moved.
    pub fn adopt_user_faces(&mut self, from: PhotoId, into: PhotoId, turns: u8) -> Vec<FaceId> {
        let turn_rect = |rect: Rect| (0..turns % 4).fold(rect, |rect, _| rect.turned_clockwise());
        let turn_point =
            |point: Point| (0..turns % 4).fold(point, |point, _| point.turned_clockwise());
        let candidates: Vec<FaceId> = self
            .by_photo
            .get(&from)
            .into_iter()
            .flatten()
            .copied()
            .filter(|id| self.has_user_facts(&self.faces[id]))
            .collect();
        let mut moved = Vec::new();
        for id in candidates {
            let bounds = turn_rect(self.faces[&id].bounds);
            let same = self
                .by_photo
                .get(&into)
                .into_iter()
                .flatten()
                .map(|other| (self.faces[other].bounds.iou(&bounds), *other))
                .filter(|&(overlap, _)| overlap >= MATCH_IOU)
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            if let Some((_, other)) = same {
                if self.has_user_facts(&self.faces[&other]) {
                    continue;
                }
                self.remove(other);
            }
            let mut face = self.faces[&id].clone();
            face.photo = into;
            face.bounds = bounds;
            if let Some(analysis) = &mut face.analysis {
                analysis.face.bounds = turn_rect(analysis.face.bounds);
                analysis.face.landmarks = analysis.face.landmarks.map(turn_point);
            }
            // `insert` replaces the face, and files it under its new photo.
            self.insert(face);
            moved.push(id);
        }
        moved
    }

    /// Recomputes every machine assignment and unnamed cluster from the
    /// user facts and the analyses by `embedder`, the active model (design
    /// study §4.3), and returns the "Is this X?" suggestions for the
    /// clusters. Deterministic brute force: 0.7 s for 10,000 faces on a
    /// loaded Juniperus (`examples/face_throughput.rs`), so never on the UI
    /// thread.
    pub fn recompute(&mut self, embedder: &str, thresholds: &Thresholds) -> Vec<Suggestion> {
        for face in self.faces.values_mut() {
            if face.assignment.is_some_and(|a| a.by == AssignedBy::Machine) {
                face.assignment = None;
            }
        }
        let exemplars = self.exemplars(embedder);
        let confirmed = self.confirmed_people();
        for (face, person) in self.auto_assign(embedder, &exemplars, &confirmed, thresholds) {
            self.faces
                .get_mut(&face)
                .expect("candidate exists")
                .assignment = Some(Assignment {
                person,
                by: AssignedBy::Machine,
            });
        }
        let clusters = self.number(self.clusters(embedder, thresholds));
        let suggestions = self.suggestions(&clusters, &exemplars, &confirmed, thresholds);
        for face in self.faces.values_mut() {
            face.cluster = None;
        }
        for (cluster, members) in clusters {
            for member in members {
                self.faces.get_mut(&member).expect("member exists").cluster = Some(cluster);
            }
        }
        suggestions
    }

    /// Embedding of a face matchable by the active embedder.
    fn embedding(&self, face: FaceId) -> &Embedding {
        &self.faces[&face]
            .analysis
            .as_ref()
            .expect("matchable faces have an analysis")
            .face
            .embedding
    }

    /// Each person's user-assigned clusterable faces.
    fn exemplars(&self, embedder: &str) -> BTreeMap<PersonId, Vec<FaceId>> {
        let mut exemplars: BTreeMap<PersonId, Vec<FaceId>> = BTreeMap::new();
        for face in self.faces.values() {
            if let Some(person) = face.user_person()
                && face.is_clusterable(embedder)
            {
                exemplars.entry(person).or_default().push(face.id);
            }
        }
        exemplars
    }

    /// The people the user named in each photo, whatever the analyses;
    /// inactive faces do not count.
    fn confirmed_people(&self) -> BTreeMap<PhotoId, BTreeSet<PersonId>> {
        let mut confirmed: BTreeMap<PhotoId, BTreeSet<PersonId>> = BTreeMap::new();
        for face in self.faces.values() {
            if let Some(person) = face.user_person()
                && face.status == Status::Face
            {
                confirmed.entry(face.photo).or_default().insert(person);
            }
        }
        confirmed
    }

    /// Unassigned clusterable faces, by id.
    fn candidates<'a>(&'a self, embedder: &'a str) -> impl Iterator<Item = &'a StoredFace> {
        self.faces
            .values()
            .filter(move |face| face.assignment.is_none() && face.is_clusterable(embedder))
    }

    /// Mean of the [`TOP_EXEMPLARS`] best similarities to a person's
    /// exemplars: one wrongly assigned exemplar cannot capture faces alone.
    fn person_score(&self, embedding: &Embedding, exemplars: &[FaceId]) -> f32 {
        let mut similarities: Vec<f32> = exemplars
            .iter()
            .map(|&face| embedding.similarity(self.embedding(face)))
            .collect();
        similarities.sort_by(|a, b| b.total_cmp(a));
        let top = &similarities[..similarities.len().min(TOP_EXEMPLARS)];
        top.iter().sum::<f32>() / top.len() as f32
    }

    /// Proposes at most one person per unassigned face, whatever its quality, then keeps, for each
    /// photo and person, only the best-scoring face.
    fn auto_assign(
        &self,
        embedder: &str,
        exemplars: &BTreeMap<PersonId, Vec<FaceId>>,
        confirmed: &BTreeMap<PhotoId, BTreeSet<PersonId>>,
        thresholds: &Thresholds,
    ) -> Vec<(FaceId, PersonId)> {
        // (photo, person) → (score, face): the best claimant wins.
        let mut best: BTreeMap<(PhotoId, PersonId), (f32, FaceId)> = BTreeMap::new();
        let unassigned = self
            .faces
            .values()
            .filter(|face| face.assignment.is_none() && face.is_matchable(embedder));
        for face in unassigned {
            let embedding = self.embedding(face.id);
            let mut scores: Vec<(f32, PersonId)> = exemplars
                .iter()
                .filter(|&(person, _)| {
                    !self.rejections.contains(&(face.id, *person))
                        && !confirmed
                            .get(&face.photo)
                            .is_some_and(|set| set.contains(person))
                })
                .map(|(&person, faces)| (self.person_score(embedding, faces), person))
                .collect();
            scores.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let Some(&(score, person)) = scores.first() else {
                continue;
            };
            let runner_up = scores.get(1).map_or(f32::NEG_INFINITY, |&(score, _)| score);
            if score >= thresholds.auto && score - runner_up >= thresholds.margin {
                let entry = best.entry((face.photo, person)).or_insert((score, face.id));
                if score > entry.0 {
                    *entry = (score, face.id);
                }
            }
        }
        best.into_iter()
            .map(|((_, person), (_, face))| (face, person))
            .collect()
    }

    /// DBSCAN over the remaining candidates in id order. A cluster never
    /// takes a second face from a photo it already holds.
    fn clusters(&self, embedder: &str, thresholds: &Thresholds) -> Vec<Vec<FaceId>> {
        let points: Vec<&StoredFace> = self.candidates(embedder).collect();
        // Compact copies for the n² / 2 loop below.
        let photos: Vec<PhotoId> = points.iter().map(|face| face.photo).collect();
        let embeddings: Vec<&Embedding> =
            points.iter().map(|face| self.embedding(face.id)).collect();
        let mut neighbours = vec![Vec::new(); points.len()];
        for i in 0..points.len() {
            for j in i + 1..points.len() {
                if photos[i] != photos[j]
                    && embeddings[i].similarity(embeddings[j]) >= thresholds.link
                {
                    neighbours[i].push(j);
                    neighbours[j].push(i);
                }
            }
        }
        let is_core = |i: usize| neighbours[i].len() + 1 >= MIN_POINTS;

        let mut labelled = vec![false; points.len()];
        let mut clusters = Vec::new();
        for seed in 0..points.len() {
            if labelled[seed] || !is_core(seed) {
                continue;
            }
            let mut members = vec![seed];
            let mut photos = BTreeSet::from([points[seed].photo]);
            labelled[seed] = true;
            let mut queue = VecDeque::from([seed]);
            while let Some(point) = queue.pop_front() {
                for &next in &neighbours[point] {
                    if labelled[next] || photos.contains(&points[next].photo) {
                        continue;
                    }
                    labelled[next] = true;
                    photos.insert(points[next].photo);
                    members.push(next);
                    if is_core(next) {
                        queue.push_back(next);
                    }
                }
            }
            if members.len() >= MIN_CLUSTER {
                clusters.push(
                    members
                        .into_iter()
                        .map(|member| points[member].id)
                        .collect(),
                );
            } else {
                // Too few to be a group: its faces are free for a later one.
                for member in members {
                    labelled[member] = false;
                }
            }
        }
        clusters
    }

    /// Numbers the clusters. Each keeps the id of the previous cluster it
    /// mostly overlaps, so the UI stays stable; the largest choose first.
    fn number(&self, mut clusters: Vec<Vec<FaceId>>) -> Vec<(ClusterId, Vec<FaceId>)> {
        let mut previous_size: BTreeMap<ClusterId, usize> = BTreeMap::new();
        for face in self.faces.values() {
            if let Some(cluster) = face.cluster {
                *previous_size.entry(cluster).or_default() += 1;
            }
        }
        let mut next_id = previous_size.last_key_value().map_or(1, |(id, _)| id + 1);
        // The seed, first in its cluster, is unique: a total order.
        clusters.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));

        let mut taken = BTreeSet::new();
        clusters
            .into_iter()
            .map(|members| {
                let mut overlap: BTreeMap<ClusterId, usize> = BTreeMap::new();
                for id in &members {
                    if let Some(cluster) = self.faces[id].cluster {
                        *overlap.entry(cluster).or_default() += 1;
                    }
                }
                let kept = overlap
                    .iter()
                    .filter(|(cluster, _)| !taken.contains(*cluster))
                    .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                    .filter(|&(cluster, &shared)| {
                        let union = members.len() + previous_size[cluster] - shared;
                        shared as f32 / union as f32 >= KEEP_CLUSTER_JACCARD
                    })
                    .map(|(&cluster, _)| cluster);
                let id = kept.unwrap_or_else(|| {
                    next_id += 1;
                    next_id - 1
                });
                taken.insert(id);
                (id, members)
            })
            .collect()
    }

    /// For each cluster, the person whose exemplars it resembles most on
    /// average, if close enough, rejected by none of its faces, and named
    /// by the user in none of their photos (a Yes would put that person
    /// twice in a photo).
    fn suggestions(
        &self,
        clusters: &[(ClusterId, Vec<FaceId>)],
        exemplars: &BTreeMap<PersonId, Vec<FaceId>>,
        confirmed: &BTreeMap<PhotoId, BTreeSet<PersonId>>,
        thresholds: &Thresholds,
    ) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        for (cluster, members) in clusters {
            let best = exemplars
                .iter()
                .filter(|&(person, _)| {
                    members.iter().all(|&member| {
                        !self.rejections.contains(&(member, *person))
                            && !confirmed
                                .get(&self.faces[&member].photo)
                                .is_some_and(|set| set.contains(person))
                    })
                })
                .map(|(&person, examples)| {
                    let mut total = 0.0;
                    for &member in members {
                        for &example in examples {
                            total += self.embedding(member).similarity(self.embedding(example));
                        }
                    }
                    (total / (members.len() * examples.len()) as f32, person)
                })
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            if let Some((similarity, person)) = best
                && similarity >= thresholds.suggest
            {
                suggestions.push(Suggestion {
                    cluster: *cluster,
                    person,
                    similarity,
                });
            }
        }
        suggestions
    }
}

#[cfg(test)]
mod tests;
