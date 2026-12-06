// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings: the library folder, where imports are copied, changed once
//! the folder moved, and searched for files the library does not hold;
//! and whether Glister leaves the files where they are or keeps them
//! organised in Year/Month/Day folders, with the progress of the moves.
//!
//! The moves an interrupted run left are finished as the window opens,
//! and a library kept organised is organised then: [`LibrarySettings`]
//! starts [`LibrarySource::organise`] once built.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gtk::{glib, prelude::*};

use crate::{
    import_page::counted,
    notifications::Notifications,
    sidebar::thousands,
    source::{FolderScanStep, FoundFiles, LibrarySource, OrganiseProgress, OrganiseReport},
};

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

/// What the folder's field says while there is no folder yet.
const NO_FOLDER: &str = "None yet: one is chosen at the first import";

/// "12 photos and videos added where they are." and the rest, one fact a
/// line.
fn found_text(found: &FoundFiles) -> String {
    let mut lines = vec![if found.added == 0 {
        "No new photos or videos found.".to_owned()
    } else {
        format!(
            "{} added where {}.",
            counted(found.added, "photo or video", "photos and videos"),
            if found.added == 1 {
                "it is"
            } else {
                "they are"
            }
        )
    }];
    if found.in_library > 0 {
        lines.push(format!(
            "{} holding what the library holds already, left out.",
            counted(found.in_library, "file", "files")
        ));
    }
    if found.unreadable > 0 {
        lines.push(format!(
            "{} could not be read.",
            thousands(found.unreadable as usize)
        ));
    }
    if found.cancelled {
        lines.push("Stopped: the other files were not added.".to_owned());
    }
    lines.join("\n")
}

