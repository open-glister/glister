// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

#![forbid(unsafe_code)]

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
};

use glister_app::{
    data_dir, database_path, import,
    library::{LibraryLock, LockError},
    people, places,
    source::StoreSource,
};
use glister_library_store::LibraryStore;
use glister_media::ThumbnailCache;
use glister_ui_gtk::demo::DemoSource;

const USAGE: &str = "\
Usage: glister [--profile] [--models DIR] [--places FILE]
       glister --library-root DIR --import-shotwell PATH
       glister --demo [--profile]
       glister --people-scan [--models DIR]
       glister --people-stats
       glister --people-delete

  (no option)            Browse the library. When People is on, faces are
                         scanned in the background.
  --import-shotwell PATH Import the Shotwell database PATH, read-only, read
                         the new files, and exit. The files are adopted
                         where they are, and only read.
  --library-root DIR     The folder holding the library's files; set once,
                         with the first import.
  --demo                 Browse a synthetic library of 50,000 items.
  --people-scan          Turn People on, scan the photos for faces, print
                         counts and rates, and exit.
  --people-stats         Print People's counts and exit.
  --people-delete        Delete all face data, turn People off, and exit.
  --models DIR           The face and theme models (default
                         /usr/share/glister/models).
  --places FILE          The place index, which names where pictures were
                         taken (default /usr/share/glister/places.bin).
  --profile              Print startup and frame-timing landmarks to stderr.
  --help                 Show this help.";

/// A People command run instead of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeopleCommand {
    Scan,
    Stats,
    Delete,
}

/// The command line's options.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    demo: bool,
    profile: bool,
    help: bool,
    library_root: Option<PathBuf>,
    import_shotwell: Option<PathBuf>,
    people: Option<PeopleCommand>,
    models: Option<PathBuf>,
    places: Option<PathBuf>,
}

