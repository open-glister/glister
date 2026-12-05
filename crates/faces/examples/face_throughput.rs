// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Measures the face pipeline on the public-domain test photos, or on the
//! JPEGs of `--photos DIR` (synthetic ones: never a real library):
//!
//! ```sh
//! cargo xtask fetch-models
//! cargo run --release -p glister-faces --example face_throughput -- [--rounds N] [--photos DIR]
//! ```
//!
//! 1. Per stage, one thread: full-size decode, downscale to the detection
//!    size, detect, then per face align and embed (medians).
//! 2. End to end, photos per second with 1, 2 and 4 worker threads, each
//!    owning an engine whose models run on one thread, as the worker does,
//!    and the CPU time per photo. That is the CPU time of the process's
//!    cgroup, glycin's sandboxed loaders included: run the example in a
//!    scope of its own (`systemd-run --user --scope`), or it counts
//!    whatever else shares the cgroup.
//! 3. Recomputing assignments and clusters for 10,000 synthetic faces.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use glister_faces::align::align;
use glister_faces::geometry::{Point, Rect};
use glister_faces::people::{Correction, FaceSet, Thresholds};
use glister_faces::quality::Quality;
use glister_faces::{Embedding, Face, FaceEngine, Models, detection_copy};

fn main() {
    let mut rounds = 5;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut directory = root.join("test-images/faces");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--rounds" => {
                rounds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .expect("--rounds N")
            }
            "--photos" => directory = args.next().expect("--photos DIR").into(),
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let models = Models::in_directory(&root.join("models"));
    let mut photos: Vec<PathBuf> = std::fs::read_dir(&directory)
        .expect("run `cargo xtask fetch-models` first")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "jpg"))
        .collect();
    photos.sort();

    stages(&models, &photos, rounds);
    for threads in [1, 2, 4] {
        end_to_end(&models, &photos, rounds, threads);
    }
    clustering();
}

/// "minimum/median" in milliseconds. On a busy machine the minimum is the
/// better estimate of the cost itself.
fn summary(mut samples: Vec<Duration>) -> String {
    samples.sort();
    let ms = |index: usize| samples.get(index).map_or(0.0, |d| d.as_secs_f64() * 1e3);
    format!("{:.1}/{:.1}", ms(0), ms(samples.len() / 2))
}

fn stages(models: &Models, photos: &[PathBuf], rounds: usize) {
    let mut engine = FaceEngine::new(models, 1).expect("models load");
    println!("Per stage, 1 thread, {rounds} rounds, minimum/median in ms:");
    println!(
        "{:<26} {:>4} {:>12} {:>10} {:>10} {:>5} {:>10} {:>10}",
        "photo", "MP", "decode", "resize", "detect", "faces", "align", "embed"
    );
    for path in photos {
        let (mut decode, mut resize, mut detect, mut aligns, mut embeds) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut megapixels = 0.0;
        let mut faces = 0;
        for _ in 0..rounds {
            let start = Instant::now();
            let image =
                glister_media::decode_photo(path, &gio::Cancellable::new()).expect("decodes");
            decode.push(start.elapsed());
            megapixels = f64::from(image.width * image.height) / 1e6;

            let start = Instant::now();
            let small = detection_copy(&image);
            resize.push(start.elapsed());

            let start = Instant::now();
            let detections = engine.detector.detect(&small).expect("detects");
            detect.push(start.elapsed());
            faces = detections.len();

            let (sx, sy) = (
                image.width as f32 / small.width as f32,
                image.height as f32 / small.height as f32,
            );
            for detection in &detections {
                let landmarks = detection.landmarks.map(|p| p.scaled(sx, sy));
                let start = Instant::now();
                let aligned = align(&image, &landmarks);
                aligns.push(start.elapsed());
                let start = Instant::now();
                engine.embedder.embed(&aligned).expect("embeds");
                embeds.push(start.elapsed());
            }
        }
        let name = path.file_name().expect("file").to_string_lossy();
        println!(
            "{name:<26} {megapixels:>4.1} {:>12} {:>10} {:>10} {faces:>5} {:>10} {:>10}",
            summary(decode),
            summary(resize),
            summary(detect),
            summary(aligns),
            summary(embeds),
        );
    }
}

