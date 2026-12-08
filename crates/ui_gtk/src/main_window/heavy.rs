// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Heavy pictures" and "Heavy videos", each in the sidebar while it
//! holds any, list the photos and the videos worth shrinking under
//! Settings → Rescaling, largest file first. They are read again at
//! startup, when items come or go, when either is opened and when the
//! settings change.
//!
//! "Shrink…" there, once confirmed with their count, the saving expected
//! and where the originals go, makes the selected items smaller in the
//! background, one at a time; videos are re-encoded, their sound copied
//! as it is. One job runs at a time: the header of both lists shows how
//! far it is, with a button to stop. Each shrunk item's original goes to
//! the Trash, and undo puts them all back ([`LibraryChange::PutBack`]). A
//! note says what was shrunk and what was kept, and why.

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

use super::Navigation;
use crate::{
    albums::items_text,
    format,
    source::{
        HeavyItem, HeavyKind, ItemId, LibraryChange, LocalFuture, ShrinkProgress, ShrinkReport,
        TimelineItem,
    },
    timeline_view::TimelineView,
    undo::{Entry, Step},
};

/// The photos and the videos worth shrinking, largest first, as last
/// read.
#[derive(Debug, Default)]
pub(super) struct HeavyLists {
    pictures: Vec<HeavyItem>,
    videos: Vec<HeavyItem>,
}

impl HeavyLists {
    fn of(&self, kind: HeavyKind) -> &[HeavyItem] {
        match kind {
            HeavyKind::Pictures => &self.pictures,
            HeavyKind::Videos => &self.videos,
        }
    }
}

/// The confirmation's message and detail, for `items`, of `kind`,
/// expected to save `saving` bytes.
pub(crate) fn confirmation_text(
    kind: HeavyKind,
    items: &[TimelineItem],
    saving: u64,
) -> (String, String) {
    let how = match kind {
        HeavyKind::Pictures => "",
        HeavyKind::Videos => " Their picture is re-encoded; their sound is kept as it is.",
    };
    (
        format!("Shrink {}?", items_text(items)),
        format!(
            "About {} would be saved, as Settings → Rescaling says.{how} The originals go to \
             the Trash and can be restored for 30 days.",
            format::file_size(saving)
        ),
    )
}

