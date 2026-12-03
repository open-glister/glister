// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the Trash asks and says: the confirmation, with a count, before
//! anything is deleted for good, and what a deletion did. Moving to the
//! Trash asks nothing, because it can be undone. The main window does the
//! changes (`main_window`).

use crate::{
    albums::items_text,
    source::{LocalFuture, TimelineItem},
};

/// Asks, over `parent`, whether to delete `items` for good; `all`, they
/// are the whole Trash. Cancel is the default. Completes with the answer.
pub fn confirm_delete(
    parent: Option<gtk::Window>,
    items: &[TimelineItem],
    all: bool,
) -> LocalFuture<bool> {
    let what = items_text(items);
    let (message, detail, delete) = if all {
        (
            "Empty the Trash?".to_owned(),
            format!(
                "The {what} in the Trash will be deleted from disk for good. This cannot be \
                 undone."
            ),
            "Empty Trash",
        )
    } else {
        (
            format!("Permanently delete {what}?"),
            "Their files will be deleted from disk for good. This cannot be undone.".to_owned(),
            "Delete",
        )
    };
    let dialog = gtk::AlertDialog::builder()
        .message(message)
        .detail(detail)
        .buttons(["Cancel", delete])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What deleting for good did: `deleted` are gone, `kept` stay in the
/// Trash.
pub fn deleted_note(deleted: &[TimelineItem], kept: &[TimelineItem]) -> String {
    let kept_note = (!kept.is_empty()).then(|| {
        format!(
            "{} could not be deleted and {} in the Trash.",
            items_text(kept),
            if kept.len() == 1 { "stays" } else { "stay" }
        )
    });
    match (deleted.is_empty(), kept_note) {
        (false, None) => format!("Deleted {} for good.", items_text(deleted)),
        (false, Some(kept)) => format!("Deleted {} for good. {kept}", items_text(deleted)),
        (true, Some(kept)) => kept,
        (true, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::generate_items, source::MediaKind};

    #[test]
    fn the_note_says_what_went_and_what_stays() {
        let items = generate_items(200, 3);
        let photos: Vec<TimelineItem> = items
            .iter()
            .filter(|item| item.kind == MediaKind::Photo)
            .take(3)
            .cloned()
            .collect();
        let video: Vec<TimelineItem> = items
            .iter()
            .filter(|item| item.kind != MediaKind::Photo)
            .take(1)
            .cloned()
            .collect();

        assert_eq!(deleted_note(&photos, &[]), "Deleted 3 photos for good.");
        assert_eq!(
            deleted_note(&photos[..2], &video),
            "Deleted 2 photos for good. 1 video could not be deleted and stays in the Trash."
        );
        assert_eq!(
            deleted_note(&[], &photos[..2]),
            "2 photos could not be deleted and stay in the Trash."
        );
    }
}
