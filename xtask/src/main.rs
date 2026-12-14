// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Glister workspace automation, invoked as `cargo xtask <command>` via the
//! alias in `.cargo/config.toml`.
//!
//! Commands:
//!
//! - `test-library [--count N] [--out DIR]` — generate the deterministic
//!   synthetic library (default 50,000 photos into `test-library/`).
//! - `synthetic-shotwell [--library DIR] [--out FILE]` — write the Shotwell
//!   database of a generated library (default into its `.shotwell/`).
//! - `fetch-models` — download the pinned face models into `models/` and
//!   the public-domain face test photos into `test-images/faces/`.
//! - `fetch-places` — download the pinned GeoNames files into `places/` and
//!   build the place index `places/places.bin`.
//! - `fetch-outline` — download the pinned Natural Earth land files into
//!   `places/` and write the outlines built into `glister-places`.
//! - `fetch-map` — download the pinned Natural Earth files the map draws
//!   into `places/` and pack them into `places/map.bin`.
//! - `crate-notices FILE` — write the licences and notices of the Rust
//!   crates built into the executables, for the package.

mod crate_notices;
#[cfg(test)]
mod end_to_end;
mod fetch_map;
mod fetch_models;
mod fetch_outline;
mod fetch_places;
mod synthetic_shotwell;
mod test_library;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Usage text for bad invocations and `--help`.
const USAGE: &str = "\
Usage: cargo xtask <command>

Commands:
  test-library [--count N] [--out DIR]
                 Generate the synthetic library: N photos (default 50000)
                 plus 4 % videos, into DIR (default test-library/)
  synthetic-shotwell [--library DIR] [--out FILE]
                 Write the Shotwell database of the library at DIR (default
                 test-library/) to FILE (default DIR/.shotwell/photo.db)
  fetch-models   Download the face models (models/) and face test photos
                 (test-images/faces/), checking their SHA-256
  fetch-places   Download the GeoNames files (places/), checking their
                 SHA-256, and build the place index places/places.bin
  fetch-outline  Download the Natural Earth land files (places/), checking
                 their SHA-256, and write the outlines that
                 glister-places is built with (already in the repository)
  fetch-map      Download the Natural Earth files the map draws (places/),
                 checking their SHA-256, and pack them into places/map.bin
  crate-notices FILE
                 Write the licences and notices of the Rust crates built
                 into the executables to FILE, for the package";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        eprintln!("xtask: a command is required\n\n{USAGE}");
        return ExitCode::FAILURE;
    };

    let result = match command.as_str() {
        "test-library" => test_library::run(rest),
        "synthetic-shotwell" => synthetic_shotwell::run(rest),
        "fetch-models" if rest.is_empty() => fetch_models::run(),
        "fetch-places" if rest.is_empty() => fetch_places::run(),
        "fetch-outline" if rest.is_empty() => fetch_outline::run(),
        "fetch-map" if rest.is_empty() => fetch_map::run(),
        "crate-notices" => crate_notices::run(rest),
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The repository root, where generated and downloaded data lives.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
}
