// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The scanner's supervision with stand-in workers (shell scripts speaking
//! the worker protocol), and end to end with the real worker on the public
//! test photos (ignored by default: needs `cargo xtask fetch-models`).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glister_domain::{CaptureFacts, MediaItem, MediaKind, Orientation, PixelSize, RelativePath};
use glister_face_scanner::{Outcome, ScanConfig, ScanError, ScanState, Scanner, WORKER_NAME, scan};
use glister_faces::embed::Embedding;
use glister_faces::geometry::{Point, Rect};
use glister_faces::people::{Correction, Thresholds};
use glister_faces::quality::Quality;
use glister_faces::{Face, Models};
use glister_library_store::LibraryStore;

fn photo(path: &str) -> MediaItem {
    MediaItem {
        kind: MediaKind::Photo,
        path: RelativePath::new(path).expect("relative path"),
        file_size: 1,
        mime_type: "image/jpeg".to_owned(),
        captured: None,
        imported_at_unix: 0,
        import_batch: 0,
        pixel_size: PixelSize::new(4000, 3000),
        orientation: Orientation::Normal,
        video_duration: None,
        favourite: false,
        hidden: false,
        trashed_at_unix: None,
        title: None,
        comment: None,
        event: None,
        facts: CaptureFacts::default(),
    }
}

/// A library at `folder/library.db` whose root is `root`, holding `files`.
fn library(folder: &Path, root: &Path, files: &[&str], enabled: bool) -> PathBuf {
    let database = folder.join("library.db");
    let mut store = LibraryStore::open(&database).expect("store");
    store.set_library_root(root).expect("root");
    let items: Vec<MediaItem> = files.iter().map(|file| photo(file)).collect();
    store.insert_items(&items).expect("insert");
    store.set_people_enabled(enabled).expect("setting");
    database
}

/// The answer of a worker that finds no face: reads requests and answers
/// each `analyze` with an empty `faces`.
const NO_FACES: &str = r#"
while read -r line; do
    case "$line" in
        *'"analyze"'*)
            id=$(printf '%s' "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
            printf '{"faces":{"id":%s,"faces":[]}}\n' "$id" ;;
    esac
done
"#;

/// A stand-in worker: says it is ready with SFace, runs `crash` (shell),
/// then answers as [`NO_FACES`].
fn fake_worker(folder: &Path, crash: &str) -> PathBuf {
    let path = folder.join("fake-worker");
    let script = format!(
        "#!/bin/sh\n\
         printf '{{\"ready\":{{\"detector\":\"d\",\"embedder\":\"{}\",\"threads\":2}}}}\\n'\n\
         {crash}\n{NO_FACES}",
        Models::EMBEDDER_ID
    );
    std::fs::write(&path, script).expect("script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// [`fake_worker`] answering each photo `delay` (a shell `sleep`) after
/// it is asked, and adding a line to `answered` once it has answered.
fn slow_worker(folder: &Path, delay: &str, answered: &Path) -> PathBuf {
    let worker = fake_worker(folder, "");
    let answer = r#"printf '{"faces":{"id":%s,"faces":[]}}\n' "$id" ;;"#;
    let script = std::fs::read_to_string(&worker).expect("script");
    assert!(script.contains(answer), "the answer to slow down");
    let slow = format!(
        r#"sleep {delay}; printf '{{"faces":{{"id":%s,"faces":[]}}}}\n' "$id"; echo >> '{}' ;;"#,
        answered.display()
    );
    std::fs::write(&worker, script.replace(answer, &slow)).expect("script");
    worker
}

/// Waits until the file at `path` holds `lines` lines, which a fake
/// worker writes as it goes; panics after ten seconds.
fn wait_for_lines(path: &Path, lines: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(path).map_or(0, |text| text.lines().count()) < lines {
        assert!(
            Instant::now() < deadline,
            "{} holds fewer than {lines} lines",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn config(database: PathBuf, worker: PathBuf) -> ScanConfig {
    ScanConfig {
        database,
        worker,
        models: PathBuf::from("/nonexistent"),
        threads: None,
        on_battery: || false,
    }
}

const FILES: [&str; 5] = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"];

#[test]
fn nothing_starts_while_people_is_off() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, false);
    // A worker that does not exist would fail to spawn.
    let report = scan(&config(database, folder.path().join("missing")), |_| {}).expect("scan");
    assert_eq!(report.outcome, Outcome::Off);
}

#[test]
fn no_worker_starts_when_nothing_is_left_to_scan() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &[], true);
    // A worker that does not exist would fail to spawn.
    let report = scan(&config(database, folder.path().join("missing")), |_| {}).expect("scan");
    assert_eq!(report.outcome, Outcome::Finished);
}

#[test]
fn every_photo_is_scanned_and_recorded() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    let worker = fake_worker(folder.path(), "");
    let mut calls = 0;

    let report = scan(&config(database.clone(), worker), |_| calls += 1).expect("scan");

    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!((report.progress.total, report.progress.scanned), (5, 5));
    assert!(calls >= 2, "progress at the start and the end");
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(store.unscanned_photos(Models::EMBEDDER_ID), Ok(Vec::new()));
}

#[test]
fn nothing_is_analysed_on_battery() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    let answered = folder.path().join("answered");
    let worker = slow_worker(folder.path(), "0", &answered);
    let config = ScanConfig {
        on_battery: || true,
        ..config(database.clone(), worker)
    };

    // Paused before anything is asked of the worker.
    let (sender, paused) = std::sync::mpsc::channel();
    let scanner = Scanner::start(config, move |state| {
        if let ScanState::Scanning(progress) = state
            && progress.paused
        {
            let _ = sender.send(progress.total);
        }
    });
    assert_eq!(
        paused.recv_timeout(Duration::from_secs(10)),
        Ok(5),
        "paused"
    );
    drop(scanner);
    // The worker answers every request it was sent before it exits.
    assert!(!answered.exists(), "nothing asked of the worker");

    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(
        store.unscanned_photos(Models::EMBEDDER_ID).map(|p| p.len()),
        Ok(5)
    );
}

