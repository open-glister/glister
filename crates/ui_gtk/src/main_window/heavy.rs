// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Heavy pictures" and "Heavy videos", each in the sidebar while it
//! holds any, list the photos and the videos worth shrinking under
//! Settings → Rescaling, largest file first. They are read again at
//! startup, when items come or go, when either is opened and when the
//! settings change.
//!
//! "Shrink…" there asks first, in the window's frosted card
//! ([`crate::window_card`]), as "Export…" does. One bar says the saving
//! before starting: the selected items' size now and, inside it, about
//! what they will take, from the guesses that made them heavy
//! ([`HeavyItem::saving`]); each file's real size is known only once it
//! is made, as the bar's tooltip says. A badge says the rescaling
//! Settings give them ([`rescaling_text`]), a line where the originals
//! go, and the button what it does ("Shrink 12 Videos").
//!
//! Confirmed, it makes the selected items smaller in the background, one
//! at a time; videos are re-encoded, their sound copied as it is. One job
//! runs at a time: the notifications show how far it is, with a button to
//! stop. Each shrunk item's original goes to the Trash, and undo puts
//! them all back ([`LibraryChange::PutBack`]). A note says what was
//! shrunk and what was kept, and why.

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
    format, import_page,
    rescaling_settings::edge_text,
    source::{
        ExportSize, HeavyItem, HeavyKind, ItemId, LibraryChange, PhotoRescaling, ShrinkProgress,
        ShrinkReport, TimelineItem, VideoRescaling,
    },
    timeline_view::TimelineView,
    undo::{Entry, Step},
    video_rescaling_settings::cap_text,
    window_card::{self, SizeBar, WindowCard},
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

/// How Settings → Rescaling shrink the items of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rescaling {
    Pictures(PhotoRescaling),
    Videos(VideoRescaling),
}

/// What the card's badge says when the items keep their size.
pub(crate) const NO_RESCALING: &str = "no rescaling";

/// What the card's badge says of the rescaling `rescaling` gives items of
/// these `sizes`: the size they are brought down to, as Settings name it
/// ("4,096 px" on the long edge of photos, "1080p" for videos), when any
/// of them is larger; [`NO_RESCALING`] when all keep their size. Without
/// the `sizes`, which the library could not say, what Settings say.
pub(crate) fn rescaling_text(rescaling: Rescaling, sizes: Option<&[ExportSize]>) -> String {
    let any_smaller = |target: &dyn Fn(u32, u32) -> (u32, u32)| {
        sizes.is_none_or(|sizes| {
            sizes
                .iter()
                .any(|item| target(item.width, item.height) != (item.width, item.height))
        })
    };
    match rescaling {
        Rescaling::Pictures(photos)
            if photos.encoding.downscales()
                && any_smaller(&|width, height| photos.target_size(width, height)) =>
        {
            edge_text(photos.long_edge)
        }
        Rescaling::Videos(videos)
            if videos.max_short_side.is_some()
                && any_smaller(&|width, height| videos.target_size(width, height)) =>
        {
            cap_text(videos.max_short_side).to_owned()
        }
        _ => NO_RESCALING.to_owned(),
    }
}

/// "Shrink 12 Videos", the card's button, for `count` items of `kind`.
pub(crate) fn shrink_label(kind: HeavyKind, count: u32) -> String {
    let (one, many) = match kind {
        HeavyKind::Pictures => ("Photo", "Photos"),
        HeavyKind::Videos => ("Video", "Videos"),
    };
    format!("Shrink {}", import_page::counted(count, one, many))
}

/// What the card says under its bar of shrinking items of `kind`: how,
/// for videos, and where the originals go.
pub(crate) fn shrink_note(kind: HeavyKind) -> &'static str {
    match kind {
        HeavyKind::Pictures => "The originals go to the Trash and can be restored for 30 days.",
        HeavyKind::Videos => {
            "Their picture is re-encoded; their sound is kept as it is. The originals go to \
             the Trash and can be restored for 30 days."
        }
    }
}

