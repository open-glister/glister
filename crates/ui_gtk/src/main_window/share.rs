// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Sharing the selection or the picture viewed ([`crate::share`]): what
//! the selection's actions, the viewer's Share menu, Ctrl+C and a drag do.
//! "Export to a folder…" opens "Export…". The others hand what is shown:
//! an item shown as its file says leaves as its original, and a photo
//! shown otherwise (edited in Shotwell, rotated in Glister) as a copy made
//! as Export makes it. With "Remove location" on in Settings, e-mail and
//! "Open with…" hand copies of every photo, without location. Whether
//! sharing applies (out of the Trash, no original missing) is decided
//! before, where the actions are enabled.

use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use gtk::{gdk, gio, glib, prelude::*};

use super::Navigation;
use crate::{
    albums::items_text,
    export_dialog::{progress_text, report_notes},
    import_page::counted,
    selection_actions::Action,
    share::{self, Share},
    source::{ExportMetadata, ExportSettings, ItemId, LocalFuture, MediaKind, TimelineItem},
    timeline_view::TimelineView,
};

/// How pictures leave for one way of sharing them.
struct Leaving {
    /// Handed as they are: items shown as their file says.
    originals: Vec<PathBuf>,
    /// Photos copied first, as Export copies them.
    copied: Vec<ItemId>,
    /// What the copies keep.
    metadata: ExportMetadata,
    /// Videos left out: Glister cannot remove their location.
    videos_left_out: u32,
}

/// Copies made for a share, in a folder of their own.
struct Copies {
    folder: PathBuf,
    files: Vec<PathBuf>,
}

impl Navigation {
    /// The originals of `items`, in their order; `None` unless the library
    /// knows the file of each.
    fn originals(&self, items: &[TimelineItem]) -> Option<Vec<PathBuf>> {
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let files = self.source.originals(&ids);
        (!files.is_empty() && files.len() == ids.len()).then_some(files)
    }

    /// How `items` leave for `share`: as their originals, but the photos
    /// shown otherwise than their file says, which are copied with their
    /// metadata; and, without location while Settings say so, every photo
    /// copied and the videos left out. `None` unless the library knows the
    /// file of each.
    fn leaving(&self, share: Share, items: &[TimelineItem]) -> Option<Leaving> {
        let originals = self.originals(items)?;
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let edited = self.source.edited(&ids);
        let without_location = self.remove_location.get() && share.may_remove_location();
        let mut leaving = Leaving {
            originals: Vec::new(),
            copied: Vec::new(),
            metadata: if without_location {
                ExportMetadata::WithoutLocation
            } else {
                ExportMetadata::Everything
            },
            videos_left_out: 0,
        };
        for (item, original) in items.iter().zip(originals) {
            if item.kind == MediaKind::Photo && (without_location || edited.contains(&item.id)) {
                leaving.copied.push(item.id);
            } else if without_location {
                leaving.videos_left_out += 1;
            } else {
                leaving.originals.push(original);
            }
        }
        Some(leaving)
    }

    /// What a drag of the selection out of `view` offers, while the
    /// selection can be shared.
    pub(super) fn drag_content(
        self: &Rc<Self>,
        view: &TimelineView,
    ) -> Option<gdk::ContentProvider> {
        if !self.selection.is_enabled(Action::Share(Share::Copy)) {
            return None;
        }
        self.content(&view.selected_items())
    }

    /// What a drag or a copy of `items` offers: their files as a file
    /// list, the copies of those shown otherwise made only once another
    /// application reads it. `None` unless the library knows the file of
    /// each.
    pub(super) fn content(self: &Rc<Self>, items: &[TimelineItem]) -> Option<gdk::ContentProvider> {
        let leaving = self.leaving(Share::Copy, items)?;
        if leaving.copied.is_empty() {
            return Some(share::content(&leaving.originals));
        }
        let navigation = Rc::downgrade(self);
        let make = move || -> LocalFuture<Result<Vec<PathBuf>, String>> {
            let Some(navigation) = navigation.upgrade() else {
                return Box::pin(std::future::ready(Err("The window is closed.".to_owned())));
            };
            let copying = navigation.make_copies(leaving.copied, leaving.metadata, None);
            Box::pin(async move { copying.await.map(|copies| copies.files) })
        };
        Some(share::content_later(leaving.originals, Box::new(make)))
    }

