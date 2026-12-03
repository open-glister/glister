// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The engine on public-domain NASA photos (`docs/models.md`). Needs the
//! models and photos from `cargo xtask fetch-models`, hence ignored by
//! default: `cargo test -p glister-faces -- --include-ignored`.

use std::path::{Path, PathBuf};

use glister_faces::geometry::Rect;
use glister_faces::people::{AssignedBy, Assignment, Correction, FaceSet, Thresholds};
use glister_faces::{Face, FaceEngine, Models};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn analyze(engine: &mut FaceEngine, name: &str) -> Vec<Face> {
    let path = workspace().join("test-images/faces").join(name);
    engine.analyze_file(&path).expect("a fetched test photo")
}

fn engine() -> FaceEngine {
    FaceEngine::new(&Models::in_directory(&workspace().join("models")), 1)
        .expect("models present: run `cargo xtask fetch-models`")
}

#[test]
#[ignore = "needs `cargo xtask fetch-models`"]
fn finds_the_crew_and_recognises_armstrong() {
    let mut engine = engine();
    let crew = analyze(&mut engine, "apollo11-crew.jpg");
    assert_eq!(crew.len(), 3);
    for face in &crew {
        assert!(face.is_clusterable(), "{face:?}");
        let b = face.bounds;
        assert!(b.x >= 0.0 && b.y >= 0.0 && b.x + b.width <= 1.0 && b.y + b.height <= 1.0);
        assert_eq!(face.embedding.as_slice().len(), 128);
    }
    let portrait = analyze(&mut engine, "armstrong-portrait.jpg");
    let armstrong = portrait
        .iter()
        .max_by(|a, b| a.score.total_cmp(&b.score))
        .expect("a face");
    let mut similarities: Vec<f32> = crew
        .iter()
        .map(|face| face.embedding.similarity(&armstrong.embedding))
        .collect();
    similarities.sort_by(|a, b| b.total_cmp(a));
    assert!(similarities[0] > 0.7, "{similarities:?}");
    assert!(
        similarities[1] < Thresholds::SFACE.suggest,
        "{similarities:?}"
    );

    // Naming him once is enough for the crew photo to follow.
    let mut set = FaceSet::new();
    set.rescan(1, Models::EMBEDDER_ID, portrait.clone());
    set.rescan(2, Models::EMBEDDER_ID, crew);
    let named = set
        .faces()
        .find(|face| face.photo == 1 && face.analysis_by(Models::EMBEDDER_ID) == Some(armstrong))
        .expect("stored")
        .id;
    set.apply(Correction::Assign {
        face: named,
        person: 1,
    })
    .expect("stored");
    set.recompute(Models::EMBEDDER_ID, &Thresholds::SFACE);
    let followed: Vec<Option<Assignment>> = set
        .faces()
        .filter(|face| face.photo == 2)
        .map(|face| face.assignment)
        .collect();
    let machine = Some(Assignment {
        person: 1,
        by: AssignedBy::Machine,
    });
    assert_eq!(followed.iter().filter(|&&a| a == machine).count(), 1);
    assert_eq!(followed.iter().filter(|a| a.is_none()).count(), 2);
}

#[test]
#[ignore = "needs `cargo xtask fetch-models`"]
fn matches_one_crew_across_two_photos() {
    let mut engine = engine();
    let deck = analyze(&mut engine, "sts135-flight-deck.jpg");
    let landing = analyze(&mut engine, "sts135-after-zero-g.jpg");
    assert_eq!(deck.len(), 4);
    // The four astronauts are among the bystanders of the second photo:
    // each matches exactly one face there, and a different one.
    let mut matched = Vec::new();
    for face in &deck {
        let close: Vec<usize> = landing
            .iter()
            .enumerate()
            .filter(|(_, other)| other.embedding.similarity(&face.embedding) >= 0.45)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(close.len(), 1, "{close:?}");
        matched.push(close[0]);
    }
    matched.sort_unstable();
    matched.dedup();
    assert_eq!(matched.len(), 4);
}

#[test]
#[ignore = "needs `cargo xtask fetch-models`"]
fn embeds_a_box_like_the_full_analysis() {
    let mut engine = engine();
    let path = workspace().join("test-images/faces/apollo11-crew.jpg");
    let crew = engine.analyze_file(&path).expect("a fetched test photo");
    for face in &crew {
        let boxed = engine
            .embed_box_in_file(&path, face.bounds)
            .expect("embeds");
        assert_eq!(boxed.bounds, face.bounds, "the box stays");
        assert!(boxed.is_clusterable(), "{boxed:?}");
        let similarity = boxed.embedding.similarity(&face.embedding);
        assert!(similarity > 0.9, "{similarity}");
    }
    // No face there: embedded from the template, never clusterable.
    let corner = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.05,
        height: 0.05,
    };
    let nothing = engine.embed_box_in_file(&path, corner).expect("embeds");
    assert_eq!(nothing.score, 0.0);
    assert!(!nothing.is_clusterable());
}
