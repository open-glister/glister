// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Writing the edited values to the files' XMP sidecars, on a thread of
//! its own, once they are committed to the library database.
//!
//! The database says which sidecars are due (see
//! `glister_library_store::SidecarDue`): a pass lists them in one query
//! on the library thread, writes their capture time, title and comment
//! here with [`glister_metadata_writer::write_values`], which also takes
//! an undone value back out, and records each batch written. So a change
//! on thousands of items costs the user interface nothing, and a change
//! not yet written when Glister stops is written at the next start.
//!
//! An item's title, comment and tags are mirrored only once the user
//! changed it in Glister (its date or its tags): nothing is written for
//! an item left as imported. Its keywords follow the same way, after the
//! other values (`glister_library_store::KeywordsDue`), merged into each
//! sidecar with [`glister_metadata_writer::write_keywords`], one item at a
//! time: the keywords Glister adds are claimed in the database before the
//! write and recorded after it, so a stop in between never makes them look
//! like another program's, which Glister would keep for good.
//!
//! A write that fails or is refused (a read-only folder, a sidecar another
//! program wrote in a form Glister does not edit) leaves the database as
//! it is: the item stays due, but is not tried again before Glister
//! restarts, unless its value changes. Each pass logs what it did, in
//! counts only.
//!
//! A pass holds the library's files lock (`Library::lock_files`), so that
//! keeping the library organised never moves a file, or its sidecar,
//! between the pass reading its path and writing beside it.

use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    sync::{Arc, Mutex, PoisonError},
};

use glister_domain::{MediaItemId, PixelSize};
use glister_library_store::{KeywordsDue, KeywordsWritten, SidecarKeywords, SidecarValues};
use glister_metadata_writer::{
    Keywords, PhotoEdits, SidecarError, Values, Written, write_keywords, write_values,
};

use crate::library::{Library, Rerun};

/// Sidecars written between two records in the database.
const BATCH: usize = 256;

/// Writes the sidecars that are due, one pass at a time.
#[derive(Clone, Default)]
pub struct SidecarWriter {
    rerun: Rerun,
    /// The writes that failed this session, each with the values it was
    /// to write.
    given_up: Arc<Mutex<HashSet<(MediaItemId, SidecarValues)>>>,
    /// The keyword writes that failed this session, each with the
    /// keywords it was to write.
    keywords_given_up: Arc<Mutex<HashSet<(MediaItemId, SidecarKeywords)>>>,
}