#[test]
fn the_worker_follows_the_background_setting_while_it_scans() {
    use glister_domain::BackgroundUsage;
    let folder = tempfile::tempdir().expect("folder");
    let files: Vec<String> = (0..16).map(|index| format!("{index}.jpg")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let database = library(folder.path(), folder.path(), &files, true);
    LibraryStore::open(&database)
        .and_then(|mut store| store.set_background_usage(BackgroundUsage::Innocuous))
        .expect("setting");
    // Logs its arguments, then answers each photo half a second later.
    let log = folder.path().join("arguments");
    let worker = fake_worker(
        folder.path(),
        &format!("echo \"$@\" >> '{}'", log.display()),
    );
    let slow = std::fs::read_to_string(&worker).expect("script").replace(
        "        *'\"analyze\"'*)\n",
        "        *'\"analyze\"'*)\n            sleep 0.5\n",
    );
    std::fs::write(&worker, slow).expect("script");

    let scanning = {
        let config = config(database.clone(), worker);
        std::thread::spawn(move || scan(&config, |_| {}).expect("scan"))
    };
    // Changed once the worker started, while it scans.
    wait_for_lines(&log, 1);
    LibraryStore::open(&database)
        .and_then(|mut store| store.set_background_usage(BackgroundUsage::Aggressive))
        .expect("setting");
    let report = scanning.join().expect("scan thread");

    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!(report.progress.scanned, 16);
    let started: Vec<String> = std::fs::read_to_string(&log)
        .expect("log")
        .lines()
        .map(|line| line.split("--threads ").nth(1).unwrap_or("").to_owned())
        .collect();
    let (innocuous, aggressive) = (
        BackgroundUsage::Innocuous.threads_here(),
        BackgroundUsage::Aggressive.threads_here(),
    );
    if innocuous == aggressive {
        assert_eq!(started, [innocuous.to_string()]);
    } else {
        assert_eq!(started, [innocuous.to_string(), aggressive.to_string()]);
    }
}

#[test]
fn a_worker_that_dies_once_is_replaced() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    let marker = folder.path().join("crashed-once");
    let crash = format!(
        "if [ ! -e '{0}' ]; then touch '{0}'; read -r line; exit 3; fi",
        marker.display()
    );
    let worker = fake_worker(folder.path(), &crash);

    let report = scan(&config(database.clone(), worker), |_| {}).expect("scan");

    assert!(marker.exists());
    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!(report.progress.scanned, 5);
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(store.unscanned_photos(Models::EMBEDDER_ID), Ok(Vec::new()));
}

