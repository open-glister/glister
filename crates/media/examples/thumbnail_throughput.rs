// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Measures thumbnail throughput on the synthetic library:
//!
//! ```sh
//! cargo xtask test-library
//! cargo run --release -p glister-media --example thumbnail_throughput -- \
//!     [--library test-library] [--limit N] [--renderers N] [--size PX]
//! ```
//!
//! `--limit N` samples about N items evenly across the library. Pass 1 renders every photo and video into an empty cache (cold); pass 2
//! reads them all back (warm). Never point it at a real library.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use glister_media::{MediaKind, PoolConfig, ThumbnailCache, ThumbnailPool};

/// Requests in flight: enough to keep every worker busy, far below the
/// queue capacity.
const IN_FLIGHT: usize = 256;

fn main() {
    let mut library = PathBuf::from("test-library");
    let mut limit = usize::MAX;
    let mut config = PoolConfig::default();
    let mut size = glister_media::THUMBNAIL_SHORT_EDGE;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().expect("option value");
        match arg.as_str() {
            "--library" => library = PathBuf::from(value()),
            "--limit" => limit = value().parse().expect("--limit N"),
            "--renderers" => config.renderers = value().parse().expect("--renderers N"),
            "--size" => size = value().parse().expect("--size PX"),
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    assert!(
        library.join(".glister-test-library").is_file(),
        "{} is not a synthetic test library",
        library.display()
    );

    let mut items = Vec::new();
    collect(&library, &mut items);
    items.sort_by(|a, b| a.0.cmp(&b.0));
    // An even sample across the years, not just the oldest (smallest) items.
    let step = items.len().div_ceil(limit.max(1)).max(1);
    let items: Vec<_> = items.into_iter().step_by(step).collect();
    let cache_dir = tempfile::tempdir().expect("temporary cache");
    let cache = ThumbnailCache::new(cache_dir.path().to_path_buf());
    println!(
        "{} items, {} renderers, {} readers, request size {size} px",
        items.len(),
        config.renderers,
        config.readers
    );

    for pass in ["cold", "warm"] {
        let started = Instant::now();
        let (errors, pixels) = run(&cache, config, &items, size);
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "{pass}: {:.1} s, {:.0} thumbnails/s, {errors} errors, {:.1} Mpx delivered",
            seconds,
            items.len() as f64 / seconds,
            pixels as f64 / 1e6
        );
    }

    let (mut files, mut bytes) = (0_u64, 0_u64);
    let mut stack = vec![cache_dir.path().to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(directory).expect("read cache").flatten() {
            let metadata = entry.metadata().expect("cache entry");
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                files += 1;
                bytes += metadata.len();
            }
        }
    }
    println!(
        "cache: {files} files, {:.1} MB, {:.1} KB each",
        bytes as f64 / 1e6,
        bytes as f64 / 1e3 / files.max(1) as f64
    );
}

fn collect(directory: &Path, items: &mut Vec<(PathBuf, MediaKind)>) {
    for entry in std::fs::read_dir(directory)
        .expect("read library")
        .flatten()
    {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, items);
            continue;
        }
        let kind = match path.extension().and_then(|extension| extension.to_str()) {
            Some("jpg" | "png" | "tif") => MediaKind::Photo,
            Some("mp4") => MediaKind::Video,
            _ => continue,
        };
        items.push((path, kind));
    }
}

/// Feeds `items` through a fresh pool, `IN_FLIGHT` at a time.
fn run(
    cache: &ThumbnailCache,
    config: PoolConfig,
    items: &[(PathBuf, MediaKind)],
    size: u32,
) -> (usize, u64) {
    let (pool, results) = ThumbnailPool::new(cache.clone(), config);
    let mut tickets = HashMap::new();
    let mut pending = items.iter();
    let (mut errors, mut pixels) = (0, 0_u64);
    loop {
        while tickets.len() < IN_FLIGHT
            && let Some((path, kind)) = pending.next()
        {
            let key = path.to_string_lossy().into_owned();
            tickets.insert(key.clone(), pool.request(key, path, *kind, size));
        }
        if tickets.is_empty() {
            break;
        }
        let result = results.recv_blocking().expect("pool alive");
        tickets.remove(&result.key);
        match result.outcome {
            Ok(image) => pixels += u64::from(image.width) * u64::from(image.height),
            Err(error) => {
                errors += 1;
                eprintln!("{}: {error}", result.key);
            }
        }
    }
    (errors, pixels)
}