    /// Shares `items` as `share` says: exporting opens "Export…", the
    /// others hand what [`Self::leaving`] says. The note says what went
    /// wrong.
    pub(super) fn share(self: &Rc<Self>, share: Share, items: Vec<TimelineItem>) {
        if share == Share::Export {
            self.export(items);
            return;
        }
        let Some(leaving) = self.leaving(share, &items) else {
            self.notifications
                .show("The library does not know the files of these pictures.");
            return;
        };
        glister_profiler::profile!(
            "share: {} for {} items, {} copied",
            share.name(),
            items.len(),
            leaving.copied.len()
        );
        if share == Share::Copy {
            let Some(copied) = self.content(&items) else {
                return;
            };
            match self.stack.clipboard().set_content(Some(&copied)) {
                Ok(()) => self
                    .notifications
                    .show(&format!("Copied {}.", items_text(&items))),
                Err(error) => self.notifications.show(&format!("Cannot copy: {error}")),
            }
            return;
        }
        let videos = leaving.videos_left_out;
        let left_out = format!(
            "{} left out: Glister cannot remove a video's location.",
            counted(videos, "video", "videos")
        );
        if leaving.copied.is_empty() && leaving.originals.is_empty() {
            let them = if videos == 1 { "it" } else { "them" };
            self.notifications.show(&format!(
                "{left_out} Turn off Remove location in Settings to send {them}."
            ));
            return;
        }
        if leaving.copied.is_empty() {
            self.hand_over(share, leaving.originals, || {});
            return;
        }
        let also = (videos > 0).then_some(left_out);
        let copying = self.make_copies(leaving.copied, leaving.metadata, also);
        let mut files = leaving.originals;
        let navigation = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let copies = copying.await;
            let Some(navigation) = navigation.upgrade() else {
                if let Ok(copies) = copies {
                    discard(copies.folder);
                }
                return;
            };
            let Ok(copies) = copies else {
                return;
            };
            files.extend(copies.files);
            let folder = copies.folder;
            navigation.hand_over(share, files, move || discard(folder));
        });
    }

    /// Opens the folder of `item`'s original in the file manager.
    pub(super) fn show_in_folder(self: &Rc<Self>, item: &TimelineItem) {
        if let Some(mut files) = self.originals(std::slice::from_ref(item)) {
            self.show_file_in_folder(files.swap_remove(0));
        }
    }

    /// Opens the folder of `file` in the file manager, `file` selected.
    pub(super) fn show_file_in_folder(self: &Rc<Self>, file: PathBuf) {
        let parent = self.stack.root().and_downcast::<gtk::Window>();
        let asked = self.desktop.show_in_folder(parent, file);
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

    /// Makes copies of the `photos` as Export makes them, at full size,
    /// keeping what `metadata` says, off the main loop and in a new folder
    /// of their own, saying how far it is and what went wrong, `also` after
    /// the copies made. Resolves to the copies made, in the photos' order,
    /// or to why none was.
    fn make_copies(
        self: &Rc<Self>,
        photos: Vec<ItemId>,
        metadata: ExportMetadata,
        also: Option<String>,
    ) -> LocalFuture<Result<Copies, String>> {
        let (making, made, cannot) = if metadata == ExportMetadata::WithoutLocation {
            (
                "Removing the location",
                "without location",
                "Cannot make copies without location",
            )
        } else {
            (
                "Copying the edited photos",
                "as shown",
                "Cannot copy the edited photos",
            )
        };
        self.notifications.show(&format!("{making}…"));
        let navigation = Rc::downgrade(self);
        Box::pin(async move {
            let fail = |navigation: &Navigation, error: String| {
                let error = format!("{cannot}: {error}");
                navigation.notifications.show(&error);
                Err(error)
            };
            let root = navigation
                .upgrade()
                .map(|strong| strong.copies.clone())
                .ok_or_else(|| "The window is closed.".to_owned())?;
            let folder =
                gio::spawn_blocking(move || share::new_copies_folder(&root, share::oldest_kept()))
                    .await;
            let strong = navigation
                .upgrade()
                .ok_or_else(|| "The window is closed.".to_owned())?;
            let folder = match folder {
                Ok(Ok(folder)) => folder,
                Ok(Err(error)) => return fail(&strong, error.to_string()),
                Err(_) => return fail(&strong, "the copy stopped.".to_owned()),
            };
            let notifications = strong.notifications.clone();
            let copying = strong.source.export(
                photos,
                ExportSettings {
                    long_edge: None,
                    video_height: None,
                    quality: share::COPY_QUALITY,
                    metadata,
                    folder: folder.clone(),
                },
                Box::new(move |done| {
                    notifications.show(&format!("{making}: {}…", progress_text(done)));
                }),
                Arc::new(AtomicBool::new(false)),
            );
            drop(strong);
            let report = copying.await;
            let Some(navigation) = navigation.upgrade() else {
                discard(folder);
                return Err("The window is closed.".to_owned());
            };
            match report {
                Ok(report) if !report.copies.is_empty() => {
                    let mut note = format!(
                        "Made {} {made}.",
                        counted(report.copies.len() as u32, "copy", "copies")
                    );
                    if let Some(also) = also {
                        note = format!("{note} {also}");
                    }
                    let details = report_notes(&report);
                    if !details.is_empty() {
                        note = format!("{note} {}", details.replace('\n', " "));
                    }
                    navigation.notifications.show(&note);
                    Ok(Copies {
                        folder,
                        files: report.copies,
                    })
                }
                Ok(report) => {
                    discard(folder);
                    fail(&navigation, report_notes(&report))
                }
                Err(error) => {
                    discard(folder);
                    fail(&navigation, error)
                }
            }
        })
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
