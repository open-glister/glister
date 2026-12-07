// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A command run while another Glister has the library open is refused
//! before it opens the database, which it would otherwise migrate under
//! the running one.

use std::process::Command;

use glister_app::library::{ALREADY_OPEN, LibraryLock};

#[test]
fn a_command_leaves_a_library_open_elsewhere_alone() {
    let data = tempfile::tempdir().expect("folder");
    let database = data.path().join("glister").join("library.db");
    std::fs::create_dir_all(database.parent().expect("folder")).expect("folder");
    // An empty file: the command would make it a library, were it let.
    std::fs::write(&database, b"").expect("database");
    let held = LibraryLock::acquire(&database).expect("taken");

    let output = Command::new(env!("CARGO_BIN_EXE_glister"))
        .arg("--people-stats")
        .env("XDG_DATA_HOME", data.path())
        .output()
        .expect("glister");
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains(ALREADY_OPEN), "{said}");
    assert_eq!(std::fs::metadata(&database).expect("database").len(), 0);
    drop(held);
}
