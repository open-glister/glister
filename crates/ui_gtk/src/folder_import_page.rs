// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a folder: an SD card, a camera's storage, a USB drive or any
//! folder. The page reads the folder and says what is new, what the
//! library holds already and what Glister does not import; then it copies
//! the new photos and videos into the library folder, with their progress,
//! and says what it did. Its actions sit in the header's centre
//! ([`FolderImportPage::header_items`]); errors go to the notifications.
//!
//! Reading and copying run on the source's threads. Leaving the page
//! stops neither: it shows where they are when opened again. Cancel stops
//! after the current file, keeping what was copied.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gtk::{glib, prelude::*};

use crate::{
    format,
    header_actions::HeaderItem,
    import_page::counted,
    notifications::Notifications,
    sidebar::thousands,
    source::{
        FolderFailure, FolderProgress, FolderReport, FolderScan, FolderScanStep, LibrarySource,
        LocalFuture,
    },
};

/// What the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Nothing read yet, or the reading stopped.
    Idle,
    Scanning,
    /// What the folder holds, ready to import.
    Ready,
    Importing,
    Done,
}

pub struct FolderImportPage {
    pub widget: gtk::ScrolledWindow,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// The folder's name.
    heading: gtk::Label,
    /// Its path.
    folder: gtk::Label,
    summary: gtk::Label,
    details: gtk::Label,
    /// Where the copies go, said plainly.
    destination: gtk::Box,
    destination_text: gtk::Label,
    progress: gtk::ProgressBar,
    import: gtk::Button,
    cancel: gtk::Button,
    show_imported: gtk::Button,
    state: Cell<State>,
    /// Set to stop the reading or the import under way.
    stop: RefCell<Arc<AtomicBool>>,
    /// Told when the user asks to see what was imported.
    imported: RefCell<Option<Box<dyn Fn()>>>,
}

fn paragraph(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(None);
    for class in classes {
        label.add_css_class(class);
    }
    label.set_xalign(0.0);
    label.set_wrap(true);
    // Narrower than the page, which then keeps its width in every state.
    label.set_max_width_chars(60);
    label
}

/// "248 new photos and videos, 1.2 GB.", or that nothing is new.
fn summary_text(scan: &FolderScan) -> String {
    if scan.new == 0 {
        return "Nothing new to import.".to_owned();
    }
    format!(
        "{} new {}, {}.",
        thousands(scan.new as usize),
        if scan.new == 1 {
            "photo or video"
        } else {
            "photos and videos"
        },
        format::file_size(scan.bytes)
    )
}

/// What the folder holds besides the new files, one fact a line.
fn details_text(scan: &FolderScan) -> String {
    let mut lines = Vec::new();
    if scan.in_library > 0 {
        lines.push(format!(
            "{} already in the library.",
            thousands(scan.in_library as usize)
        ));
    }
    if scan.repeated > 0 {
        lines.push(format!(
            "{} repeated in the folder, imported once.",
            thousands(scan.repeated as usize)
        ));
    }
    if scan.unsupported > 0 {
        lines.push(format!(
            "{} Glister does not import.",
            counted(scan.unsupported, "file", "files")
        ));
    }
    if scan.unreadable > 0 {
        lines.push(format!(
            "{} could not be read.",
            thousands(scan.unreadable as usize)
        ));
    }
    lines.join("\n")
}

/// "2 could not be read: Permission denied."
fn failure_text(failure: &FolderFailure) -> String {
    match &failure.error {
        Some(error) => format!(
            "{} {}: {error}.",
            thousands(failure.count as usize),
            failure.reason
        ),
        None => format!("{} {}.", thousands(failure.count as usize), failure.reason),
    }
}

/// "Imported 245 photos and videos in 12.3 s."
fn report_headline(report: &FolderReport) -> String {
    format!(
        "Imported {} in {:.1} s.",
        counted(report.imported, "photo or video", "photos and videos"),
        report.elapsed.as_secs_f64()
    )
}

