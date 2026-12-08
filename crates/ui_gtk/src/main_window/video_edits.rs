// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Editing videos, turned or trimmed: unlike a photo's, a video's edit is
//! written in its file, so it asks first. Once the user agrees, each
//! video is copied with the edit made in the background, nothing
//! re-encoded, and the copy takes its place; the originals go to the
//! Trash, and undo puts them all back ([`LibraryChange::PutBack`]). A note
//! says when it starts, then what was edited and what was kept, and why.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use super::{Navigation, heavy::sentence_start};
use crate::{
    format,
    source::{ItemId, LibraryChange, LocalFuture, ShrinkReport, Turn, VideoEdit},
    undo::{Entry, Step},
};

/// The confirmation's message, detail and button, for `edit` made to
/// `count` videos.
pub(crate) fn confirmation_text(count: usize, edit: &VideoEdit) -> (String, String, &'static str) {
    let videos = format::photos_and_videos(0, count as u32);
    match edit {
        VideoEdit::Turn(turn) => (
            format!("Rotate {videos} {}?", way(*turn)),
            "Glister writes each video again, turned, without re-encoding it. The originals go \
             to the Trash and can be restored for 30 days."
                .to_owned(),
            "Rotate",
        ),
        VideoEdit::Trim { kept, .. } => (
            format!(
                "Trim {videos} to {}–{}?",
                format::duration(kept.start),
                format::duration(kept.end)
            ),
            "Glister cuts without re-encoding when the video's keyframes fall within a second \
             of your marks, so up to a second more may stay at each end. Otherwise it \
             re-encodes exactly the part you chose, with the Heavy files settings, at its own \
             resolution. The original goes to the Trash and can be restored for 30 days."
                .to_owned(),
            "Trim",
        ),
    }
}

fn way(turn: Turn) -> &'static str {
    match turn {
        Turn::Left => "left",
        Turn::Right => "right",
    }
}

/// What making `edit` is called: "rotated 2 videos right".
fn done_text(count: usize, edit: &VideoEdit) -> String {
    let videos = format::photos_and_videos(0, count as u32);
    match edit {
        VideoEdit::Turn(turn) => format!("rotated {videos} {}", way(*turn)),
        VideoEdit::Trim { .. } => format!("trimmed {videos}"),
    }
}

/// Asks, over `parent`, whether to make `edit` to `count` videos. Cancel
/// is the default. Completes with the answer.
fn confirm(parent: Option<gtk::Window>, count: usize, edit: &VideoEdit) -> LocalFuture<bool> {
    let (message, detail, button) = confirmation_text(count, edit);
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["Cancel", button])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What making `edit` did, as the history says it, and the note when it
/// kept any video, with why.
fn report_text(report: &ShrinkReport, edit: &VideoEdit) -> (String, Option<String>) {
    let done = done_text(report.replaced.len(), edit);
    if report.kept.is_empty() {
        return (done, None);
    }
    let mut reasons: Vec<&str> = report.kept.iter().map(|(_, why)| why.as_str()).collect();
    reasons.sort_unstable();
    reasons.dedup();
    let first = if report.replaced.is_empty() {
        let verb = match edit {
            VideoEdit::Turn(_) => "rotated",
            VideoEdit::Trim { .. } => "trimmed",
        };
        format!("No video was {verb}.")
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
    /// Makes `edit` to the videos `ids`, once the user agrees, as the
    /// module says.
    pub(super) fn edit_videos(self: &Rc<Self>, ids: Vec<ItemId>, edit: VideoEdit) {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if !confirm(parent, ids.len(), &edit).await {
                return;
            }
            let Some(editing) = navigation
                .upgrade()
                .map(|navigation| navigation.start_editing(ids, edit.clone()))
            else {
                return;
            };
            let report = editing.await;
            if let Some(navigation) = navigation.upgrade() {
                match report {
                    Ok(report) => navigation.videos_edited(&report, &edit),
                    Err(error) => navigation.notifications.show(&error),
                }
            }
        });
    }

    fn start_editing(
        &self,
        ids: Vec<ItemId>,
        edit: VideoEdit,
    ) -> LocalFuture<Result<ShrinkReport, String>> {
        // One job replacing files at a time.
        let when = if self.shrinking.borrow().is_some() {
            "once shrinking has ended"
        } else {
            "in the background"
        };
        let verb = match edit {
            VideoEdit::Turn(_) => "Rotating",
            VideoEdit::Trim { .. } => "Trimming",
        };
        self.notifications.show(&format!(
            "{verb} {} {when}…",
            format::photos_and_videos(0, ids.len() as u32)
        ));
        self.source.edit_videos(ids, edit)
    }

    /// Says what making `edit` did; offers to undo it.
    fn videos_edited(self: &Rc<Self>, report: &ShrinkReport, edit: &VideoEdit) {
        let (what, note) = report_text(report, edit);
        let files: Vec<ItemId> = report.replaced.iter().map(|(_, file)| *file).collect();
        if !files.is_empty() {
            // The timeline is read again by the source; the Trash holds
            // the originals now. The viewer plays the new files.
            let edited: Vec<ItemId> = report.replaced.iter().map(|(item, _)| *item).collect();
            match edit {
                VideoEdit::Turn(_) => self.turned(&edited),
                VideoEdit::Trim { .. } => {
                    crate::thumbnails::forget_all();
                    self.viewer.replaced(&edited.into_iter().collect());
                }
            }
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
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_note_says_what_was_turned_and_kept() {
        let mut report = ShrinkReport {
            replaced: vec![(ItemId(1), ItemId(10)), (ItemId(2), ItemId(11))],
            ..ShrinkReport::default()
        };
        assert_eq!(
            report_text(&report, &VideoEdit::Turn(Turn::Right)),
            ("rotated 2 videos right".to_owned(), None)
        );
        report.kept = vec![(ItemId(3), "refused: not MP4".to_owned())];
        assert_eq!(
            report_text(&report, &VideoEdit::Turn(Turn::Left))
                .1
                .as_deref(),
            Some(
                "Rotated 2 videos left; the originals are in the Trash. Kept 1 video: refused: \
                 not MP4."
            )
        );
        report.replaced.clear();
        assert_eq!(
            report_text(&report, &VideoEdit::Turn(Turn::Left))
                .1
                .as_deref(),
            Some("No video was rotated. Kept 1 video: refused: not MP4.")
        );
        let trim = VideoEdit::Trim {
            file: "/home/user/Videos/a.mp4".into(),
            kept: Duration::from_secs(3)..Duration::from_secs(72),
        };
        assert_eq!(
            report_text(&report, &trim).1.as_deref(),
            Some("No video was trimmed. Kept 1 video: refused: not MP4.")
        );
        assert_eq!(confirmation_text(1, &trim).0, "Trim 1 video to 0:03–1:12?");
    }
}