#[test]
fn a_worker_that_always_dies_stops_the_scan_and_blames_no_photo() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    let worker = fake_worker(folder.path(), "read -r line; exit 3");

    let result = scan(&config(database.clone(), worker), |_| {});

    assert!(
        matches!(result, Err(ScanError::WorkerCrashed(Some(status))) if status.code() == Some(3)),
        "{result:?}"
    );
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(
        store.unscanned_photos(Models::EMBEDDER_ID).map(|p| p.len()),
        Ok(5)
    );
    assert_eq!(
        store
            .face_stats(Models::EMBEDDER_ID)
            .map(|stats| stats.failed_photos),
        Ok(0)
    );
}

/// Issue #55: one photo that kills the worker no longer stops every scan.
#[test]
fn a_photo_that_kills_the_worker_twice_is_skipped() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    // Dies on reading the request for `/c.jpg`, sent as bytes.
    let worker = fake_worker(folder.path(), "");
    let script = std::fs::read_to_string(&worker).expect("script").replace(
        "    case \"$line\" in\n",
        "    case \"$line\" in\n        *'47,99,46,106,112,103]'*) exit 3 ;;\n",
    );
    std::fs::write(&worker, script).expect("script");
    let config = config(database.clone(), worker);

    let report = scan(&config, |_| {}).expect("scan");

    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!((report.progress.scanned, report.progress.skipped), (4, 1));
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(store.unscanned_photos(Models::EMBEDDER_ID), Ok(Vec::new()));
    let stats = store.face_stats(Models::EMBEDDER_ID).expect("stats");
    assert_eq!((stats.scanned_photos, stats.failed_photos), (4, 1));
    // Later scans leave it alone.
    let again = scan(&config, |_| {}).expect("scan");
    assert_eq!(
        (again.outcome, again.progress.total),
        (Outcome::Finished, 0)
    );
}

/// What a stand-in worker answers to every `embed` request.
fn embedded_face() -> Face {
    let bounds = Rect {
        x: 0.25,
        y: 0.25,
        width: 0.25,
        height: 0.25,
    };
    Face {
        bounds,
        landmarks: [Point { x: 0.3, y: 0.3 }; 5],
        score: 0.9,
        quality: Quality {
            size: 200.0,
            sharpness: 300.0,
            frontality: 0.9,
        },
        embedding: Embedding::from_stored((0..128).map(|i| (i as f32).sin()).collect()),
    }
}

/// Issue #57: a box the user drew is embedded by the worker.
#[test]
fn a_drawn_box_is_embedded_after_its_photo_is_scanned() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES[..1], true);
    let mut store = LibraryStore::open(&database).expect("store");
    let photo = store.unscanned_photos(Models::EMBEDDER_ID).expect("list")[0].id;
    let face = store
        .draw_face(photo, embedded_face().bounds)
        .expect("draw");
    let worker = fake_worker(folder.path(), "");
    let answer = serde_json::to_string(&embedded_face()).expect("serialisable");
    let script = std::fs::read_to_string(&worker).expect("script").replace(
        "    case \"$line\" in\n",
        &format!(
            "    case \"$line\" in\n        *'\"embed\"'*)\n            \
             id=$(printf '%s' \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n            \
             printf '{{\"embedded\":{{\"id\":%s,\"face\":%s}}}}\\n' \"$id\" '{answer}' ;;\n"
        ),
    );
    std::fs::write(&worker, script).expect("script");

    let report = scan(&config(database.clone(), worker), |_| {}).expect("scan");

    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!((report.progress.scanned, report.progress.embedded), (1, 1));
    let set = store.face_set().expect("faces");
    let stored = set.face(face).expect("the drawn face");
    assert_eq!(stored.bounds, embedded_face().bounds);
    assert_eq!(
        stored
            .analysis_by(Models::EMBEDDER_ID)
            .map(|face| face.score),
        Some(0.9)
    );
    assert_eq!(store.unembedded_faces(Models::EMBEDDER_ID), Ok(Vec::new()));
}

