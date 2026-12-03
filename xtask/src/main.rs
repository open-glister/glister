// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Glister workspace automation, invoked as `cargo xtask <command>` via the
//! alias in `.cargo/config.toml`.
//!
//! Commands:
//!
//! - `test-library [--count N] [--out DIR]` — generate the deterministic
//!   synthetic library (default 50,000 photos into `test-library/`).

mod test_library;

use std::process::ExitCode;

/// Usage text for bad invocations and `--help`.
const USAGE: &str = "\
Usage: cargo xtask <command>

Commands:
  test-library [--count N] [--out DIR]
                 Generate the synthetic library: N photos (default 50000)
                 plus 4 % videos, into DIR (default test-library/)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        eprintln!("xtask: a command is required\n\n{USAGE}");
        return ExitCode::FAILURE;
    };

    let result = match command.as_str() {
        "test-library" => test_library::run(rest),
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
