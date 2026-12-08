// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Rotating videos: unlike a photo's, a video's turn is written in its
//! file, so it asks first. Once the user agrees, each video is copied
//! with its new orientation in the background, nothing re-encoded, and
//! the copy takes its place; the originals go to the Trash, and undo puts
//! them all back ([`LibraryChange::PutBack`]). A note says when it starts,
//! then what was turned and what was kept, and why.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use super::{Navigation, heavy::sentence_start};
use crate::{
    format,
    source::{ItemId, LibraryChange, LocalFuture, ShrinkReport, Turn},
    undo::{Entry, Step},
};

/// The confirmation's message and detail, for `count` videos turned
/// `turn`.
pub(crate) fn confirmation_text(count: usize, turn: Turn) -> (String, String) {
    let videos = format::photos_and_videos(0, count as u32);
    (
        format!("Rotate {videos} {}?", way(turn)),
        "Glister writes each video again, turned, without re-encoding it. The originals go to \
         the Trash and can be restored for 30 days."
            .to_owned(),
    )
}

fn way(turn: Turn) -> &'static str {
    match turn {
        Turn::Left => "left",
        Turn::Right => "right",
    }
}

/// Asks, over `parent`, whether to turn `count` videos `turn`. Cancel is
/// the default. Completes with the answer.
fn confirm(parent: Option<gtk::Window>, count: usize, turn: Turn) -> LocalFuture<bool> {
    let (message, detail) = confirmation_text(count, turn);
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["Cancel", "Rotate"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What turning videos `turn` did, as the history says it, and the note
/// when it kept any, with why.
fn report_text(report: &ShrinkReport, turn: Turn) -> (String, Option<String>) {
    let done = format!(
        "rotated {} {}",
        format::photos_and_videos(0, report.replaced.len() as u32),
        way(turn)
    );
    if report.kept.is_empty() {
        return (done, None);
    }
    let mut reasons: Vec<&str> = report.kept.iter().map(|(_, why)| why.as_str()).collect();
    reasons.sort_unstable();
    reasons.dedup();
    let first = if report.replaced.is_empty() {
        "No video was rotated.".to_owned()
    } else {
        format!("{}; the originals are in the Trash.", sentence_start(&done))
    };
    let note = format!(
        "{first} Kept {}: {}.",
        format::photos_and_videos(0, report.kept.len() as u32),
        reasons.join("; ")
    );
    (done, Some(note))
}

impl Navigation {
    /// Turns the videos `ids` a quarter `turn`, once the user agrees, as
    /// the module says.
    pub(super) fn turn_videos(self: &Rc<Self>, ids: Vec<ItemId>, turn: Turn) {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm(parent, ids.len(), turn).await {
                return;
            }
            let Some(turning) = navigation
                .upgrade()
                .map(|navigation| navigation.start_turning(ids, turn))
            else {
                return;
            };
            let report = turning.await;
            if let Some(navigation) = navigation.upgrade() {
                match report {
                    Ok(report) => navigation.videos_turned(&report, turn),
                    Err(error) => navigation.notifications.show(&error),
                }
            }
        });
    }

    fn start_turning(
        &self,
        ids: Vec<ItemId>,
        turn: Turn,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        // One job replacing files at a time.
        let when = if self.shrinking.borrow().is_some() {
            "once shrinking has ended"
        } else {
            "in the background"
        };
        self.notifications.show(&format!(
            "Rotating {} {when}…",
            format::photos_and_videos(0, ids.len() as u32)
        ));
        self.source.turn_videos(ids, turn)
    }

    /// Says what turning videos `turn` did; offers to undo it.
    fn videos_turned(self: &Rc<Self>, report: &ShrinkReport, turn: Turn) {
        let (what, note) = report_text(report, turn);
        let files: Vec<ItemId> = report.replaced.iter().map(|(_, file)| *file).collect();
        if !files.is_empty() {
            // The timeline is read again by the source; the Trash holds
            // the originals now. The viewer plays the new files.
            let turned: Vec<ItemId> = report.replaced.iter().map(|(item, _)| *item).collect();
            self.turned(&turned);
            glib::spawn_future_local(self.read_trash());
            self.record(
                Entry {
                    what,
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
    fn the_note_says_what_was_turned_and_kept() {
        let mut report = ShrinkReport {
            replaced: vec![(ItemId(1), ItemId(10)), (ItemId(2), ItemId(11))],
            ..ShrinkReport::default()
        };
        assert_eq!(
            report_text(&report, Turn::Right),
            ("rotated 2 videos right".to_owned(), None)
        );
        report.kept = vec![(ItemId(3), "refused: not MP4".to_owned())];
        assert_eq!(
            report_text(&report, Turn::Left).1.as_deref(),
            Some(
                "Rotated 2 videos left; the originals are in the Trash. Kept 1 video: refused: \
                 not MP4."
            )
        );
        report.replaced.clear();
        assert_eq!(
            report_text(&report, Turn::Left).1.as_deref(),
            Some("No video was rotated. Kept 1 video: refused: not MP4.")
        );
    }
}
