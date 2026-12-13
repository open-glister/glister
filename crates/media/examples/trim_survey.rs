// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Tries trimming each video named on standard input (one path per line)
//! to its middle third and counts the outcomes by reason. The originals
//! are only read; every result goes to a temporary folder and is deleted.
//! Prints counts only, never a path.
//!
//! ```sh
//! cargo run --release -p glister-media --example trim_survey < paths
//! ```

use std::{collections::BTreeMap, io::BufRead, path::Path, sync::atomic::AtomicBool};

use glister_domain::VideoRescaling;
use glister_media::video_edit::{Edit, edit};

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
    let work = tempfile::tempdir().expect("temporary folder");
    let cancel = AtomicBool::new(false);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("a path");
        let source = Path::new(&line);
        let extension = source
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let outcome = match glister_media::read_video_metadata(source)
            .ok()
            .and_then(|video| video.duration)
        {
            None => "no duration read".to_owned(),
            Some(duration) => {
                let trim = Edit::Trim {
                    kept: duration / 3..duration * 2 / 3,
                    rescaling: VideoRescaling::default(),
                };
                match edit(source, &trim, work.path(), &cancel) {
                    Ok(_) => "trimmed".to_owned(),
                    Err(kept) => class(&kept.to_string()),
                }
            }
        };
        *counts.entry(format!("{extension}: {outcome}")).or_default() += 1;
    }
    for (outcome, count) in counts {
        println!("{count:>6}  {outcome}");
    }
}