/// The rest of what an import did, one fact a line.
fn report_details(report: &FolderReport) -> String {
    let mut lines = Vec::new();
    if report.duplicates > 0 {
        lines.push(format!(
            "{} the library already held, or repeated in the folder, skipped.",
            thousands(report.duplicates as usize)
        ));
    }
    lines.extend(report.failed.iter().map(failure_text));
    if report.unsupported > 0 {
        lines.push(format!(
            "{} Glister does not import, left out.",
            counted(report.unsupported, "file", "files")
        ));
    }
    if report.cancelled {
        lines.push("Cancelled: the other files were not copied.".to_owned());
    }
    if let Some(error) = &report.stopped {
        lines.push(format!("The import stopped: {error}"));
    }
    if report.imported > 0 {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(
            "Their details fill in as Glister reads the copies, in the background.".to_owned(),
        );
    }
    lines.join("\n")
}

/// "12 of 248 · 120 MB of 1.2 GB".
fn progress_text(progress: &FolderProgress) -> String {
    format!(
        "{} of {} · {} of {}",
        thousands(progress.files_done as usize),
        thousands(progress.files_total as usize),
        format::file_size(progress.bytes_done),
        format::file_size(progress.bytes_total)
    )
}

fn step_text(step: FolderScanStep) -> String {
    match step {
        FolderScanStep::Listing { found } => format!(
            "Reading the folder… {} found",
            counted(found, "photo or video", "photos and videos")
        ),
        FolderScanStep::Comparing { done, total } => format!(
            "Comparing with the library… {} of {}",
            thousands(done as usize),
            thousands(total as usize)
        ),
    }
}

