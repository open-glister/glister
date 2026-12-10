// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Times loading the place index, looking places up and finding them by
//! name.
//!
//! `cargo xtask fetch-places`, then
//! `cargo run --release -p glister-places --example places_timing [-- INDEX]`
//! (default `places/places.bin`). Budgets: load under 50 ms, a lookup well
//! under 1 ms, a search by name well under a frame. Loads are warm: the file
//! is in the page cache after the first.

use std::hint::black_box;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use glister_places::Places;

const LOADS: usize = 50;
/// Lookups per set: the reference library's 52,000 items.
const LOOKUPS: usize = 52_000;
/// Searches by name per text typed.
const SEARCHES: usize = 200;

fn main() -> ExitCode {
    let path = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../places/places.bin"),
        PathBuf::from,
    );
    let size = std::fs::metadata(&path).map(|metadata| metadata.len());
    let mut loads = Vec::with_capacity(LOADS);
    let mut places = None;
    for _ in 0..LOADS {
        let start = Instant::now();
        match Places::load(&path) {
            Ok(loaded) => places = Some(black_box(loaded)),
            Err(error) => {
                eprintln!(
                    "{}: {error} (run `cargo xtask fetch-places`)",
                    path.display()
                );
                return ExitCode::FAILURE;
            }
        }
        loads.push(start.elapsed());
    }
    let places = places.expect("loaded at least once");
    println!(
        "index: {} places, {} bytes",
        places.len(),
        size.unwrap_or_default()
    );
    report("load", &mut loads);

    let mut random = xorshift(0x9E37_79B9_7F4A_7C15);
    let globe = (0..LOOKUPS)
        .map(|_| {
            let latitude = (random() * 2.0 - 1.0).asin().to_degrees();
            (latitude, random() * 360.0 - 180.0)
        })
        .collect();
    let europe = (0..LOOKUPS)
        .map(|_| (35.0 + random() * 35.0, -10.0 + random() * 50.0))
        .collect();
    let sets: [(&str, Vec<(f64, f64)>); 2] = [
        ("uniform over the globe", globe),
        ("Europe, 35-70 N, 10 W-40 E", europe),
    ];
    for (name, positions) in sets {
        let mut found = 0;
        let mut times = Vec::with_capacity(LOOKUPS);
        let total = Instant::now();
        for &(latitude, longitude) in &positions {
            let start = Instant::now();
            found += usize::from(black_box(places.nearest(latitude, longitude)).is_some());
            times.push(start.elapsed());
        }
        let total = total.elapsed();
        println!(
            "{name}: {LOOKUPS} lookups in {:.1} ms, {:.0} % named",
            total.as_secs_f64() * 1e3,
            found as f64 * 100.0 / LOOKUPS as f64
        );
        report("  lookup", &mut times);
    }

    // By name: the first search sorts the names, then each is a binary
    // search. Every match is read, as the library does to put the places
    // it already uses first.
    let start = Instant::now();
    black_box(places.named("a").count());
    println!("first search by name: {:?}", start.elapsed());
    for typed in ["s", "sa", "saint", "saint-étienne", "p", "par", "paris"] {
        let mut times = Vec::with_capacity(SEARCHES);
        let mut found = 0;
        for _ in 0..SEARCHES {
            let start = Instant::now();
            found = black_box(places.named(typed).count());
            times.push(start.elapsed());
        }
        report(&format!("  {typed:?}, {found} places"), &mut times);
    }
    ExitCode::SUCCESS
}

fn report(label: &str, times: &mut [Duration]) {
    times.sort();
    let at = |fraction: f64| times[((times.len() - 1) as f64 * fraction) as usize];
    println!(
        "{label}: min {:?}, median {:?}, p99 {:?}, max {:?}",
        at(0.0),
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

/// Uniform numbers in [0, 1) from a fixed seed.
fn xorshift(mut state: u64) -> impl FnMut() -> f64 {
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1_u64 << 53) as f64
    }
}
