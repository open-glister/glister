// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Heavy pictures", in the sidebar while it holds any, lists the photos
//! worth shrinking under Settings → Rescaling, largest file first. They
//! are read again at startup, when items come or go, when it is opened
//! and when the settings change.
//!
//! "Shrink…" there, once confirmed with their count, the saving expected
//! and where the originals go, makes the selected photos smaller in the
//! background, one at a time; the header shows how far it is, with a
//! button to stop. Each shrunk photo's original goes to the Trash, and
//! undo puts them all back ([`LibraryChange::PutBack`]). A note says what
//! was shrunk and what was kept, and why.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use gtk::{glib, prelude::*};

use super::{Navigation, Page};
use crate::{
    albums::items_text,
    format,
    source::{ItemId, LibraryChange, LocalFuture, ShrinkProgress, ShrinkReport, TimelineItem},
    undo::{Entry, Step},
};

/// The confirmation's message and detail, for `items` expected to save
/// `saving` bytes.
pub(crate) fn confirmation_text(items: &[TimelineItem], saving: u64) -> (String, String) {
    (
        format!("Shrink {}?", items_text(items)),
        format!(
            "About {} would be saved, as Settings → Rescaling says. The originals go to the \
             Trash and can be restored for 30 days.",
            format::file_size(saving)
        ),
    )
}

