// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The worker process end to end: protocol, pause and resume, shutdown.
//! Needs `cargo xtask fetch-models`, hence ignored by default.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use glister_faces::protocol::{Request, Response};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
#[ignore = "needs `cargo xtask fetch-models`"]
fn analyses_pauses_resumes_and_stops() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_glister-faces-worker"))
        .arg("--models")
        .arg(workspace().join("models"))
        .args(["--threads", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("worker starts");
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = BufReader::new(child.stdout.take().expect("piped"));
    let (sender, responses) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout.lines() {
            let response: Response =
                serde_json::from_str(&line.expect("utf-8 line")).expect("valid response");
            if sender.send(response).is_err() {
                return;
            }
        }
    });
    let mut send = |request: Request| {
        let mut line = serde_json::to_vec(&request).expect("serialisable");
        line.push(b'\n');
        stdin.write_all(&line).expect("worker reads");
    };
    let receive =
        |timeout_seconds: u64| responses.recv_timeout(Duration::from_secs(timeout_seconds));

    assert!(matches!(
        receive(30),
        Ok(Response::Ready { threads: 2, .. })
    ));
    send(Request::Pause);
    send(Request::Analyze {
        id: 1,
        path: workspace().join("test-images/faces/apollo11-crew.jpg"),
    });
    assert!(receive(2).is_err(), "nothing starts while paused");
    send(Request::Resume);
    let response = receive(30);
    assert!(
        matches!(&response, Ok(Response::Faces { id: 1, faces }) if faces.len() == 3),
        "{response:?}"
    );
    let Ok(Response::Faces { faces, .. }) = response else {
        unreachable!("checked above");
    };
    send(Request::Embed {
        id: 4,
        path: workspace().join("test-images/faces/apollo11-crew.jpg"),
        bounds: faces[0].bounds,
    });
    let response = receive(30);
    assert!(
        matches!(&response, Ok(Response::Embedded { id: 4, face })
            if face.embedding.similarity(&faces[0].embedding) > 0.9),
        "{response:?}"
    );
    send(Request::Analyze {
        id: 2,
        path: workspace().join("test-images/faces/missing.jpg"),
    });
    assert!(matches!(receive(30), Ok(Response::Failed { id: 2, .. })));

    // A file name that is not UTF-8 (Latin-1 "café").
    let directory = std::env::temp_dir().join(format!("glister-faces-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("temporary directory");
    let latin1 = directory.join(OsStr::from_bytes(b"caf\xe9.jpg"));
    let photo = workspace()
        .join("test-images/faces/apollo11-crew.jpg")
        .canonicalize()
        .expect("fetched test photo");
    std::os::unix::fs::symlink(photo, &latin1).expect("symlink");
    send(Request::Analyze {
        id: 3,
        path: latin1,
    });
    let response = receive(30);
    std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    assert!(
        matches!(&response, Ok(Response::Faces { id: 3, faces }) if faces.len() == 3),
        "{response:?}"
    );

    drop(stdin);
    assert!(child.wait().expect("worker exits").success());
}