/// Issue #58: a drawn box the worker cannot embed stays, and is tried
/// again by the next scan.
#[test]
fn a_drawn_box_the_worker_cannot_embed_stays() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES[..1], true);
    let mut store = LibraryStore::open(&database).expect("store");
    let photo = store.unscanned_photos(Models::EMBEDDER_ID).expect("list")[0].id;
    let bounds = embedded_face().bounds;
    let face = store.draw_face(photo, bounds).expect("draw");
    let tried = folder.path().join("embeds-tried");
    let worker = fake_worker(folder.path(), "");
    let script = std::fs::read_to_string(&worker).expect("script").replace(
        "    case \"$line\" in\n",
        &format!(
            "    case \"$line\" in\n        *'\"embed\"'*)\n            \
             echo >> '{}'\n            \
             id=$(printf '%s' \"$line\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n            \
             printf '{{\"failed\":{{\"id\":%s,\"error\":\"no face\"}}}}\\n' \"$id\" ;;\n",
            tried.display()
        ),
    );
    std::fs::write(&worker, script).expect("script");
    let config = config(database.clone(), worker);

    for scan_number in 1..=2 {
        let report = scan(&config, |_| {}).expect("scan");

        assert_eq!(report.outcome, Outcome::Finished);
        assert_eq!(report.progress.embedded, 0);
        let tries = std::fs::read_to_string(&tried)
            .expect("tries")
            .lines()
            .count();
        assert_eq!(tries, scan_number);
        let set = store.face_set().expect("faces");
        assert_eq!(set.face(face).map(|face| face.bounds), Some(bounds));
        let listed = store.item_faces(photo).expect("faces");
        assert_eq!(
            listed
                .iter()
                .map(|face| (face.face.face, face.face.bounds))
                .collect::<Vec<_>>(),
            [(face, bounds)]
        );
    }
}

#[test]
fn a_running_scanner_scans_again_on_request() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, false);
    let worker = fake_worker(folder.path(), "");
    let (sender, states) = std::sync::mpsc::channel();
    let wait = std::time::Duration::from_secs(10);

    let scanner = Scanner::start(config(database.clone(), worker), move |state| {
        let _ = sender.send(state);
    });
    assert_eq!(
        states.recv_timeout(wait),
        Ok(ScanState::Idle),
        "People is off"
    );
    LibraryStore::open(&database)
        .expect("store")
        .set_people_enabled(true)
        .expect("on");
    scanner.rescan();

    let last = loop {
        match states.recv_timeout(wait).expect("a state") {
            ScanState::Scanning(progress) => assert_eq!(progress.total, 5),
            other => break other,
        }
    };
    assert_eq!(last, ScanState::Idle);
    drop(scanner);
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(store.unscanned_photos(Models::EMBEDDER_ID), Ok(Vec::new()));
}

#[test]
fn a_worker_that_cannot_start_is_reported() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    let worker = folder.path().join("failing-worker");
    std::fs::write(&worker, "#!/bin/sh\nexit 1\n").expect("script");
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let result = scan(&config(database, worker), |_| {});

    assert!(
        matches!(result, Err(ScanError::WorkerFailedToStart(_))),
        "{result:?}"
    );
}