impl FolderImportPage {
    pub fn new(
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
        top_inset: i32,
    ) -> Rc<Self> {
        let heading = gtk::Label::new(None);
        heading.add_css_class("people-heading");
        heading.set_xalign(0.0);
        let folder = paragraph(&["card-subtitle"]);
        folder.set_selectable(true);
        let summary = paragraph(&["settings-title"]);
        let details = paragraph(&["card-subtitle"]);

        let destination = gtk::Box::new(gtk::Orientation::Vertical, 8);
        destination.add_css_class("settings-card");
        destination.append(&{
            let title = paragraph(&["settings-title"]);
            title.set_label("Copied into your library");
            title
        });
        let destination_text = paragraph(&["card-subtitle"]);
        destination.append(&destination_text);

        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.update_property(&[gtk::accessible::Property::Label("Import progress")]);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        content.set_halign(gtk::Align::Center);
        content.append(&heading);
        content.append(&folder);
        content.append(&summary);
        content.append(&details);
        content.append(&destination);
        content.append(&progress);
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_child(Some(&content));
        widget.add_css_class("people-view");

        let import = gtk::Button::with_label("Import");
        import.add_css_class("suggested-action");
        import.set_tooltip_text(Some(
            "Copy the new photos and videos into the library folder",
        ));
        let cancel = gtk::Button::with_label("Cancel");
        let show_imported = gtk::Button::with_label("Show Imported");

        let page = Rc::new(Self {
            widget,
            source,
            notifications: notifications.clone(),
            heading,
            folder,
            summary,
            details,
            destination,
            destination_text,
            progress,
            import,
            cancel,
            show_imported,
            state: Cell::new(State::Idle),
            stop: RefCell::default(),
            imported: RefCell::default(),
        });
        page.show_state(State::Idle);
        let weak = Rc::downgrade(&page);
        page.import.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.start();
            }
        });
        let weak = Rc::downgrade(&page);
        page.cancel.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.stop();
            }
        });
        let weak = Rc::downgrade(&page);
        page.show_imported.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade()
                && let Some(imported) = page.imported.borrow().as_ref()
            {
                imported();
            }
        });
        page
    }

    /// The header's actions on this page: Import once the folder is read,
    /// Cancel while it is read or imported, then Show Imported. Hidden
    /// ones take no place.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![
            HeaderItem::Button(self.import.clone()),
            HeaderItem::Button(self.cancel.clone()),
            HeaderItem::Button(self.show_imported.clone()),
        ]
    }

    /// `imported` is told when the user asks to see what was imported.
    pub fn connect_show_imported(&self, imported: impl Fn() + 'static) {
        self.imported.replace(Some(Box::new(imported)));
    }

    /// Whether a folder is being read or imported.
    pub fn busy(&self) -> bool {
        matches!(self.state.get(), State::Scanning | State::Importing)
    }

    fn show_state(&self, state: State) {
        self.state.set(state);
        self.import.set_visible(state == State::Ready);
        self.import.set_sensitive(true);
        self.cancel.set_visible(self.busy());
        self.cancel.set_sensitive(true);
        self.show_imported.set_visible(false);
        self.progress.set_visible(self.busy());
        self.details.set_visible(
            matches!(state, State::Ready | State::Done) && !self.details.label().is_empty(),
        );
        self.destination
            .set_visible(matches!(state, State::Ready | State::Importing));
    }

    /// A new flag to stop what starts now.
    fn new_stop(&self) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(Arc::clone(&stop));
        stop
    }

    /// Reads `folder` and shows what it holds. Refused while another
    /// folder is read or imported.
    pub fn scan(self: &Rc<Self>, folder: PathBuf) {
        if self.busy() {
            self.notifications
                .show("Another folder is being imported. Wait for it, or cancel it.");
            return;
        }
        let name = folder.file_name().map_or_else(
            || folder.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.heading.set_label(&name);
        self.folder.set_label(&folder.display().to_string());
        self.summary.set_label("Reading the folder…");
        self.details.set_label("");
        self.progress.set_fraction(0.0);
        self.progress.set_text(Some("Reading the folder…"));
        self.show_state(State::Scanning);
        let stop = self.new_stop();
        let progress = self.progress.clone();
        let scan = self.source.scan_folder(
            folder,
            Box::new(move |step| {
                match step {
                    FolderScanStep::Listing { .. } => progress.pulse(),
                    FolderScanStep::Comparing { done, total } => {
                        progress.set_fraction(f64::from(done) / f64::from(total.max(1)));
                    }
                }
                progress.set_text(Some(&step_text(step)));
            }),
            stop,
        );
        let destination = self.source.library_folder();
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            if let Ok(Some(root)) = destination.await {
                page.destination_text.set_label(&destination_text(&root));
            }
            match scan.await {
                Ok(Some(scan)) => {
                    page.summary.set_label(&summary_text(&scan));
                    page.details.set_label(&details_text(&scan));
                    page.show_state(State::Ready);
                    page.import.set_sensitive(scan.new > 0);
                    page.destination.set_visible(scan.new > 0);
                }
                Ok(None) => {
                    page.summary.set_label("Cancelled.");
                    page.show_state(State::Idle);
                }
                Err(error) => {
                    page.summary.set_label(&error);
                    page.show_state(State::Idle);
                    page.notifications.show(&error);
                }
            }
        });
    }

    fn start(self: &Rc<Self>) {
        if self.state.get() != State::Ready {
            return;
        }
        self.progress.set_fraction(0.0);
        self.progress.set_text(Some("Copying…"));
        self.show_state(State::Importing);
        let stop = self.new_stop();
        let progress = self.progress.clone();
        let import = self.source.import_folder(
            Box::new(move |done| {
                if done.bytes_total > 0 {
                    progress.set_fraction(done.bytes_done as f64 / done.bytes_total as f64);
                }
                progress.set_text(Some(&progress_text(&done)));
            }),
            stop,
        );
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            match import.await {
                Ok(report) => {
                    page.summary.set_label(&report_headline(&report));
                    page.details.set_label(&report_details(&report));
                    page.show_state(State::Done);
                    page.show_imported.set_visible(report.imported > 0);
                    page.notifications.show(&format!(
                        "Imported {}.",
                        counted(report.imported, "photo or video", "photos and videos")
                    ));
                }
                Err(error) => {
                    // Nothing was copied: the user may make room and retry.
                    page.show_state(State::Ready);
                    page.notifications.show(&error);
                }
            }
        });
    }

    /// Stops the reading or the import under way, after the current file.
    fn stop(&self) {
        if !self.busy() {
            return;
        }
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.cancel.set_sensitive(false);
        if self.state.get() == State::Importing {
            self.progress
                .set_text(Some("Stopping after the current file…"));
        }
    }
}

