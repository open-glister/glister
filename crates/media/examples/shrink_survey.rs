// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tries shrinking each picture named on standard input (one path per
//! line) and counts the outcomes by reason. The originals are only read;
//! every result goes to a temporary folder and is deleted. Prints counts
//! only, never a path.
//!
//! ```sh
//! cargo run --release -p glister-media --example shrink_survey -- lossless|jxl|jpeg LONG_EDGE QUALITY < paths
//! ```

use std::{collections::BTreeMap, io::BufRead, path::Path, sync::atomic::AtomicBool};

use glister_media::shrink::{Encoding, Kept, Request, shrink};

/// `reason` with its numbers replaced, so that like outcomes count together.
fn class(reason: &str) -> String {
    let mut class = String::new();
    let mut in_number = false;
    for character in reason.chars() {
        if character.is_ascii_digit() || (in_number && character == '.') {
            if !in_number {
                class.push('N');
            }
            in_number = true;
        } else {
            in_number = false;
            class.push(character);
        }
    }
    class
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let encoding = match arguments.next().as_deref() {
        Some("lossless") => Encoding::JpegXlLossless,
        Some("jxl") => Encoding::JpegXl,
        Some("jpeg") => Encoding::Jpeg,
        _ => {
            eprintln!("usage: shrink_survey lossless|jxl|jpeg LONG_EDGE QUALITY < paths");
            std::process::exit(2);
        }
    };
    let long_edge = arguments
        .next()
        .and_then(|edge| edge.parse().ok())
        .unwrap_or(4096);
    let quality = arguments
        .next()
        .and_then(|quality| quality.parse().ok())
        .unwrap_or(90);
    let work = tempfile::tempdir().expect("temporary folder");
    let cancel = AtomicBool::new(false);
    let mut counts: BTreeMap<String, (usize, u64, u64)> = BTreeMap::new();
    let mut done = 0;
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("a path");
        let extension = Path::new(&line)
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let request = Request {
            source: Path::new(&line),
            encoding,
            long_edge,
            quality,
            work_dir: work.path(),
            cancel: &cancel,
            threads: 8,
        };
        let (outcome, before, after) = match shrink(&request) {
            Ok(shrunk) => ("shrunk".to_owned(), shrunk.original_size, shrunk.size),
            Err(Kept::TooSmall { original, result }) => {
                ("kept: saves too little".to_owned(), original, result)
            }
            Err(kept) => (class(&kept.to_string()), 0, 0),
        };
        let count = counts.entry(format!("{extension}: {outcome}")).or_default();
        count.0 += 1;
        count.1 += before;
        count.2 += after;
        done += 1;
        if done % 10 == 0 {
            eprintln!("{done} done");
        }
    }
    for (outcome, (count, before, after)) in counts {
        println!(
            "{count:5}  {outcome}  ({} MB -> {} MB)",
            before / 1_000_000,
            after / 1_000_000
        );
    }
}
