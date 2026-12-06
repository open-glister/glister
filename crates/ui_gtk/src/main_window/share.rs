// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing the selection or the picture viewed ([`crate::share`]): what
//! the selection's actions, the viewer's Share menu, Ctrl+C and a drag out
//! of a timeline do. "Export to a folder…" opens "Export…"; the others
//! hand the originals the library knows, but e-mail and "Open with…" with
//! "Remove location" on in Settings, which hand copies made without it. Whether sharing applies (out of the Trash, no original
//! missing) is decided before, where the actions are enabled.

use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use gtk::{gdk, gio, glib, prelude::*};

use super::Navigation;
use crate::{
    albums::items_text,
    export_dialog::{progress_text, report_details},
    import_page::counted,
    selection_actions::Action,
    share::{self, Share},
    source::{ExportMetadata, ExportSettings, ItemId, MediaKind, TimelineItem},
    timeline_view::TimelineView,
};

impl Navigation {
    /// The originals of `items`, in their order; `None` unless the library
    /// knows the file of each.
    fn originals(&self, items: &[TimelineItem]) -> Option<Vec<PathBuf>> {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let files = self.source.originals(&ids);
        (!files.is_empty() && files.len() == ids.len()).then_some(files)
    }

    /// What a drag of the selection out of `view` offers: its originals,
    /// while the selection can be shared.
    pub(super) fn drag_content(&self, view: &TimelineView) -> Option<gdk::ContentProvider> {
        if !self.selection.is_enabled(Action::Share(Share::Copy)) {
            return None;
        }
        self.originals(&view.selected_items())
            .map(|files| share::content(&files))
    }

    /// Shares `items` as `share` says: exporting opens "Export…"; e-mail
    /// and "Open with…" hand copies without location while Settings say
    /// so, the others the originals. The note says what went wrong.
    pub(super) fn share(self: &Rc<Self>, share: Share, items: Vec<TimelineItem>) {
        if share == Share::Export {
            self.export(items);
            return;
        }
        if self.remove_location.get() && share.may_remove_location() {
            self.share_copies(share, items);
            return;
        }
        let Some(files) = self.originals(&items) else {
            self.notifications
                .show("The library does not know the files of these pictures.");
            return;
        };
        glister_profiler::profile!("share: {} for {} items", share.name(), items.len());
        if share == Share::Copy {
            let copied = share::content(&files);
            match self.stack.clipboard().set_content(Some(&copied)) {
                Ok(()) => self
                    .notifications
                    .show(&format!("Copied the originals of {}.", items_text(&items))),
                Err(error) => self.notifications.show(&format!("Cannot copy: {error}")),
            }
            return;
        }
        self.hand_over(share, files, || {});
    }

    /// Opens the folder of `item`'s original in the file manager.
    pub(super) fn show_in_folder(self: &Rc<Self>, item: &TimelineItem) {
        let Some(files) = self.originals(std::slice::from_ref(item)) else {
            return;
        };
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let asked = self.desktop.show_in_folder(parent, files[0].clone());
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(error) = asked.await
                && let Some(navigation) = navigation.upgrade()
            {
                navigation
                    .notifications
                    .show(&format!("Cannot show its folder: {error}"));
            }
        });
    }

    /// Hands `files` to the desktop as `share` says; if it refuses them,
    /// notes why and runs `refused`.
    fn hand_over(
        self: &Rc<Self>,
        share: Share,
        files: Vec<PathBuf>,
        refused: impl FnOnce() + 'static,
    ) {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let first = files[0].clone();
        let (asked, failure) = match share {
            Share::Email => (self.desktop.email(parent, files), "Cannot write an email"),
            Share::OpenWith => (self.desktop.open_with(parent, first), "Cannot open it"),
            Share::Wallpaper => (
                self.desktop.set_wallpaper(parent, first),
                "Cannot set the wallpaper",
            ),
            Share::Copy | Share::Export => return,
        };
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            if let Err(error) = asked.await {
                refused();
                if let Some(navigation) = navigation.upgrade() {
                    navigation
                        .notifications
                        .show(&format!("{failure}: {error}"));
                }
            }
        });
    }

    /// Makes copies of the photos among `items` without their location,
    /// off the main loop and in a new folder of their own, saying how far
    /// it is, then hands them over as `share` says. Videos are left out:
    /// their location cannot be removed.
    fn share_copies(self: &Rc<Self>, share: Share, items: Vec<TimelineItem>) {
        let photos: Vec<ItemId> = items
            .iter()
            .filter(|item| item.kind == MediaKind::Photo)
            .map(|item| item.id)
            .collect();
        let videos = (items.len() - photos.len()) as u32;
        let left_out = format!(
            "{} left out: Glister cannot remove a video's location.",
            counted(videos, "video", "videos")
        );
        if photos.is_empty() {
            let them = if videos == 1 { "it" } else { "them" };
            self.notifications.show(&format!(
                "{left_out} Turn off Remove location in Settings to send {them}."
            ));
            return;
        }
        glister_profiler::profile!(
            "share: {} for {} photos, without location",
            share.name(),
            photos.len()
        );
        self.notifications.show("Removing the location…");
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(root) = navigation.upgrade().map(|strong| strong.copies.clone()) else {
                return;
            };
            let made =
                gio::spawn_blocking(move || share::new_copies_folder(&root, share::oldest_kept()))
                    .await;
            let Some(strong) = navigation.upgrade() else {
                return;
            };
            let folder = match made {
                Ok(Ok(folder)) => folder,
                Ok(Err(error)) => {
                    strong
                        .notifications
                        .show(&format!("Cannot make copies without location: {error}"));
                    return;
                }
                Err(_) => return,
            };
            let notifications = strong.notifications.clone();
            let copying = strong.source.export(
                photos,
                ExportSettings {
                    long_edge: None,
                    quality: share::COPY_QUALITY,
                    metadata: ExportMetadata::WithoutLocation,
                    folder: folder.clone(),
                },
                Box::new(move |done| {
                    notifications.show(&format!("Removing the location: {}…", progress_text(done)));
                }),
                Arc::new(AtomicBool::new(false)),
            );
            drop(strong);
            let report = copying.await;
            let Some(navigation) = navigation.upgrade() else {
                discard(folder);
                return;
            };
            match report {
                Ok(report) if !report.copies.is_empty() => {
                    let made = counted(report.copies.len() as u32, "copy", "copies");
                    let mut note = format!("Made {made} without location.");
                    if videos > 0 {
                        note = format!("{note} {left_out}");
                    }
                    let details = report_details(&report);
                    if !details.is_empty() {
                        note = format!("{note} {}", details.replace('\n', " "));
                    }
                    navigation.notifications.show(&note);
                    navigation.hand_over(share, report.copies, move || discard(folder));
                }
                Ok(report) => {
                    discard(folder);
                    navigation.notifications.show(&format!(
                        "Cannot make copies without location. {}",
                        report_details(&report)
                    ));
                }
                Err(error) => {
                    discard(folder);
                    navigation
                        .notifications
                        .show(&format!("Cannot make copies without location: {error}"));
                }
            }
        });
    }
}

/// Removes `folder`, copies made for a share nothing will read, away from
/// the main loop.
fn discard(folder: PathBuf) {
    drop(gio::spawn_blocking(move || share::remove_set(&folder)));
}

/// Removes the copies under `root` kept longer than
/// [`share::COPIES_KEPT`], away from the main loop.
pub(super) fn remove_old_copies(root: PathBuf) {
    drop(gio::spawn_blocking(move || {
        share::remove_copies_before(&root, share::oldest_kept());
    }));
}