/// Asks for the folder imports are copied into, over `parent`, saying
/// what it is for; completes with the folder chosen, if any. Offers the
/// Pictures folder first, as Shotwell does.
pub fn choose_library_folder(parent: Option<gtk::Window>) -> LocalFuture<Option<PathBuf>> {
    let question = gtk::AlertDialog::builder()
        .message("Choose a Library Folder")
        .detail(
            "Glister copies the photos and videos you import into one folder, in \
             Year/Month/Day folders, and leaves the folders you import from as they are. \
             Choose that folder: your Pictures folder, or one on a larger disk.",
        )
        .buttons(["Cancel", "Choose Folder…"])
        .cancel_button(0)
        .default_button(1)
        .modal(true)
        .build();
    let chooser = gtk::FileDialog::builder()
        .title("Choose a Library Folder")
        .accept_label("Choose")
        .modal(true)
        .build();
    if let Some(pictures) = glib::user_special_dir(glib::UserDirectory::Pictures) {
        chooser.set_initial_folder(Some(&gtk::gio::File::for_path(pictures)));
    }
    Box::pin(async move {
        if question.choose_future(parent.as_ref()).await != Ok(1) {
            return None;
        }
        chooser
            .select_folder_future(parent.as_ref())
            .await
            .ok()?
            .path()
    })
}

/// Asks for a folder to import, over `parent`; completes with the folder
/// chosen, if any.
pub fn choose_folder(parent: Option<gtk::Window>) -> LocalFuture<Option<PathBuf>> {
    let chooser = gtk::FileDialog::builder()
        .title("Import from Folder")
        .accept_label("Import")
        .modal(true)
        .build();
    Box::pin(async move {
        chooser
            .select_folder_future(parent.as_ref())
            .await
            .ok()?
            .path()
    })
}

/// Where the copies go, and that the folder imported from stays as it is.
fn destination_text(root: &Path) -> String {
    format!(
        "Glister copies the new photos and videos into {}, in Year/Month/Day folders, and \
         checks each copy against the original. The folder you import from stays as it is.",
        root.display()
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn counts_and_reports_read_plainly() {
        let scan = FolderScan {
            new: 1_248,
            bytes: 1_200_000_000,
            in_library: 12,
            repeated: 0,
            unsupported: 1,
            unreadable: 0,
        };
        // Sizes as the locale writes them.
        let size = format::file_size;
        assert_eq!(
            summary_text(&scan),
            format!("1,248 new photos and videos, {}.", size(1_200_000_000))
        );
        assert_eq!(
            details_text(&scan),
            "12 already in the library.\n1 file Glister does not import."
        );
        assert_eq!(
            summary_text(&FolderScan::default()),
            "Nothing new to import."
        );

        let report = FolderReport {
            imported: 245,
            duplicates: 3,
            failed: vec![FolderFailure {
                count: 2,
                reason: "could not be read".to_owned(),
                error: Some("Permission denied (os error 13)".to_owned()),
            }],
            unsupported: 0,
            cancelled: true,
            stopped: None,
            elapsed: Duration::from_millis(12_340),
        };
        assert_eq!(
            report_headline(&report),
            "Imported 245 photos and videos in 12.3 s."
        );
        assert_eq!(
            report_details(&report),
            "3 the library already held, or repeated in the folder, skipped.\n\
             2 could not be read: Permission denied (os error 13).\n\
             Cancelled: the other files were not copied.\n\
             \nTheir details fill in as Glister reads the copies, in the background."
        );
        assert_eq!(
            progress_text(&FolderProgress {
                files_done: 12,
                files_total: 248,
                bytes_done: 120_000_000,
                bytes_total: 1_200_000_000,
            }),
            format!(
                "12 of 248 · {} of {}",
                size(120_000_000),
                size(1_200_000_000)
            )
        );
    }
}
