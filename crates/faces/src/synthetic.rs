// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Synthetic scenes for property tests: photos of a few identities seen by
//! synthetic embedding models, and random user corrections. Shared by this
//! crate's tests and the library database's (feature `synthetic`).

use std::ops::RangeInclusive;

use crate::embed::Embedding;
use crate::engine::Face;
use crate::geometry::{Point, Rect};
use crate::people::{Correction, FaceId, PersonId, PhotoId};
use crate::quality::Quality;

/// Embedding size of the synthetic models.
pub const DIMS: usize = 32;
/// Photos in a [`Scene`], numbered from 1.
pub const PHOTOS: PhotoId = 30;

/// SplitMix64: a tiny deterministic generator, so a failure names its seed.
pub struct Random(pub u64);

impl Random {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Uniform in −1..1.
    pub fn signed(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }

    pub fn vector(&mut self) -> Vec<f32> {
        (0..DIMS).map(|_| self.signed()).collect()
    }
}

/// A sample of `identity`: about 0.87 similar to other samples of it, and
/// near 0 to other identities.
pub fn sample(identity: &[f32], random: &mut Random) -> Embedding {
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
pub fn rect(slot: u64) -> Rect {
    Rect {
        x: 0.05 + 0.24 * slot as f32,
        y: 0.3,
        width: 0.15,
        height: 0.2,
    }
}

/// A sharp, frontal, confident detection: clusterable.
pub fn detection(bounds: Rect, embedding: Embedding) -> Face {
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

/// A synthetic embedding model: one centre per identity.
pub struct Model {
    pub name: &'static str,
    pub centres: Vec<Vec<f32>>,
}

impl Model {
    pub fn new(name: &'static str, identities: usize, random: &mut Random) -> Model {
        Model {
            name,
            centres: (0..identities).map(|_| random.vector()).collect(),
        }
    }
}

/// How faithfully a scan sees the scene.
#[derive(Clone, Copy, PartialEq)]
pub enum Detector {
    /// Every face, boxes moved a little.
    Steady,
    /// About one face in ten missed, and a spurious detection on some
    /// photos.
    Missing,
    /// As `Missing`, with boxes also shrunk to 65–100 %: below
    /// [`crate::people::MATCH_IOU`] at the low end.
    Shrinking,
}

/// Which identity sits in which slot of which photo.
pub struct Scene {
    photos: Vec<(PhotoId, Vec<(u64, usize)>)>,
}

impl Scene {
    pub fn new(random: &mut Random, identities: usize) -> Scene {
        let photos = (1..=PHOTOS)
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

    /// What `model` finds in the photos in `photos`, photo by photo.
    pub fn scan(
        &self,
        model: &Model,
        detector: Detector,
        photos: RangeInclusive<PhotoId>,
        random: &mut Random,
    ) -> Vec<(PhotoId, Vec<Face>)> {
        let mut scans = Vec::new();
        for (photo, slots) in self
            .photos
            .iter()
            .filter(|(photo, _)| photos.contains(photo))
        {
            let mut detections = Vec::new();
            for &(slot, identity) in slots {
                if detector != Detector::Steady && random.below(10) == 0 {
                    continue;
                }
                let mut bounds = rect(slot);
                bounds.x += 0.01 * random.signed();
                bounds.y += 0.01 * random.signed();
                if detector == Detector::Shrinking {
                    let scale = 0.825 + 0.175 * random.signed();
                    bounds.x += bounds.width * (1.0 - scale) / 2.0;
                    bounds.y += bounds.height * (1.0 - scale) / 2.0;
                    bounds.width *= scale;
                    bounds.height *= scale;
                }
                detections.push(detection(bounds, sample(&model.centres[identity], random)));
            }
            // In a free slot: a detector never returns overlapping boxes.
            if detector != Detector::Steady && slots.len() < 4 && random.below(5) == 0 {
                let noise = Embedding::normalized(random.vector()).expect("non-zero");
                detections.push(detection(rect(3), noise));
            }
            scans.push((*photo, detections));
        }
        scans
    }
}

/// Something the user does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UserAction {
    Correct(Correction),
    Draw { photo: PhotoId, bounds: Rect },
}

/// A random action on one of `faces`, naming some of `people`.
pub fn random_action(faces: &[FaceId], people: &[PersonId], random: &mut Random) -> UserAction {
    let face = faces[random.below(faces.len() as u64) as usize];
    let person = people[random.below(people.len() as u64) as usize];
    let correction = match random.below(10) {
        0..=2 => Correction::Assign { face, person },
        3 | 4 => Correction::Reject { face, person },
        5 => Correction::NotAFace { face },
        6 => Correction::Ignore { face },
        7 => Correction::Restore { face },
        8 => Correction::Merge {
            from: person,
            into: people[random.below(people.len() as u64) as usize],
        },
        _ if random.below(2) == 0 => Correction::DeletePerson { person },
        _ => {
            return UserAction::Draw {
                photo: 1 + random.below(PHOTOS),
                bounds: rect(3),
            };
        }
    };
    UserAction::Correct(correction)
}