fn end_to_end(models: &Models, photos: &[PathBuf], rounds: usize, threads: usize) {
    let mut engines: Vec<FaceEngine> = (0..threads)
        .map(|_| FaceEngine::new(models, 1).expect("models load"))
        .collect();
    let rss = resident_megabytes();
    let jobs: Vec<&PathBuf> = (0..rounds).flat_map(|_| photos.iter()).collect();
    let next = AtomicUsize::new(0);
    let faces = AtomicUsize::new(0);
    let cpu_start = cgroup_cpu();
    let start = Instant::now();
    std::thread::scope(|scope| {
        for engine in &mut engines {
            scope.spawn(|| {
                while let Some(path) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let found = engine.analyze_file(path).expect("analyses");
                    faces.fetch_add(found.len(), Ordering::Relaxed);
                }
            });
        }
    });
    let seconds = start.elapsed().as_secs_f64();
    let cpu = cgroup_cpu()
        .zip(cpu_start)
        .and_then(|(end, start)| end.checked_sub(start))
        .map_or("unknown".into(), |used| {
            format!("{:.0} ms", used.as_secs_f64() * 1e3 / jobs.len() as f64)
        });
    println!(
        "{threads} thread(s): {} photos, {} faces in {seconds:.2} s: {:.1} photos/s, {:.0} ms of wall time and {cpu} of CPU time per photo; RSS with engines loaded {rss} MB",
        jobs.len(),
        faces.load(Ordering::Relaxed),
        jobs.len() as f64 / seconds,
        seconds * 1e3 / jobs.len() as f64,
    );
}

/// 10,000 clusterable faces of 1,000 people on 4,000 photos (2 or 3 each),
/// with 200 people named from one face each.
fn clustering() {
    let mut state = 1_u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    };
    let people: Vec<Vec<f32>> = (0..1_000)
        .map(|_| (0..128).map(|_| random()).collect())
        .collect();
    let mut set = FaceSet::new();
    // Face ids follow insertion order: remember each person's first face.
    let mut first_faces = std::collections::BTreeMap::new();
    let mut inserted = 0;
    for photo in 0..4_000_u64 {
        let detections = (0..2 + photo % 2)
            .map(|slot| {
                let person = (photo * 7 + slot * 13) % 1_000;
                inserted += 1;
                first_faces.entry(person).or_insert(inserted);
                let noisy = people[person as usize]
                    .iter()
                    .map(|v| v + 0.3 * random())
                    .collect();
                face(slot, Embedding::normalized(noisy).expect("non-zero"))
            })
            .collect();
        set.rescan(photo, Models::EMBEDDER_ID, detections);
    }
    for (&person, &face) in first_faces.iter().take(200) {
        set.apply(Correction::Assign { face, person })
            .expect("exists");
    }
    let start = Instant::now();
    let suggestions = set.recompute(Models::EMBEDDER_ID, &Thresholds::SFACE);
    println!(
        "recompute: {} faces in {:.0} ms ({} suggestions)",
        set.faces().count(),
        start.elapsed().as_secs_f64() * 1e3,
        suggestions.len()
    );
}

fn face(slot: u64, embedding: Embedding) -> Face {
    Face {
        bounds: Rect {
            x: 0.2 * slot as f32,
            y: 0.0,
            width: 0.1,
            height: 0.1,
        },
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

/// CPU time used so far by every process in this process's cgroup (v2).
fn cgroup_cpu() -> Option<Duration> {
    let cgroups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = cgroups.lines().find_map(|line| line.strip_prefix("0::"))?;
    let stat = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/cpu.stat")).ok()?;
    let micros = stat
        .lines()
        .find_map(|line| line.strip_prefix("usage_usec "))?
        .parse()
        .ok()?;
    Some(Duration::from_micros(micros))
}

fn resident_megabytes() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|value| {
                    value
                        .trim()
                        .trim_end_matches("kB")
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
        })
        .map_or(0, |kilobytes| kilobytes / 1024)
}
