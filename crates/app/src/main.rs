// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

#![forbid(unsafe_code)]

use std::{process::ExitCode, rc::Rc};

use glister_ui_gtk::demo::DemoSource;

const USAGE: &str = "\
Usage: glister [--demo] [--profile]

  --demo     Browse a synthetic library of 50,000 items.
  --profile  Print startup and frame-timing landmarks to stderr.
  --help     Show this help.";

/// The command line's options.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    demo: bool,
    profile: bool,
    help: bool,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut options = Options::default();
    for arg in args {
        match arg.as_str() {
            "--demo" => options.demo = true,
            "--profile" => options.profile = true,
            "-h" | "--help" => options.help = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("glister: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if options.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if options.profile {
        glister_profiler::enable();
    }
    let origin = glister_profiler::ProfileScope::start();
    glister_profiler::profile_mark!(origin, "main() entered");
    if !options.demo {
        eprintln!(
            "glister: the library is not wired to the interface yet; \
             run `glister --demo` to browse a synthetic library."
        );
        return ExitCode::from(2);
    }
    let source = Rc::new(DemoSource::new());
    glister_profiler::profile_mark!(origin, "demo library generation started");
    glister_ui_gtk::run(source, origin).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn options_are_parsed() {
        assert_eq!(
            parse(args(&["--demo", "--profile"])),
            Ok(Options {
                demo: true,
                profile: true,
                help: false
            })
        );
        assert_eq!(parse(args(&[])), Ok(Options::default()));
        assert!(parse(args(&["--frobnicate"])).is_err());
    }
}
