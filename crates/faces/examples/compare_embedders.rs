// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Do two files of the face embedder decide the same? (issue #80,
//! `docs/research/smaller-models.md`)
//!
//! `compare_embedders REFERENCE.onnx CANDIDATE.onnx THREADS < list`, where
//! each line of the list is `label<TAB>path`: the label names the person
//! of the photo (LFW's folder), or is empty. Each photo is decoded once
//! and analysed with each embedder, the detector being the shipped one for
//! both. Then, for the candidate against the reference:
//!
//! 1. the similarity of the two embeddings of each face;
//! 2. every pair of faces at each threshold of [`Thresholds::SFACE`]: how
//!    many pairs change side;
//! 3. the people model itself, which is where the margin of an automatic
//!    assignment counts: each label with two photos or more becomes a
//!    person named from the best face of its first photos (three at most,
//!    one left out), then [`FaceSet::recompute`] assigns, clusters and
//!    suggests.
//!
//! Prints only counts and timings, never a path or a label.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use glister_faces::people::{Correction, FaceId, FaceSet, PersonId, PhotoId, Thresholds};
use glister_faces::{Face, FaceEngine, Models};

/// What both embedders saw in one photo, face for face.
type Seen = (Vec<Face>, Vec<Face>);

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let [_, reference, candidate, threads] = arguments.as_slice() else {
        eprintln!("usage: compare_embedders REFERENCE.onnx CANDIDATE.onnx THREADS < list");
        std::process::exit(2);
    };
    let threads: usize = threads.parse().expect("THREADS is a number");
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    let models = |embedder: &String| Models {
        detector: Models::in_directory(&directory).detector,
        embedder: PathBuf::from(embedder),
    };
    let (reference, candidate) = (models(reference), models(candidate));
    let photos: Vec<(Vec<u8>, PathBuf)> = std::io::stdin()
        .lock()
        .split(b'\n')
        .map(|line| line.expect("readable list"))
        .filter(|line| !line.is_empty())
        .map(|line| {
            let tab = line
                .iter()
                .position(|byte| *byte == b'\t')
                .expect("label<TAB>path");
            let path = PathBuf::from(std::ffi::OsStr::from_bytes(&line[tab + 1..]));
            (line[..tab].to_vec(), path)
        })
        .collect();

    let next = AtomicUsize::new(0);
    let decoded = AtomicUsize::new(0);
    let seen: Mutex<BTreeMap<usize, Seen>> = Mutex::new(BTreeMap::new());
    let spent = Mutex::new((Duration::ZERO, Duration::ZERO));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut engines = [&reference, &candidate]
                    .map(|models| FaceEngine::new(models, 1).expect("the models load"));
                let mut times = [Duration::ZERO; 2];
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((_, path)) = photos.get(index) else {
                        break;
                    };
                    let Ok(image) = glister_media::decode_photo(path, &gio::Cancellable::new())
                    else {
                        continue;
                    };
                    decoded.fetch_add(1, Ordering::Relaxed);
                    // Alternating which model runs first, so that neither
                    // always finds the photo warm in the caches.
                    let mut faces = [None, None];
                    for turn in 0..2 {
                        let which = (index + turn) % 2;
                        let start = Instant::now();
                        faces[which] = engines[which].analyze(&image).ok();
                        times[which] += start.elapsed();
                    }
                    if let [Some(reference), Some(candidate)] = faces {
                        seen.lock()
                            .expect("lock")
                            .insert(index, (reference, candidate));
                    }
                }
                let mut spent = spent.lock().expect("lock");
                spent.0 += times[0];
                spent.1 += times[1];
            });
        }
    });
    let seen = seen.into_inner().expect("lock");
    let spent = spent.into_inner().expect("lock");

    // The detector is the same: both see the same faces in the same order.
    let same_faces = |(reference, candidate): &Seen| {
        reference.len() == candidate.len()
            && reference
                .iter()
                .zip(candidate)
                .all(|(a, b)| a.bounds == b.bounds)
    };
    let decoded = decoded.into_inner();
    let failed = decoded - seen.len();
    let differing = seen.values().filter(|seen| !same_faces(seen)).count();
    let seen: BTreeMap<usize, Seen> = seen
        .into_iter()
        .filter(|(_, seen)| same_faces(seen))
        .collect();
    let faces: Vec<(&Face, &Face)> = seen
        .values()
        .flat_map(|(reference, candidate)| reference.iter().zip(candidate))
        .collect();
    let per_photo = |time: Duration| time.as_secs_f64() * 1e3 / decoded.max(1) as f64;
    println!(
        "{} photos listed, {decoded} decoded, {} compared ({failed} where an analysis failed and {differing} where the detections differ are left out); {} faces",
        photos.len(),
        seen.len(),
        faces.len()
    );
    println!(
        "detection and embedding, a photo, {threads} thread(s): reference {:.2} ms, candidate {:.2} ms",
        per_photo(spent.0),
        per_photo(spent.1)
    );
    if faces.is_empty() {
        return;
    }

    let mut same: Vec<f64> = faces.iter().map(cosine).collect();
    same.sort_by(f64::total_cmp);
    println!(
        "same face, similarity of the two embeddings: minimum {:.7}, 0.1 % {:.7}, median {:.7}",
        same[0],
        same[(same.len() - 1) / 1000],
        same[same.len() / 2]
    );

    let thresholds = Thresholds::SFACE;
    let named = [
        ("link", thresholds.link),
        ("auto", thresholds.auto),
        ("suggest", thresholds.suggest),
    ];
    // For each threshold: pairs at or above it by the reference, by the
    // candidate, by the reference only, by the candidate only.
    let mut crossings = [[0_u64; 4]; 3];
    let mut largest_shift = 0.0_f32;
    for (index, (a_reference, a_candidate)) in faces.iter().enumerate() {
        for (b_reference, b_candidate) in &faces[index + 1..] {
            let reference = a_reference.embedding.similarity(&b_reference.embedding);
            let candidate = a_candidate.embedding.similarity(&b_candidate.embedding);
            largest_shift = largest_shift.max((reference - candidate).abs());
            for (counts, (_, threshold)) in crossings.iter_mut().zip(named) {
                let (by_reference, by_candidate) = (reference >= threshold, candidate >= threshold);
                counts[0] += u64::from(by_reference);
                counts[1] += u64::from(by_candidate);
                counts[2] += u64::from(by_reference && !by_candidate);
                counts[3] += u64::from(by_candidate && !by_reference);
            }
        }
    }
    println!(
        "{} pairs of faces, largest shift of a similarity {largest_shift:.6}",
        faces.len() * (faces.len() - 1) / 2
    );
    for (counts, (name, threshold)) in crossings.iter().zip(named) {
        println!(
            "  {name} ({threshold:.2}): {} pairs by the reference, {} by the candidate; {} by the reference only, {} by the candidate only",
            counts[0], counts[1], counts[2], counts[3]
        );
    }

    let people = |which: fn(&Seen) -> &Vec<Face>| {
        let mut set = FaceSet::new();
        let mut photos_of: BTreeMap<&[u8], Vec<PhotoId>> = BTreeMap::new();
        for (index, both) in &seen {
            let photo = *index as PhotoId;
            set.rescan(photo, Models::EMBEDDER_ID, which(both).clone());
            let label = photos[*index].0.as_slice();
            if !label.is_empty() {
                photos_of.entry(label).or_default().push(photo);
            }
        }
        let mut named = 0;
        for (person, photos) in photos_of.values().filter(|p| p.len() >= 2).enumerate() {
            for photo in &photos[..(photos.len() - 1).min(3)] {
                let best = set
                    .faces()
                    .filter(|face| face.photo == *photo)
                    .filter_map(|face| {
                        let score = face.analysis_by(Models::EMBEDDER_ID)?.score;
                        Some((score, face.id))
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((_, face)) = best {
                    let person = person as PersonId + 1;
                    set.apply(Correction::Assign { face, person })
                        .expect("exists");
                    named += 1;
                }
            }
        }
        let suggestions = set.recompute(Models::EMBEDDER_ID, &thresholds);
        // A cluster is known by its first face: its number is arbitrary.
        let mut first: BTreeMap<u64, FaceId> = BTreeMap::new();
        for face in set.faces() {
            if let Some(cluster) = face.cluster {
                first.entry(cluster).or_insert(face.id);
            }
        }
        let placed: BTreeMap<FaceId, (Option<PersonId>, Option<FaceId>)> = set
            .faces()
            .map(|face| {
                let cluster = face.cluster.map(|cluster| first[&cluster]);
                (face.id, (face.person(), cluster))
            })
            .collect();
        let suggested: BTreeSet<(FaceId, PersonId)> = suggestions
            .iter()
            .map(|suggestion| (first[&suggestion.cluster], suggestion.person))
            .collect();
        (named, placed, suggested)
    };
    let (named, reference, reference_suggested) = people(|seen| &seen.0);
    let (_, candidate, candidate_suggested) = people(|seen| &seen.1);
    let count = |placed: &BTreeMap<FaceId, (Option<PersonId>, Option<FaceId>)>| {
        (
            placed
                .values()
                .filter(|(person, _)| person.is_some())
                .count(),
            placed
                .values()
                .filter(|(_, cluster)| cluster.is_some())
                .count(),
        )
    };
    let (reference_named, reference_clustered) = count(&reference);
    let (candidate_named, candidate_clustered) = count(&candidate);
    let other_person = reference
        .iter()
        .filter(|(face, placed)| candidate[*face].0 != placed.0)
        .count();
    let other_cluster = reference
        .iter()
        .filter(|(face, placed)| candidate[*face].1 != placed.1)
        .count();
    println!("people model, {named} faces named by hand:");
    println!(
        "  faces with a person: {reference_named} by the reference, {candidate_named} by the candidate; {other_person} faces placed otherwise"
    );
    println!(
        "  faces in an unnamed cluster: {reference_clustered} by the reference, {candidate_clustered} by the candidate; {other_cluster} faces clustered otherwise"
    );
    println!(
        "  suggestions: {} by the reference, {} by the candidate; {} differ",
        reference_suggested.len(),
        candidate_suggested.len(),
        reference_suggested
            .symmetric_difference(&candidate_suggested)
            .count()
    );
}

/// Cosine similarity of the two embeddings of one face, in double
/// precision: the stored vectors are unit length only to single precision.
fn cosine((reference, candidate): &(&Face, &Face)) -> f64 {
    let (a, b) = (
        reference.embedding.as_slice(),
        candidate.embedding.as_slice(),
    );
    let dot = |x: &[f32], y: &[f32]| -> f64 {
        x.iter()
            .zip(y)
            .map(|(x, y)| f64::from(*x) * f64::from(*y))
            .sum()
    };
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}
