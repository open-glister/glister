// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Once `glister_media::start_decoders` ran, glycin's sandboxed loaders run
//! at normal priority, even one an idle background job is the first to
//! need. A test binary of its own: glycin starts once per process.

use std::fs;
use std::path::Path;

/// Linux's `SCHED_OTHER`, the normal scheduling policy.
const SCHED_OTHER: u32 = 0;

/// `pid`'s parent and scheduling policy, from `/proc/<pid>/stat`.
fn parent_and_policy(pid: u32) -> Option<(u32, u32)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name, in parentheses, may hold spaces: the fields after
    // it start at the state, the stat's third.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let field = |number: usize| fields.get(number - 3)?.parse().ok();
    Some((field(4)?, field(41)?))
}

/// The processes under this one whose command is `name`.
fn descendants_named(name: &str) -> Vec<u32> {
    let ours = std::process::id();
    let pids: Vec<u32> = fs::read_dir("/proc")
        .expect("/proc")
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    let under_us = |mut pid: u32| {
        while let Some((parent, _)) = parent_and_policy(pid) {
            if parent == ours {
                return true;
            }
            if parent <= 1 {
                return false;
            }
            pid = parent;
        }
        false
    };
    pids.into_iter()
        .filter(|&pid| {
            fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == name)
        })
        .filter(|&pid| under_us(pid))
        .collect()
}

#[test]
fn a_loader_an_idle_job_starts_runs_at_normal_priority() {
    glister_media::start_decoders();
    let path = std::env::temp_dir().join(format!("glister-priority-{}.heic", std::process::id()));
    fs::write(
        &path,
        include_bytes!("../../media/src/synthetic/photo.heic"),
    )
    .expect("write");
    let decoded = std::thread::spawn({
        let path = path.clone();
        move || {
            glister_faces::priority::make_current_thread_idle().expect("idle");
            glister_media::decode_photo_reduced(Path::new(&path), &gio::Cancellable::new(), 32)
                .is_ok()
        }
    })
    .join()
    .expect("no panic");
    let _ = fs::remove_file(&path);
    assert!(decoded);

    // Glycin keeps a loader for a while after its last use.
    let loaders = descendants_named("glycin-heif");
    assert!(!loaders.is_empty(), "the HEIF loader is running");
    for pid in loaders {
        let (_, policy) = parent_and_policy(pid).expect("stat");
        assert_eq!(policy, SCHED_OTHER, "loader {pid}");
    }
}