#[test]
fn dropping_the_scanner_stops_the_worker_and_keeps_what_it_found() {
    let folder = tempfile::tempdir().expect("folder");
    let files: Vec<String> = (0..40).map(|i| format!("{i}.jpg")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let database = library(folder.path(), folder.path(), &files, true);
    let exited = folder.path().join("worker-exited");
    let answered = folder.path().join("answered");
    // A slow worker that notes when its input closes.
    let worker = slow_worker(folder.path(), "0.05", &answered);
    let script = std::fs::read_to_string(&worker).expect("script")
        + &format!("touch '{}'\n", exited.display());
    std::fs::write(&worker, script).expect("script");
    let (sender, scanned) = std::sync::mpsc::channel();

    let scanner = Scanner::start(config(database.clone(), worker), move |state| {
        if let ScanState::Scanning(progress) = state {
            let _ = sender.send(progress.scanned);
        }
    });
    assert_eq!(
        scanned.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(0),
        "started"
    );
    wait_for_lines(&answered, 3);
    let stopping = std::time::Instant::now();
    drop(scanner);

    assert!(stopping.elapsed() < std::time::Duration::from_secs(2));
    assert!(exited.exists(), "the worker exited");
    let store = LibraryStore::open(&database).expect("store");
    let left = store
        .unscanned_photos(Models::EMBEDDER_ID)
        .expect("list")
        .len();
    assert!(0 < left && left < 40, "{left} photos left");
}

#[test]
fn stopping_waits_at_most_the_time_given_then_finishes_on_its_own() {
    let folder = tempfile::tempdir().expect("folder");
    let database = library(folder.path(), folder.path(), &FILES, true);
    // Each answer takes half a second, so the photos in progress take
    // longer to finish than the first stop waits.
    let answered = folder.path().join("answered");
    let worker = slow_worker(folder.path(), "0.5", &answered);
    let (sender, started) = std::sync::mpsc::channel();
    let scanner = Scanner::start(config(database.clone(), worker), move |state| {
        let _ = sender.send(state);
    });
    assert!(
        matches!(
            started.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(ScanState::Scanning(_))
        ),
        "started"
    );
    // The first answer is in, and the scanner had half a second to take
    // it (a thread reads the worker's answers).
    wait_for_lines(&answered, 2);

    let stopping = std::time::Instant::now();
    assert!(
        !scanner.stop(std::time::Duration::from_millis(100)),
        "still stopping"
    );
    assert!(stopping.elapsed() < std::time::Duration::from_secs(1));
    assert!(scanner.stop(std::time::Duration::from_secs(10)), "stopped");

    // What the worker answered before it was asked to stop is stored.
    let store = LibraryStore::open(&database).expect("store");
    let left = store
        .unscanned_photos(Models::EMBEDDER_ID)
        .expect("list")
        .len();
    assert!(left < FILES.len(), "{left} photos left");
}

#[test]
fn the_scanner_stops_even_if_its_last_answers_cannot_be_stored() {
    let folder = tempfile::tempdir().expect("folder");
    let files: Vec<String> = (0..40).map(|i| format!("{i}.jpg")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let database = library(folder.path(), folder.path(), &files, true);
    let answered = folder.path().join("answered");
    let worker = slow_worker(folder.path(), "0.05", &answered);
    let (sender, started) = std::sync::mpsc::channel();
    let scanner = Scanner::start(config(database.clone(), worker), move |state| {
        let _ = sender.send(state);
    });
    assert!(
        matches!(
            started.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(ScanState::Scanning(_))
        ),
        "started"
    );
    // Answers are in, to be stored when the scanner stops.
    wait_for_lines(&answered, 3);
    // From now on, storing a scan fails.
    rusqlite::Connection::open(&database)
        .expect("connection")
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON face_scans \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");

    let (dropped, stopped) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(scanner);
        let _ = dropped.send(());
    });

    assert_eq!(
        stopped.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(()),
        "the scanner stopped"
    );
    let store = LibraryStore::open(&database).expect("store");
    assert_eq!(
        store.unscanned_photos(Models::EMBEDDER_ID).map(|p| p.len()),
        Ok(40)
    );
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The worker Cargo built beside this test's target folder.
fn built_worker() -> PathBuf {
    let test = std::env::current_exe().expect("test executable");
    let worker = test
        .parent()
        .and_then(Path::parent)
        .expect("target folder")
        .join(WORKER_NAME);
    assert!(
        worker.exists(),
        "build the worker first: cargo build -p glister-faces"
    );
    worker
}

/// The scanner, the real worker and the database on the public NASA
/// photos (`docs/models.md`).
#[test]
#[ignore = "needs `cargo xtask fetch-models` and `cargo build -p glister-faces`"]
fn the_public_test_photos_end_to_end() {
    let folder = tempfile::tempdir().expect("folder");
    let root = workspace()
        .join("test-images/faces")
        .canonicalize()
        .expect("fetched test photos");
    let files = [
        "apollo11-crew.jpg",
        "armstrong-portrait.jpg",
        "sts135-flight-deck.jpg",
        "sts135-after-zero-g.jpg",
        "expedition65-crew.jpg",
        "nasa-2017-class.jpg",
    ];
    let database = library(folder.path(), &root, &files, true);
    let config = ScanConfig {
        database: database.clone(),
        worker: built_worker(),
        models: workspace().join("models"),
        threads: Some(2),
        on_battery: || false,
    };

    let report = scan(&config, |_| {}).expect("scan");

    assert_eq!(report.outcome, Outcome::Finished);
    assert_eq!(report.progress.scanned, 6);
    assert_eq!(report.progress.failed, 0);
    let mut store = LibraryStore::open(&database).expect("store");
    let stats = store.face_stats(Models::EMBEDDER_ID).expect("stats");
    assert_eq!(stats.scanned_photos, 6);
    assert_eq!(stats.faces as usize, report.progress.faces);
    assert!(stats.faces >= 20, "{stats:?}");

    // Naming Armstrong once in his portrait finds him in the crew photo.
    let set = store.face_set().expect("faces");
    let portrait = set
        .faces()
        .filter(|face| face.photo == 2)
        .max_by(|a, b| {
            let score = |face: &glister_faces::people::StoredFace| {
                face.analysis
                    .as_ref()
                    .map_or(0.0, |analysis| analysis.face.score)
            };
            score(a).total_cmp(&score(b))
        })
        .expect("a face in the portrait")
        .id;
    let armstrong = store.create_person("Neil Armstrong").expect("person");
    store
        .apply_face_corrections(&[Correction::Assign {
            face: portrait,
            person: armstrong,
        }])
        .expect("name");
    store
        .recompute_faces(Models::EMBEDDER_ID, &Thresholds::SFACE)
        .expect("recompute");
    let set = store.face_set().expect("faces");
    let in_crew_photo = set
        .faces()
        .filter(|face| face.photo == 1 && face.assignment.is_some_and(|a| a.person == armstrong));
    assert_eq!(in_crew_photo.count(), 1);

    // A second scan finds nothing left to do and keeps the name.
    let again = scan(&config, |_| {}).expect("rescan");
    assert_eq!(
        (again.outcome, again.progress.total),
        (Outcome::Finished, 0)
    );
    assert_eq!(
        store
            .face_stats(Models::EMBEDDER_ID)
            .map(|stats| stats.faces_named_by_user),
        Ok(1)
    );

    // Issue #58: a box drawn where the detector sees no face, a corner of
    // the crew photo, is embedded from the box alone and stays.
    let crew = glister_domain::MediaItemId::new(1).expect("first photo");
    let corner = Rect {
        x: 0.01,
        y: 0.01,
        width: 0.08,
        height: 0.08,
    };
    let drawn = store.draw_face(crew, corner).expect("draw");
    for _ in 0..2 {
        scan(&config, |_| {}).expect("scan");
        let set = store.face_set().expect("faces");
        let face = set.face(drawn).expect("the drawn face");
        assert_eq!(face.bounds, corner);
        assert_eq!(
            face.analysis_by(Models::EMBEDDER_ID).map(|face| face.score),
            Some(0.0)
        );
        assert!(
            store
                .item_faces(crew)
                .expect("faces")
                .iter()
                .any(|face| face.face.face == drawn)
        );
    }

    assert_eq!(store.delete_all_face_data(), Ok(true));
    let stats = store.face_stats(Models::EMBEDDER_ID).expect("stats");
    assert_eq!(
        (
            stats.enabled,
            stats.faces,
            stats.people,
            stats.scanned_photos
        ),
        (false, 0, 0, 0)
    );
}