/// What the bar's tooltip says of its two sizes, `now` and `after`
/// shrinking: the second is a guess.
pub(crate) fn shrink_estimate(now: &str, after: &str) -> String {
    format!(
        "About {after} once shrunk, an estimate: each file's real size is known only once it \
         is made. {now} now."
    )
}

/// The card's content for shrinking `count` items of `kind`, `now` bytes
/// together and about `after` once shrunk, with what its badge says:
/// the content, its Cancel button and the one that shrinks.
fn shrink_form(
    kind: HeavyKind,
    count: u32,
    (now, after): (u64, u64),
    rescaling: &str,
) -> (gtk::Box, gtk::Button, gtk::Button) {
    let content = WindowCard::content();
    let (now_size, after_size) = (format::file_size(now), format::file_size(after));
    let bar = SizeBar::new(&format!("Now {now_size}"));
    bar.show_part(
        &after_size,
        after as f64 / now.max(1) as f64,
        &shrink_estimate(&now_size, &after_size),
    );
    content.append(&bar.widget);

    let badge = gtk::Label::new(Some(rescaling));
    badge.add_css_class("outline-badge");
    badge.set_valign(gtk::Align::Center);
    badge.set_tooltip_text(Some("As Settings → Rescaling says"));
    let note = gtk::Label::new(Some(shrink_note(kind)));
    note.add_css_class("dim-label");
    note.set_wrap(true);
    note.set_max_width_chars(44);
    note.set_xalign(0.0);
    let said = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    said.append(&badge);
    said.append(&note);
    content.append(&said);

    let (buttons, cancel, shrink) = window_card::buttons(&shrink_label(kind, count));
    content.append(&buttons);
    (content, cancel, shrink)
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
    /// heavy items of one kind, the others left as they are.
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

    /// Asks, in the window's card, whether to shrink `items`, of `kind`,
    /// then shrinks them, one at a time in the background.
    pub(super) fn shrink(self: &Rc<Self>, kind: HeavyKind, items: Vec<TimelineItem>) {
        if items.is_empty() || self.shrinking.borrow().is_some() {
            return;
        }
        let started = Instant::now();
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        // What the items take now, and about what shrinking them saves.
        let (now, saving) = {
            let asked: HashSet<ItemId> = ids.iter().copied().collect();
            let heavy = self.heavy.borrow();
            heavy
                .of(kind)
                .iter()
                .filter(|heavy| asked.contains(&heavy.id))
                .fold((0, 0), |(now, saving), heavy| {
                    (now + heavy.size, saving + heavy.saving)
                })
        };
        // Settings as the library holds them, and the items' sizes in
        // pixels, for the badge.
        let source = Rc::clone(&self.source);
        let sizes = source.export_sizes(ids.clone());
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let rescaling = match kind {
                HeavyKind::Pictures => source.photo_rescaling().await.map(Rescaling::Pictures),
                HeavyKind::Videos => source.video_rescaling().await.map(Rescaling::Videos),
            };
            let sizes = sizes.await.ok();
            let Some(navigation) = navigation.upgrade() else {
                return;
            };
            let rescaling = match rescaling {
                Ok(rescaling) => rescaling,
                Err(error) => return navigation.notifications.show(&error),
            };
            let count = ids.len();
            let (content, cancel, shrink) = shrink_form(
                kind,
                count as u32,
                (now, now.saturating_sub(saving)),
                &rescaling_text(rescaling, sizes.as_deref()),
            );
            let card = Rc::downgrade(&navigation.card);
            cancel.connect_clicked(move |_| {
                if let Some(card) = card.upgrade() {
                    card.close();
                }
            });
            let weak = Rc::downgrade(&navigation);
            shrink.connect_clicked(move |_| {
                if let Some(navigation) = weak.upgrade() {
                    navigation.card.close();
                    navigation.start_shrinking(kind, ids.clone());
                }
            });
            // Cancel has the focus: Enter does not replace files.
            navigation
                .card
                .open(&content, &cancel, &shrink, Rc::new(()));
            glister_profiler::profile!(
                "heavy {kind:?}: card opened for {count} items in {:.1}ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        });
    }

    /// Runs the shrinking of `ids`, of `kind`, its progress in the
    /// notifications, with Cancel, which stops it during the item it is on.
    fn start_shrinking(self: &Rc<Self>, kind: HeavyKind, ids: Vec<ItemId>) {
        if self.shrinking.borrow().is_some() {
            return;
        }
        let started = Instant::now();
        let cancel = Arc::new(AtomicBool::new(false));
        let what = match kind {
            HeavyKind::Pictures => "Shrinking photos",
            HeavyKind::Videos => "Shrinking videos",
        };
        let stop = Arc::clone(&cancel);
        let job = Rc::new(self.notifications.start_job(
            &format!("{what}: 0 of {}", ids.len()),
            Some(Box::new(move || stop.store(true, Ordering::Relaxed))),
        ));
        let shown = Rc::downgrade(&job);
        self.shrinking.replace(Some(job));
        self.update_selection();
        let progress = Box::new(move |progress: ShrinkProgress| {
            if let Some(job) = shown.upgrade() {
                job.progress(
                    progress.fraction(),
                    &format!("{what}: {} of {}", progress.done, progress.total),
                );
            }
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
    fn the_badge_says_the_size_items_are_brought_down_to() {
        use crate::source::PhotoEncoding;
        let item = |width, height| ExportSize {
            video: false,
            bytes: 1,
            width,
            height,
        };
        let photos = |encoding| {
            Rescaling::Pictures(PhotoRescaling {
                encoding,
                long_edge: 4096,
                quality: 90,
            })
        };
        let large = [item(3000, 2000), item(4000, 6000)];
        let small = [item(3000, 2000), item(4096, 100), item(0, 0)];
        for encoding in [PhotoEncoding::Jpeg, PhotoEncoding::JpegXl] {
            assert_eq!(rescaling_text(photos(encoding), Some(&large)), "4,096 px");
            // None is larger than the long edge: all keep their size.
            assert_eq!(rescaling_text(photos(encoding), Some(&small)), NO_RESCALING);
            // Sizes unknown: what Settings say.
            assert_eq!(rescaling_text(photos(encoding), None), "4,096 px");
        }
        let lossless = photos(PhotoEncoding::JpegXlLossless);
        assert_eq!(rescaling_text(lossless, Some(&large)), NO_RESCALING);
        assert_eq!(rescaling_text(lossless, None), NO_RESCALING);

        let videos = |max_short_side| {
            Rescaling::Videos(VideoRescaling {
                max_short_side,
                ..VideoRescaling::default()
            })
        };
        // A portrait 4K clip is 2160 on its short side.
        let clips = [item(1920, 1080), item(2160, 3840)];
        assert_eq!(rescaling_text(videos(Some(1080)), Some(&clips)), "1080p");
        assert_eq!(rescaling_text(videos(Some(1440)), Some(&clips)), "1440p");
        assert_eq!(
            rescaling_text(videos(Some(2160)), Some(&clips)),
            NO_RESCALING
        );
        assert_eq!(rescaling_text(videos(Some(2160)), None), "4K");
        assert_eq!(rescaling_text(videos(None), Some(&clips)), NO_RESCALING);
        assert_eq!(rescaling_text(videos(None), None), NO_RESCALING);
    }

    #[test]
    fn the_button_says_what_it_shrinks() {
        assert_eq!(shrink_label(HeavyKind::Pictures, 1), "Shrink 1 Photo");
        assert_eq!(shrink_label(HeavyKind::Videos, 12), "Shrink 12 Videos");
        assert_eq!(
            shrink_label(HeavyKind::Pictures, 1_200),
            "Shrink 1,200 Photos"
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