/// What a run did, one fact a line; `None` if it had nothing to do.
fn report_text(report: &OrganiseReport) -> Option<String> {
    let mut lines = Vec::new();
    if report.moved > 0 {
        lines.push(format!(
            "{} moved into {} day folder.",
            counted(report.moved, "file", "files"),
            if report.moved == 1 { "its" } else { "their" }
        ));
    }
    if report.missing > 0 {
        lines.push(format!(
            "{} missing, left as they are.",
            counted(report.missing, "file is", "files are")
        ));
    }
    for failure in &report.failed {
        lines.push(match &failure.error {
            Some(error) => format!(
                "{} {}: {error}.",
                thousands(failure.count as usize),
                failure.reason
            ),
            None => format!("{} {}.", thousands(failure.count as usize), failure.reason),
        });
    }
    if report.stopped {
        lines.push("Stopped: the other files move the next time Glister starts.".to_owned());
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The Library section of the settings.
pub struct LibrarySettings {
    /// The section: its heading and its cards.
    pub widget: gtk::Box,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// The folder's path, read-only: changed with [`Self::change`].
    folder: gtk::Entry,
    change: gtk::Button,
    look: gtk::Button,
    found: gtk::Label,
    leave: gtk::CheckButton,
    organise: gtk::CheckButton,
    moving: gtk::Box,
    progress: gtk::ProgressBar,
    pause: gtk::Button,
    stop: gtk::Button,
    status: gtk::Label,
    /// The current folder, once read.
    current: RefCell<Option<PathBuf>>,
    /// While the mode is shown, not chosen: its toggles are ignored.
    showing: Cell<bool>,
    /// The pause and stop of the run under way.
    run: RefCell<Option<(Arc<AtomicBool>, Arc<AtomicBool>)>>,
    /// Whether another run is due once the one under way ends.
    again: Cell<bool>,
    /// Whether a search or a folder change is under way.
    busy: Cell<bool>,
}

impl LibrarySettings {
    pub fn new(
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
        heading: gtk::Label,
    ) -> Rc<Self> {
        // A path field and its button, as a file chooser shows them; the
        // path can be selected and copied, not typed.
        let folder = gtk::Entry::new();
        folder.set_editable(false);
        folder.set_hexpand(true);
        folder.set_placeholder_text(Some(NO_FOLDER));
        folder.set_primary_icon_name(Some("folder-symbolic"));
        folder.update_property(&[gtk::accessible::Property::Label("Library folder")]);
        let change = gtk::Button::with_label("Change Folder…");
        let path_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        path_row.add_css_class("linked");
        path_row.append(&folder);
        path_row.append(&change);
        let look = gtk::Button::with_label("Look for New Files");
        look.set_halign(gtk::Align::Start);
        let found = label("", "scan-status");
        found.set_visible(false);
        let folder_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        folder_card.add_css_class("settings-card");
        folder_card.append(&label("Library folder", "settings-title"));
        folder_card.append(&path_row);
        folder_card.append(&label(
            "Imports are copied into this folder. If you moved it, or copied it to another \
             disk, choose it where it is now: Glister finds your photos and videos there, and \
             moves nothing. \u{201c}Look for New Files\u{201d} adds those put in it without \
             Glister, where they are.",
            "card-subtitle",
        ));
        folder_card.append(&look);
        folder_card.append(&found);

        let leave = gtk::CheckButton::with_label("Don\u{2019}t touch my files");
        let organise = gtk::CheckButton::with_label("Keep my library organised");
        organise.set_group(Some(&leave));
        leave.set_active(true);
        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.set_hexpand(true);
        progress.set_valign(gtk::Align::Center);
        let pause = gtk::Button::with_label("Pause");
        let stop = gtk::Button::with_label("Stop");
        let moving = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        moving.append(&progress);
        moving.append(&pause);
        moving.append(&stop);
        moving.set_visible(false);
        let status = label("", "scan-status");
        status.set_visible(false);
        let mode_card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        mode_card.add_css_class("settings-card");
        mode_card.append(&leave);
        mode_card.append(&label(
            "Glister never moves or renames a file in the library. Imports are still copied \
             into Year/Month/Day folders.",
            "card-subtitle",
        ));
        mode_card.append(&organise);
        mode_card.append(&label(
            "Glister moves each photo and video, with its XMP sidecar, into the \
             Year/Month/Day folder of the date it was taken, inside the library folder. \
             Nothing is copied or replaced.",
            "card-subtitle",
        ));
        mode_card.append(&moving);
        mode_card.append(&status);

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.append(&heading);
        widget.append(&folder_card);
        widget.append(&mode_card);

        let page = Rc::new(Self {
            widget,
            source,
            notifications: notifications.clone(),
            folder,
            change,
            look,
            found,
            leave,
            organise,
            moving,
            progress,
            pause,
            stop,
            status,
            current: RefCell::default(),
            showing: Cell::new(false),
            run: RefCell::default(),
            again: Cell::new(false),
            busy: Cell::new(false),
        });
        page.connect();
        page.read_folder();
        // The mode is shown once read, and the moves due are made: those
        // a run left unfinished, and those of a library kept organised.
        let (weak, keep) = (Rc::downgrade(&page), page.source.keep_organised());
        glib::spawn_future_local(async move {
            let keep = keep.await;
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.show_mode(keep.unwrap_or(false));
            page.start();
        });
        page
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.organise.connect_toggled(move |organise| {
            if let Some(page) = weak.upgrade()
                && !page.showing.get()
            {
                let on = organise.is_active();
                // The mode changes once chosen and stored.
                page.show_mode(!on);
                page.choose_mode(on);
            }
        });
        let weak = Rc::downgrade(self);
        self.change.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.change_folder();
            }
        });
        let weak = Rc::downgrade(self);
        self.look.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.look_for_new_files();
            }
        });
        let weak = Rc::downgrade(self);
        self.pause.connect_clicked(move |button| {
            if let Some(page) = weak.upgrade()
                && let Some((pause, _)) = page.run.borrow().as_ref()
            {
                let paused = !pause.load(Ordering::Relaxed);
                pause.store(paused, Ordering::Relaxed);
                button.set_label(if paused { "Resume" } else { "Pause" });
            }
        });
        let weak = Rc::downgrade(self);
        self.stop.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.stop_run();
            }
        });
        // The folder may have been chosen at an import meanwhile.
        let weak = Rc::downgrade(self);
        self.widget.connect_map(move |_| {
            if let Some(page) = weak.upgrade() {
                page.read_folder();
            }
        });
    }

    fn read_folder(self: &Rc<Self>) {
        let (weak, folder) = (Rc::downgrade(self), self.source.library_folder());
        glib::spawn_future_local(async move {
            let folder = folder.await;
            if let Some(page) = weak.upgrade() {
                page.show_folder(folder.ok().flatten());
            }
        });
    }

    fn show_folder(&self, folder: Option<PathBuf>) {
        self.folder.set_text(
            &folder
                .as_ref()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default(),
        );
        self.look.set_visible(folder.is_some());
        self.change.set_label(if folder.is_some() {
            "Change Folder…"
        } else {
            "Choose Folder…"
        });
        self.current.replace(folder);
    }

    /// Shows the mode, without choosing it.
    fn show_mode(&self, keep: bool) {
        self.showing.set(true);
        self.organise.set_active(keep);
        self.leave.set_active(!keep);
        self.showing.set(false);
    }

    /// Whether a search or a folder change is under way: the folder's
    /// buttons and the mode wait for it.
    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.update_sensitive();
    }

    /// The folder's buttons and the mode wait for a search, a folder
    /// change and a run of moves: a folder changed while files move would
    /// point items at paths of the old folder. A run is stopped with Stop.
    fn update_sensitive(&self) {
        let busy = self.busy.get() || self.run.borrow().is_some();
        for widget in [
            self.change.upcast_ref::<gtk::Widget>(),
            self.look.upcast_ref(),
            self.leave.upcast_ref(),
            self.organise.upcast_ref(),
        ] {
            widget.set_sensitive(!busy);
        }
    }

    fn parent(&self) -> Option<gtk::Window> {
        self.widget.root().and_downcast::<gtk::Window>()
    }

    /// Keeps the library organised once the user confirms it, or leaves
    /// its files alone at once, stopping the moves under way.
    fn choose_mode(self: &Rc<Self>, keep: bool) {
        let weak = Rc::downgrade(self);
        let confirm = keep.then(|| self.confirm_organising());
        glib::spawn_future_local(async move {
            if let Some(confirm) = confirm
                && !confirm.await
            {
                return;
            }
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.set_busy(true);
            let stored = page.source.set_keep_organised(keep).await;
            page.set_busy(false);
            match stored {
                Ok(()) => {
                    glister_profiler::profile!(
                        "settings: files {}",
                        if keep { "kept organised" } else { "left alone" }
                    );
                    page.show_mode(keep);
                    if keep {
                        page.start();
                    } else {
                        page.stop_run();
                    }
                }
                Err(error) => page.notifications.show(&error),
            }
        });
    }

    /// Asks whether to keep the library organised, saying what moves.
    fn confirm_organising(&self) -> crate::source::LocalFuture<bool> {
        let folder = self.current.borrow().as_ref().map_or_else(
            || "the library folder".to_owned(),
            |folder| folder.display().to_string(),
        );
        let dialog = gtk::AlertDialog::builder()
            .message("Keep the Library Organised?")
            .detail(format!(
                "Glister will move every photo and video of the library, with its XMP \
                 sidecar, into Year/Month/Day folders inside {folder}, by the date it was \
                 taken, or else the date its file was last changed. Files are moved, never \
                 copied or replaced; a name already taken gets a number. Items in the Trash \
                 stay where they are.\n\n\
                 Files imported from Shotwell will no longer be where Shotwell expects them: \
                 Shotwell will show them as missing. Glister never changes Shotwell\u{2019}s \
                 database."
            ))
            .buttons(["Cancel", "Organise Files"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let parent = self.parent();
        Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
    }

    /// Starts a run, or another once the one under way ends.
    fn start(self: &Rc<Self>) {
        if self.run.borrow().is_some() {
            self.again.set(true);
            return;
        }
        let (pause, stop) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        self.run
            .replace(Some((Arc::clone(&pause), Arc::clone(&stop))));
        self.update_sensitive();
        self.pause.set_label("Pause");
        self.pause.set_sensitive(true);
        self.stop.set_sensitive(true);
        let weak = Rc::downgrade(self);
        let shown = weak.clone();
        let run = self.source.organise(
            Box::new(move |done| {
                if let Some(page) = shown.upgrade() {
                    page.show_progress(done);
                }
            }),
            pause,
            stop,
        );
        glib::spawn_future_local(async move {
            let result = run.await;
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.run.replace(None);
            page.update_sensitive();
            page.moving.set_visible(false);
            let text = match result {
                Ok(report) => report_text(&report),
                Err(error) => {
                    page.notifications.show(&error);
                    Some(error)
                }
            };
            page.status.set_visible(text.is_some());
            page.status.set_label(text.as_deref().unwrap_or(""));
            if page.again.replace(false) {
                page.start();
            }
        });
    }

    fn show_progress(&self, done: OrganiseProgress) {
        if done.total == 0 {
            return;
        }
        self.moving.set_visible(true);
        self.status.set_visible(false);
        self.progress
            .set_fraction(f64::from(done.done) / f64::from(done.total));
        self.progress.set_text(Some(&format!(
            "{} of {} moved",
            thousands(done.moved as usize),
            counted(done.total, "file", "files")
        )));
    }

    fn stop_run(&self) {
        self.again.set(false);
        if let Some((_, stop)) = self.run.borrow().as_ref() {
            stop.store(true, Ordering::Relaxed);
            self.pause.set_sensitive(false);
            self.stop.set_sensitive(false);
            self.progress.set_text(Some("Stopping…"));
        }
    }

    /// Asks for the folder the library is in now, and tells the library.
    fn change_folder(self: &Rc<Self>) {
        let chooser = gtk::FileDialog::builder()
            .title("Choose the Library Folder")
            .accept_label("Choose")
            .modal(true)
            .build();
        if let Some(current) = self.current.borrow().as_ref() {
            chooser.set_initial_folder(Some(&gtk::gio::File::for_path(current)));
        }
        let (weak, parent) = (Rc::downgrade(self), self.parent());
        glib::spawn_future_local(async move {
            let Some(folder) = chooser
                .select_folder_future(parent.as_ref())
                .await
                .ok()
                .and_then(|file| file.path())
            else {
                return;
            };
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.set_busy(true);
            let changed = page.source.set_library_folder(folder).await;
            page.set_busy(false);
            match changed {
                Ok(()) => {
                    page.read_folder();
                    page.notifications.show("The library folder changed.");
                    // A library kept organised files what it finds there.
                    page.start();
                }
                Err(error) => page.notifications.show(&error),
            }
        });
    }

    /// Adds the files found in the library folder, then files them if the
    /// library is kept organised.
    fn look_for_new_files(self: &Rc<Self>) {
        self.set_busy(true);
        self.found.set_visible(true);
        self.found.set_label("Looking for new files…");
        let shown = Rc::downgrade(self);
        let search = self.source.add_found_files(
            Box::new(move |step| {
                if let Some(page) = shown.upgrade() {
                    page.found.set_label(&match step {
                        FolderScanStep::Listing { found } => format!(
                            "Looking for new files: {} so far…",
                            counted(found, "photo or video", "photos and videos")
                        ),
                        FolderScanStep::Comparing { done, total } => format!(
                            "Comparing files with the library: {} of {}…",
                            thousands(done as usize),
                            thousands(total as usize)
                        ),
                    });
                }
            }),
            Arc::new(AtomicBool::new(false)),
        );
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = search.await;
            let Some(page) = weak.upgrade() else {
                return;
            };
            page.set_busy(false);
            match found {
                Ok(Some(found)) => {
                    page.found.set_label(&found_text(&found));
                    if found.added > 0 {
                        page.start();
                    }
                }
                Ok(None) => page.found.set_visible(false),
                Err(error) => {
                    page.found.set_visible(false);
                    page.notifications.show(&error);
                }
            }
        });
    }
}
