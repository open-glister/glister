// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writing the edited values to the files' XMP sidecars, on a thread of
//! its own, once they are committed to the library database.
//!
//! The database says which sidecars are due (see
//! `glister_library_store::SidecarDue`): a pass lists them in one query
//! on the library thread, writes them here with
//! [`glister_metadata_writer::write_capture_time`], and records each
//! batch written. So a date change on thousands of items costs the user
//! interface nothing, and a change not yet written when Glister stops is
//! written at the next start.
//!
//! A write that fails or is refused (a read-only folder, a sidecar another
//! program wrote in a form Glister does not edit) leaves the database as
//! it is: the item stays due, but is not tried again before Glister
//! restarts, unless its value changes. Each pass logs what it did, in
//! counts only.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    sync::{Arc, Mutex, PoisonError},
};

use glister_domain::{CaptureTime, MediaItemId};
use glister_metadata_writer::{Written, write_capture_time};

use crate::library::{Library, Rerun};

/// Sidecars written between two records in the database.
const BATCH: usize = 256;

/// Writes the sidecars that are due, one pass at a time.
#[derive(Clone, Default)]
pub struct SidecarWriter {
    rerun: Rerun,
    /// The writes that failed this session, each with the value it was to
    /// write.
    given_up: Arc<Mutex<HashSet<(MediaItemId, CaptureTime)>>>,
}

impl SidecarWriter {
    /// Write the sidecars that are due, on the writer's thread.
    pub fn request(&self, library: &Library) {
        let (library, given_up) = (library.clone(), Arc::clone(&self.given_up));
        self.rerun.request("glister-sidecars", move || {
            let mut given_up = given_up.lock().unwrap_or_else(PoisonError::into_inner);
            log(&write_due(&library, &mut given_up));
        });
    }
}

/// What one pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SidecarCounts {
    pub(crate) written: usize,
    /// Sidecars that held the values already.
    pub(crate) unchanged: usize,
    /// Why the others were not written, with how many of each.
    pub(crate) not_written: BTreeMap<String, usize>,
}

/// Writes every due sidecar but those in `given_up`, to which it adds the
/// writes that fail.
pub(crate) fn write_due(
    library: &Library,
    given_up: &mut HashSet<(MediaItemId, CaptureTime)>,
) -> SidecarCounts {
    let mut counts = SidecarCounts::default();
    let due = library.run(|opened| {
        opened
            .store
            .sidecars_due()
            .map(|due| (opened.root.clone(), due))
    });
    let (root, mut due) = match due.recv_blocking() {
        Ok(Ok((Some(root), due))) => (root, due),
        // A library without a root holds no items yet.
        Ok(Ok((None, _))) | Err(_) => return counts,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the sidecars to write: {error}");
            return counts;
        }
    };
    due.retain(|item| !given_up.contains(&(item.id, item.captured)));
    if due.is_empty() {
        return counts;
    }
    // An unmounted library: every write would fail. They stay due.
    if let Err(error) = fs::canonicalize(&root) {
        eprintln!(
            "glister: {} sidecars wait: the library folder is not available ({error})",
            due.len()
        );
        return counts;
    }
    for (index, batch) in due.chunks(BATCH).enumerate() {
        let mut written = Vec::with_capacity(batch.len());
        for item in batch {
            match write_capture_time(&root, &item.path, item.captured) {
                Ok(Written::Unchanged) => counts.unchanged += 1,
                Ok(Written::Created | Written::Updated | Written::Deleted) => counts.written += 1,
                Err(error) => {
                    given_up.insert((item.id, item.captured));
                    *counts.not_written.entry(error.to_string()).or_default() += 1;
                    continue;
                }
            }
            written.push((item.id, item.captured));
        }
        let recorded = library.run(move |opened| opened.store.record_sidecars(&written));
        match recorded.recv_blocking() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                eprintln!("glister: cannot record the sidecars written: {error}");
                return counts;
            }
            Err(_) => return counts,
        }
        if due.len() > BATCH {
            let done = (index * BATCH + batch.len()).min(due.len());
            eprintln!("glister: sidecars: {done} of {} done", due.len());
        }
    }
    counts
}

fn log(counts: &SidecarCounts) {
    if counts.written > 0 {
        eprintln!("glister: sidecars: {} written", counts.written);
    }
    for (reason, count) in &counts.not_written {
        eprintln!("glister: sidecars: {count} not written: {reason}");
    }
}

#[cfg(test)]
mod tests;