/// Paths may be any bytes, so the arguments are not required to be UTF-8.
fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut path = |option: &str| {
            args.next()
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .ok_or(format!("{option} needs a path"))
        };
        match arg.to_string_lossy().as_ref() {
            "--demo" => options.demo = true,
            "--profile" => options.profile = true,
            "-h" | "--help" => options.help = true,
            "--library-root" => options.library_root = Some(path("--library-root")?),
            "--import-shotwell" => options.import_shotwell = Some(path("--import-shotwell")?),
            "--models" => options.models = Some(path("--models")?),
            "--places" => options.places = Some(path("--places")?),
            command @ ("--people-scan" | "--people-stats" | "--people-delete") => {
                if options.people.is_some() {
                    return Err("give one --people command at a time".to_owned());
                }
                options.people = Some(match command {
                    "--people-scan" => PeopleCommand::Scan,
                    "--people-stats" => PeopleCommand::Stats,
                    _ => PeopleCommand::Delete,
                });
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    if options.people.is_some() && (options.demo || options.import_shotwell.is_some()) {
        return Err("--people commands work on the library alone".to_owned());
    }
    if options.models.is_some()
        && (options.demo
            || options.import_shotwell.is_some()
            || matches!(
                options.people,
                Some(PeopleCommand::Stats | PeopleCommand::Delete)
            ))
    {
        return Err("--models goes with browsing or --people-scan".to_owned());
    }
    if options.places.is_some()
        && (options.demo || options.import_shotwell.is_some() || options.people.is_some())
    {
        return Err("--places goes with browsing".to_owned());
    }
    if options.library_root.is_some() && options.import_shotwell.is_none() {
        return Err("--library-root goes with --import-shotwell".to_owned());
    }
    if options.demo && options.import_shotwell.is_some() {
        return Err("--demo browses a synthetic library: it imports nothing".to_owned());
    }
    Ok(options)
}

fn main() -> ExitCode {
    let options = match parse(std::env::args_os().skip(1)) {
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
    if options.demo {
        let source = Rc::new(DemoSource::new());
        glister_profiler::profile_mark!(origin, "demo library generation started");
        return glister_ui_gtk::run(source, None, None, origin).into();
    }
    let database = database_path(&data_dir());
    if let Some(shotwell) = &options.import_shotwell {
        let Some(_lock) = command_lock(&database) else {
            return ExitCode::FAILURE;
        };
        return import_shotwell(&database, options.library_root, shotwell);
    }
    if let Some(command) = options.people {
        // One stat, so that a missing library is reported rather than
        // created empty.
        if !database.is_file() {
            eprintln!(
                "glister: there is no library yet. Open Glister to import one, or run\n  \
                 glister --library-root DIR --import-shotwell PATH"
            );
            return ExitCode::from(2);
        }
        // Even reading the counts may migrate the database.
        let Some(_lock) = command_lock(&database) else {
            return ExitCode::FAILURE;
        };
        let done = match command {
            PeopleCommand::Scan => people::scan(&database, options.models),
            PeopleCommand::Stats => people::stats(&database),
            PeopleCommand::Delete => people::delete(&database),
        };
        return match done {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("glister: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // First of all: only the process holding it opens the library. Another
    // has it: its window comes up instead, and this process leaves.
    let lock = match LibraryLock::acquire(&database) {
        Ok(lock) => lock,
        Err(LockError::Held) => return glister_ui_gtk::activate_running().into(),
        Err(LockError::Failed(error)) => {
            eprintln!("glister: cannot lock the library: {error}");
            glister_ui_gtk::alert("Glister cannot open its library", &error);
            return ExitCode::FAILURE;
        }
    };
    // A first run creates the library, empty, here and once: the library,
    // People's changes and the face scanner each open it from a thread of
    // their own, and two connections cannot create one database at once.
    // The window then offers to import Shotwell's.
    if !database.is_file()
        && let Err(error) = LibraryStore::open(&database)
    {
        eprintln!("glister: cannot create the library: {error}");
        return ExitCode::FAILURE;
    }
    // Before any background job, at idle priority, can be the first to use
    // glycin: its loaders would all run idle, thumbnails included.
    glister_media::start_decoders();
    let source = Rc::new(StoreSource::open_locked(
        lock,
        database.clone(),
        ThumbnailCache::in_user_cache(),
        import::shotwell_databases(),
    ));
    source.use_places(
        options
            .places
            .unwrap_or_else(|| PathBuf::from(places::DEFAULT_PLACES)),
    );
    source.use_themes(
        options
            .models
            .as_deref()
            .unwrap_or(std::path::Path::new(people::DEFAULT_MODELS)),
    );
    let people = Rc::new(source.people(&database, options.models));
    glister_profiler::profile_mark!(origin, "library opening started");
    // The volume monitor starts only once the window lists the devices.
    let devices = Rc::new(glister_app::devices::VolumeDevices::default());
    let exit = glister_ui_gtk::run(source.clone(), Some(people.clone()), Some(devices), origin);
    // The application has quit, but its tasks still hold People, which is
    // never dropped: stop the face scanner here, storing what it found.
    people.stop_scanner();
    // Nor is the library source: stop a "Shrink…" under way, whose
    // `ffmpeg` would otherwise encode on for hours.
    source.stop_shrinking();
    // And the check for changed files, which stops between two files.
    source.stop_checking();
    // And the naming of places, which stops between two batches.
    source.stop_naming();
    source.stop_describing();
    exit.into()
}

/// The library's lock for a command run instead of the window; `None`,
/// said, when it cannot be taken: another Glister has the library open.
fn command_lock(database: &Path) -> Option<LibraryLock> {
    match LibraryLock::acquire(database) {
        Ok(lock) => Some(lock),
        Err(error) => {
            eprintln!("glister: {error}");
            None
        }
    }
}

fn import_shotwell(database: &Path, library_root: Option<PathBuf>, shotwell: &Path) -> ExitCode {
    let library_root = match library_root.map(std::path::absolute).transpose() {
        Ok(root) => root.map(|root| lexically_normalized(&root)),
        Err(error) => {
            eprintln!("glister: the library root: {error}");
            return ExitCode::from(2);
        }
    };
    let started = std::time::Instant::now();
    match import::import(database, library_root.as_deref(), shotwell) {
        Ok(summary) => {
            let merged = summary.merged;
            println!(
                "Imported from Shotwell in {:.0} ms: {} photos and {} videos read, {} outside \
                 the library root skipped; {} items added, {} updated, {} skipped as already \
                 in the library; {} events, {} tags.",
                started.elapsed().as_secs_f64() * 1000.0,
                summary.photos_read,
                summary.videos_read,
                summary.skipped_outside_root,
                merged.items_inserted,
                merged.items_updated,
                merged.items_path_taken,
                merged.events_inserted + merged.events_updated,
                summary.tags_read,
            );
        }
        Err(error) => {
            eprintln!("glister: the Shotwell import failed: {error}");
            return ExitCode::FAILURE;
        }
    }
    let started = std::time::Instant::now();
    match import::read_new_files(database) {
        Ok(files) => {
            let kept = files.kept;
            println!(
                "Read {} files in {:.1} s; {} not found, left to read later. Kept from \
                 Shotwell as your corrections, where the files say otherwise or nothing: \
                 {} capture times, {} places, {} titles, {} comments.",
                files.read,
                started.elapsed().as_secs_f64(),
                files.not_found,
                kept.capture_time,
                kept.location,
                kept.title,
                kept.comment,
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("glister: reading the files failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `path` without `.` and `..` components, as a shell resolves
/// `cd photos/../pictures`, so it compares with the paths Shotwell records.
fn lexically_normalized(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn options_are_parsed() {
        assert_eq!(
            parse(args(&["--demo", "--profile"])),
            Ok(Options {
                demo: true,
                profile: true,
                ..Options::default()
            })
        );
        assert_eq!(parse(args(&[])), Ok(Options::default()));
        assert_eq!(
            parse(args(&[
                "--library-root",
                "/photos",
                "--import-shotwell",
                "photo.db"
            ])),
            Ok(Options {
                library_root: Some(PathBuf::from("/photos")),
                import_shotwell: Some(PathBuf::from("photo.db")),
                ..Options::default()
            })
        );
        assert_eq!(
            parse(args(&["--people-scan", "--models", "models"])),
            Ok(Options {
                people: Some(PeopleCommand::Scan),
                models: Some(PathBuf::from("models")),
                ..Options::default()
            })
        );
        assert_eq!(
            parse(args(&["--places", "places.bin"])),
            Ok(Options {
                places: Some(PathBuf::from("places.bin")),
                ..Options::default()
            })
        );
        assert!(parse(args(&["--places"])).is_err());
        assert!(parse(args(&["--demo", "--places", "places.bin"])).is_err());
        assert!(parse(args(&["--people-scan", "--places", "places.bin"])).is_err());
        assert!(parse(args(&["--people-scan", "--people-delete"])).is_err());
        assert!(parse(args(&["--people-stats", "--models", "models"])).is_err());
        assert!(parse(args(&["--people-stats", "--demo"])).is_err());
        assert!(parse(args(&["--frobnicate"])).is_err());
        assert!(parse(args(&["--import-shotwell"])).is_err());
        assert!(parse(args(&["--library-root", "/photos"])).is_err());
        let not_utf8: OsString =
            std::os::unix::ffi::OsStringExt::from_vec(b"/photos/\xff".to_vec());
        assert_eq!(
            parse([
                "--library-root".into(),
                not_utf8.clone(),
                "--import-shotwell".into(),
                "photo.db".into()
            ])
            .map(|options| options.library_root),
            Ok(Some(PathBuf::from(not_utf8)))
        );
    }

    #[test]
    fn the_library_root_is_normalized() {
        assert_eq!(
            lexically_normalized(Path::new("/home/me/./work/../Pictures")),
            Path::new("/home/me/Pictures")
        );
    }
}