/// Asks, over `parent`, whether to shrink `items`, of `kind`, expected to
/// save `saving` bytes. Cancel is the default. Completes with the answer.
fn confirm_shrink(
    parent: Option<gtk::Window>,
    kind: HeavyKind,
    items: &[TimelineItem],
    saving: u64,
) -> LocalFuture<bool> {
    let (message, detail) = confirmation_text(kind, items, saving);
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

/// `count` items of `kind`: "2 photos", "1 video".
fn counted(kind: HeavyKind, count: u32) -> String {
    match kind {
        HeavyKind::Pictures => format::photos_and_videos(count, 0),
        HeavyKind::Videos => format::photos_and_videos(0, count),
    }
}

/// What shrinking replaced, as the history says it: "shrank 2 photos,
/// saving 3.0 MB".
fn shrank(kind: HeavyKind, report: &ShrinkReport) -> String {
    format!(
        "shrank {}, saving {}",
        counted(kind, report.replaced.len() as u32),
        format::file_size(report.saved)
    )
}

/// What shrinking items of `kind` did, in a sentence or a few; `None`
/// when it shrank every item asked, which [`shrank`] says.
fn report_note(kind: HeavyKind, report: &ShrinkReport) -> Option<String> {
    let mut parts = Vec::new();
    if report.too_small > 0 {
        parts.push(format!(
            "Kept {}: shrinking saved too little.",
            counted(kind, report.too_small)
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
            counted(kind, report.kept.len() as u32),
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
        match kind {
            HeavyKind::Pictures => "No photo was shrunk.",
            HeavyKind::Videos => "No video was shrunk.",
        }
        .to_owned()
    } else {
        format!(
            "{}; the originals are in the Trash.",
            sentence_start(&shrank(kind, report))
        )
    };
    parts.insert(0, done);
    Some(parts.join(" "))
}

/// `what` with a capital first letter.
pub(super) fn sentence_start(what: &str) -> String {
    let mut characters = what.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

impl Navigation {
    /// The timeline's items of `kind` worth shrinking, largest file
    /// first; hidden ones stay out, as on the timeline.
    pub(super) fn heavy_items(&self, kind: HeavyKind) -> Vec<TimelineItem> {
        let items = self.items.borrow();
        let by_id: HashMap<ItemId, &TimelineItem> = items
            .iter()
            .filter(|item| !item.hidden)
            .map(|item| (item.id, item))
            .collect();
        self.heavy
            .borrow()
            .of(kind)
            .iter()
            .filter_map(|heavy| by_id.get(&heavy.id).map(|item| (*item).clone()))
            .collect()
    }

    /// How many items [`Self::heavy_items`] holds, without copying them.
    fn heavy_count(&self, kind: HeavyKind) -> usize {
        let heavy: HashSet<ItemId> = self
            .heavy
            .borrow()
            .of(kind)
            .iter()
            .map(|heavy| heavy.id)
            .collect();
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.hidden && heavy.contains(&item.id))
            .count()
    }

    /// Heavy pictures' and Heavy videos' counts in the sidebar, each
    /// hidden while it holds none.
    pub(super) fn show_heavy_counts(&self) {
        self.sidebar
            .set_heavy_pictures_count(self.heavy_count(HeavyKind::Pictures));
        self.sidebar
            .set_heavy_videos_count(self.heavy_count(HeavyKind::Videos));
    }

    /// Reads the photos and the videos worth shrinking again, away from
    /// the main loop; Heavy pictures, Heavy videos and their counts follow.
    pub(super) fn look_for_heavy(self: &Rc<Self>) {
        let pictures = self.source.heavy_pictures();
        let videos = self.source.heavy_videos();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (pictures, videos) = (pictures.await, videos.await);
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            match (pictures, videos) {
                (Ok(pictures), Ok(videos)) => {
                    navigation.heavy.replace(HeavyLists { pictures, videos });
                    navigation.heavy_changed();
                }
                (Err(error), _) | (_, Err(error)) => navigation.notifications.show(&error),
            }
        });
    }

    /// The items worth shrinking changed: Heavy pictures, Heavy videos
    /// and their counts follow.
    fn heavy_changed(self: &Rc<Self>) {
        self.show_heavy_counts();
        self.update_selection();
        if self.current.get().heavy_kind().is_some() {
            self.refresh_collection();
        }
    }

    /// Stops the shrinking under way, if any, during the item it is on.
    pub(super) fn stop_shrinking(&self) {
        if let Some((_, cancel)) = self.shrinking.borrow().as_ref() {
            cancel.store(true, Ordering::Relaxed);
            self.collection.stop_shrinking.set_sensitive(false);
        }
    }

    /// Shrinks `items`, of `kind`, once confirmed, one at a time in the
    /// background, then says what it did and offers to undo it.
    /// What "Shrink…" would shrink of the selection of `view`, a timeline
    /// other than the two lists: the kind most of its heavy items are, and
    /// those. `None` when it holds no heavy item.
    pub(super) fn heavy_selected(
        &self,
        view: &TimelineView,
    ) -> Option<(HeavyKind, HashSet<ItemId>)> {
        let heavy = self.heavy.borrow();
        let selected = |kind| -> HashSet<ItemId> {
            heavy
                .of(kind)
                .iter()
                .map(|heavy| heavy.id)
                .filter(|id| view.is_selected(*id))
                .collect()
        };
        let (pictures, videos) = (selected(HeavyKind::Pictures), selected(HeavyKind::Videos));
        if videos.is_empty() && pictures.is_empty() {
            None
        } else if videos.len() >= pictures.len() {
            Some((HeavyKind::Videos, videos))
        } else {
            Some((HeavyKind::Pictures, pictures))
        }
    }

    /// "Shrink…" on the selection of `view`, outside the two lists: its
    /// heavy items of one kind, the others left as they are. The progress
    /// shows in the lists' header.
    pub(super) fn shrink_selected(self: &Rc<Self>, view: &TimelineView) {
        let Some((kind, ids)) = self.heavy_selected(view) else {
            return;
        };
        let items = view
            .selected_items()
            .into_iter()
            .filter(|item| ids.contains(&item.id))
            .collect();
        self.shrink(kind, items);
    }

    pub(super) fn shrink(self: &Rc<Self>, kind: HeavyKind, items: Vec<TimelineItem>) {
        if items.is_empty() || self.shrinking.borrow().is_some() {
            return;
        }
        let saving: u64 = {
            let heavy = self.heavy.borrow();
            let savings: HashMap<ItemId, u64> = heavy
                .of(kind)
                .iter()
                .map(|heavy| (heavy.id, heavy.saving))
                .collect();
            items.iter().filter_map(|item| savings.get(&item.id)).sum()
        };
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm_shrink(parent, kind, &items, saving).await {
                return;
            }
            if let Some(navigation) = navigation.upgrade() {
                navigation.start_shrinking(kind, items.iter().map(|item| item.id).collect());
            }
        });
    }

    /// Runs the shrinking of `ids`, of `kind`, its progress in the header.
    fn start_shrinking(self: &Rc<Self>, kind: HeavyKind, ids: Vec<ItemId>) {
        if self.shrinking.borrow().is_some() {
            return;
        }
        let started = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        self.shrinking.replace(Some((kind, Arc::clone(&cancel))));
        // Elsewhere, nothing shows the job: say where it does.
        if self.current.get().heavy_kind().is_none() {
            let list = match kind {
                HeavyKind::Pictures => "Heavy pictures",
                HeavyKind::Videos => "Heavy videos",
            };
            self.notifications.show(&format!(
                "Shrinking in the background: {list} shows how far it is."
            ));
        }
        let bar = self.collection.shrink_progress.clone();
        bar.set_fraction(0.0);
        bar.set_text(Some(&format!("0 of {}", ids.len())));
        self.collection.stop_shrinking.set_sensitive(true);
        self.collection.shrinking.set_visible(true);
        self.update_selection();
        let progress = Box::new(move |progress: ShrinkProgress| {
            bar.set_fraction(progress.fraction());
            bar.set_text(Some(&format!("{} of {}", progress.done, progress.total)));
        });
        let shrinking = match kind {
            HeavyKind::Pictures => self.source.shrink(ids, progress, cancel),
            HeavyKind::Videos => self.source.shrink_videos(ids, progress, cancel),
        };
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
                Ok(report) => navigation.shrunk(kind, &report),
                Err(error) => navigation.notifications.show(&error),
            }
            navigation.look_for_heavy();
            glister_profiler::profile!(
                "heavy {kind:?}: shrinking ended in {:.2}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// Says what shrinking items of `kind` did; offers to undo the
    /// replacements. The note says what was kept and why, if any was;
    /// undo then stays in the history, without a button.
    fn shrunk(self: &Rc<Self>, kind: HeavyKind, report: &ShrinkReport) {
        let note = report_note(kind, report);
        let files: Vec<ItemId> = report.replaced.iter().map(|(_, file)| *file).collect();
        if !files.is_empty() {
            // The timeline is read again by the source; the Trash holds
            // the originals now.
            glib::spawn_future_local(self.read_trash());
            self.record(
                Entry {
                    what: shrank(kind, report),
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
        assert_eq!(
            shrank(HeavyKind::Pictures, &report),
            format!("shrank 2 photos, saving {saved}")
        );
        assert_eq!(report_note(HeavyKind::Pictures, &report), None);
        report.too_small = 1;
        report.kept = vec![
            (ItemId(3), "it is CMYK".to_owned()),
            (ItemId(4), "it is CMYK".to_owned()),
        ];
        report.cancelled = true;
        assert_eq!(
            report_note(HeavyKind::Pictures, &report),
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
            report_note(HeavyKind::Pictures, &kept).as_deref(),
            Some("No photo was shrunk. Kept 1 photo: shrinking saved too little.")
        );
        let videos = ShrinkReport {
            replaced: vec![(ItemId(5), ItemId(12))],
            saved: 300_000_000,
            kept: vec![(ItemId(6), "refused: it is HDR".to_owned())],
            ..ShrinkReport::default()
        };
        assert_eq!(
            report_note(HeavyKind::Videos, &videos),
            Some(format!(
                "Shrank 1 video, saving {}; the originals are in the Trash. Kept 1 video: \
                 refused: it is HDR.",
                format::file_size(300_000_000)
            ))
        );
        let none = ShrinkReport {
            cancelled: true,
            ..ShrinkReport::default()
        };
        assert_eq!(
            report_note(HeavyKind::Videos, &none).as_deref(),
            Some("No video was shrunk. Stopped before the rest.")
        );
    }

    #[test]
    fn progress_counts_the_video_under_way() {
        let progress = |done, within| ShrinkProgress {
            done,
            total: 4,
            within,
        };
        assert_eq!(progress(0, 0).fraction(), 0.0);
        assert_eq!(progress(1, 500).fraction(), 0.375);
        assert_eq!(progress(4, 0).fraction(), 1.0);
    }
}