impl SidecarWriter {
    /// Write the sidecars that are due, on the writer's thread.
    pub fn request(&self, library: &Library) {
        let (library, given_up, keywords_given_up) = (
            library.clone(),
            Arc::clone(&self.given_up),
            Arc::clone(&self.keywords_given_up),
        );
        self.rerun.request("glister-sidecars", move || {
            // The paths stay those the writes go to.
            let _files = library.lock_files();
            let mut given_up = given_up.lock().unwrap_or_else(PoisonError::into_inner);
            log("sidecars", &write_due(&library, &mut given_up));
            let mut given_up = keywords_given_up
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            log(
                "sidecar keywords",
                &write_keywords_due(&library, &mut given_up),
            );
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
    given_up: &mut HashSet<(MediaItemId, SidecarValues)>,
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
    due.retain(|item| !given_up.contains(&(item.id, item.wanted.clone())));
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
            match write_values(
                &root,
                &item.path,
                &values(&item.wanted, item.pixel_size),
                &values(&item.written, item.pixel_size),
            ) {
                Ok(Written::Unchanged) => counts.unchanged += 1,
                Ok(Written::Created | Written::Updated | Written::Deleted) => counts.written += 1,
                Err(error) => {
                    given_up.insert((item.id, item.wanted.clone()));
                    *counts.not_written.entry(error.to_string()).or_default() += 1;
                    continue;
                }
            }
            // The sidecar holds what was wanted, and nothing else of
            // Glister's.
            written.push((item.id, item.wanted.clone()));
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

/// Writes the keywords of every due sidecar but those in `given_up`, to
/// which it adds the writes that fail.
pub(crate) fn write_keywords_due(
    library: &Library,
    given_up: &mut HashSet<(MediaItemId, SidecarKeywords)>,
) -> SidecarCounts {
    let mut counts = SidecarCounts::default();
    let due = library.run(|opened| {
        opened
            .store
            .keywords_due()
            .map(|due| (opened.root.clone(), due))
    });
    let (root, mut due) = match due.recv_blocking() {
        Ok(Ok((Some(root), due))) => (root, due),
        Ok(Ok((None, _))) | Err(_) => return counts,
        Ok(Err(error)) => {
            eprintln!("glister: cannot list the sidecar keywords to write: {error}");
            return counts;
        }
    };
    due.retain(|item| !given_up.contains(&(item.id, item.wanted.clone())));
    if due.is_empty() {
        return counts;
    }
    if let Err(error) = fs::canonicalize(&root) {
        eprintln!(
            "glister: {} sidecars wait for their keywords: the library folder is not \
             available ({error})",
            due.len()
        );
        return counts;
    }
    // Each write is recorded at once, after its claim: a stop leaves at
    // most one write claimed but not recorded.
    for item in &due {
        let added = match write_item_keywords(library, &root, item) {
            Ok((Written::Unchanged, added)) => {
                counts.unchanged += 1;
                added
            }
            Ok((Written::Created | Written::Updated | Written::Deleted, added)) => {
                counts.written += 1;
                added
            }
            Err(error) => {
                given_up.insert((item.id, item.wanted.clone()));
                *counts.not_written.entry(error.to_string()).or_default() += 1;
                continue;
            }
        };
        let written = KeywordsWritten {
            id: item.id,
            wanted: item.wanted.clone(),
            added: SidecarKeywords {
                names: added.names,
                paths: added.paths,
            },
        };
        let recorded = library.run(move |opened| opened.store.record_sidecar_keywords(&[written]));
        match recorded.recv_blocking() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                eprintln!("glister: cannot record the sidecar keywords written: {error}");
                return counts;
            }
            Err(_) => return counts,
        }
    }
    counts
}

/// Writes the keywords of `item` to its sidecar, under the library folder
/// `root`. The keywords Glister will have added there are claimed in the
/// database first: a stop before the write is recorded leaves them
/// Glister's, to take out again.
fn write_item_keywords(
    library: &Library,
    root: &std::path::Path,
    item: &KeywordsDue,
) -> Result<(Written, Keywords), SidecarError> {
    let id = item.id;
    let claim = |added: &Keywords| {
        let added = SidecarKeywords {
            names: added.names.clone(),
            paths: added.paths.clone(),
        };
        let claimed = library.run(move |opened| opened.store.claim_sidecar_keywords(id, &added));
        match claimed.recv_blocking() {
            Ok(result) => result.map_err(io::Error::other),
            Err(_) => Err(io::Error::other("the library closed")),
        }
    };
    write_keywords(
        root,
        &item.path,
        &keywords(&item.wanted),
        &keywords(&item.added),
        claim,
    )
}

/// The values to write for an item of `pixel_size`.
fn values(values: &SidecarValues, pixel_size: Option<PixelSize>) -> Values {
    Values {
        captured: values.captured,
        location: values.location,
        title: values.title.clone(),
        description: values.comment.clone(),
        orientation: values.orientation,
        edits: values
            .transformations
            .as_ref()
            .map(|transformations| PhotoEdits {
                transformations: transformations.clone(),
                stored: pixel_size,
            }),
    }
}

fn keywords(keywords: &SidecarKeywords) -> Keywords {
    Keywords {
        names: keywords.names.clone(),
        paths: keywords.paths.clone(),
    }
}

fn log(what: &str, counts: &SidecarCounts) {
    if counts.written > 0 {
        eprintln!("glister: {what}: {} written", counts.written);
    }
    for (reason, count) in &counts.not_written {
        eprintln!("glister: {what}: {count} not written: {reason}");
    }
}

#[cfg(test)]
mod tests;