/// Asks, over `parent`, whether to shrink `items`, expected to save
/// `saving` bytes. Cancel is the default. Completes with the answer.
fn confirm_shrink(
    parent: Option<gtk::Window>,
    items: &[TimelineItem],
    saving: u64,
) -> LocalFuture<bool> {
    let (message, detail) = confirmation_text(items, saving);
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["Cancel", "Shrink"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What shrinking replaced, as the history says it: "shrank 2 photos,
/// saving 3.0 MB".
fn shrank(report: &ShrinkReport) -> String {
    format!(
        "shrank {}, saving {}",
        format::photos_and_videos(report.replaced.len() as u32, 0),
        format::file_size(report.saved)
    )
}

/// What shrinking did, in a sentence or a few; `None` when it shrank
/// every photo asked, which [`shrank`] says.
fn report_note(report: &ShrinkReport) -> Option<String> {
    let mut parts = Vec::new();
    if report.too_small > 0 {
        parts.push(format!(
            "Kept {}: shrinking saved too little.",
            format::photos_and_videos(report.too_small, 0)
        ));
    }
    if !report.kept.is_empty() {
        let mut reasons: Vec<&str> = report.kept.iter().map(|(_, why)| why.as_str()).collect();
        reasons.sort_unstable();
        reasons.dedup();
        let more = if reasons.len() > 3 { "; …" } else { "" };
        reasons.truncate(3);
        parts.push(format!(
            "Kept {}: {}{more}.",
            format::photos_and_videos(report.kept.len() as u32, 0),
            reasons.join("; ")
        ));
    }
    if report.cancelled {
        parts.push("Stopped before the rest.".to_owned());
    }
    if parts.is_empty() {
        return None;
    }
    let done = if report.replaced.is_empty() {
        "No photo was shrunk.".to_owned()
    } else {
        format!(
            "{}; the originals are in the Trash.",
            sentence_start(&shrank(report))
        )
    };
    parts.insert(0, done);
    Some(parts.join(" "))
}

/// `what` with a capital first letter.
fn sentence_start(what: &str) -> String {
    let mut characters = what.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

impl Navigation {
    /// The timeline's photos worth shrinking, largest file first; hidden
    /// ones stay out, as on the timeline.
    pub(super) fn heavy_items(&self) -> Vec<TimelineItem> {
        let items = self.items.borrow();
        let by_id: HashMap<ItemId, &TimelineItem> = items
            .iter()
            .filter(|item| !item.hidden)
            .map(|item| (item.id, item))
            .collect();
        self.heavy
            .borrow()
            .iter()
            .filter_map(|picture| by_id.get(&picture.id).map(|item| (*item).clone()))
            .collect()
    }

    /// How many photos [`Self::heavy_items`] holds, without copying them.
    pub(super) fn heavy_count(&self) -> usize {
        let heavy: HashSet<ItemId> = self
            .heavy
            .borrow()
            .iter()
            .map(|picture| picture.id)
            .collect();
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.hidden && heavy.contains(&item.id))
            .count()
    }

    /// Reads the photos worth shrinking again, away from the main loop;
    /// Heavy pictures and its count follow.
    pub(super) fn look_for_heavy(self: &Rc<Self>) {
        let looking = self.source.heavy_pictures();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = looking.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match result {
                Ok(heavy) => {
                    navigation.heavy.replace(heavy);
                    navigation.heavy_changed();
                }
                Err(error) => navigation.notifications.show(&error),
            }
        });
    }

    /// The photos worth shrinking changed: Heavy pictures and its count
    /// follow.
    fn heavy_changed(self: &Rc<Self>) {
        self.sidebar.set_heavy_pictures_count(self.heavy_count());
        self.update_selection();
        if self.current.get() == Page::HeavyPictures {
            self.refresh_collection();
        }
    }

    /// Stops the shrinking under way, if any, after the photo it is on.
    pub(super) fn stop_shrinking(&self) {
        if let Some(cancel) = self.shrinking.borrow().as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.collection.stop_shrinking.set_sensitive(false);
        }
    }

    /// Shrinks `items` once confirmed, one at a time in the background,
    /// then says what it did and offers to undo it.
    pub(super) fn shrink(self: &Rc<Self>, items: Vec<TimelineItem>) {
        if items.is_empty() || self.shrinking.borrow().is_some() {
            return;
        }
        let saving: u64 = {
            let savings: HashMap<ItemId, u64> = self
                .heavy
                .borrow()
                .iter()
                .map(|picture| (picture.id, picture.saving))
                .collect();
            items.iter().filter_map(|item| savings.get(&item.id)).sum()
        };
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm_shrink(parent, &items, saving).await {
                return;
            }
            if let Some(navigation) = navigation.upgrade() {
                navigation.start_shrinking(items.iter().map(|item| item.id).collect());
            }
        });
    }

    /// Runs the shrinking of `ids`, its progress in the header.
    fn start_shrinking(self: &Rc<Self>, ids: Vec<ItemId>) {
        if self.shrinking.borrow().is_some() {
            return;
        }
        let started = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        self.shrinking.replace(Some(Arc::clone(&cancel)));
        let bar = self.collection.shrink_progress.clone();
        bar.set_fraction(0.0);
        bar.set_text(Some(&format!("0 of {}", ids.len())));
        self.collection.stop_shrinking.set_sensitive(true);
        self.collection.shrinking.set_visible(true);
        self.update_selection();
        let progress = Box::new(move |progress: ShrinkProgress| {
            let total = progress.total.max(1);
            bar.set_fraction(progress.done as f64 / total as f64);
            bar.set_text(Some(&format!("{} of {}", progress.done, progress.total)));
        });
        let shrinking = self.source.shrink(ids, progress, cancel);
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = shrinking.await;
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            navigation.shrinking.replace(None);
            navigation.collection.shrinking.set_visible(false);
            navigation.update_selection();
            match result {
                Ok(report) => navigation.shrunk(&report),
                Err(error) => navigation.notifications.show(&error),
            }
            navigation.look_for_heavy();
            glister_profiler::profile!(
                "heavy pictures: shrinking ended in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// Says what shrinking did; offers to undo the replacements. The
    /// note says what was kept and why, if any was; undo then stays in
    /// the history, without a button.
    fn shrunk(self: &Rc<Self>, report: &ShrinkReport) {
        let note = report_note(report);
        let files: Vec<ItemId> = report.replaced.iter().map(|(_, file)| *file).collect();
        if !files.is_empty() {
            // The timeline is read again by the source; the Trash holds
            // the originals now.
            glib::spawn_future_local(self.read_trash());
            self.record(
                Entry {
                    what: shrank(report),
                    undo: Step::Change(LibraryChange::PutBack(files.clone())),
                    redo: Step::Change(LibraryChange::PutBack(files.clone())),
                    items: files,
                },
                note.is_none(),
            );
        }
        if let Some(note) = note {
            self.notifications.show(&note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_says_what_was_shrunk_and_kept() {
        let mut report = ShrinkReport {
            replaced: vec![(ItemId(1), ItemId(10)), (ItemId(2), ItemId(11))],
            saved: 3_000_000,
            ..ShrinkReport::default()
        };
        let saved = format::file_size(3_000_000);
        assert_eq!(shrank(&report), format!("shrank 2 photos, saving {saved}"));
        assert_eq!(report_note(&report), None);
        report.too_small = 1;
        report.kept = vec![
            (ItemId(3), "it is CMYK".to_owned()),
            (ItemId(4), "it is CMYK".to_owned()),
        ];
        report.cancelled = true;
        assert_eq!(
            report_note(&report),
            Some(format!(
                "Shrank 2 photos, saving {saved}; the originals are in the Trash. Kept 1 \
                 photo: shrinking saved too little. Kept 2 photos: it is CMYK. Stopped before \
                 the rest."
            ))
        );
        let kept = ShrinkReport {
            too_small: 1,
            ..ShrinkReport::default()
        };
        assert_eq!(
            report_note(&kept).as_deref(),
            Some("No photo was shrunk. Kept 1 photo: shrinking saved too little.")
        );
    }
}
