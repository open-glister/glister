// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a folder or a device: a phone, a camera, an SD card, a USB
//! drive or any folder. The page reads it, then shows its new photos and
//! videos and nothing else, newest first, their thumbnails read from the
//! folder or the device as they scroll into view. The header's title
//! counts the photos and videos it holds; its one button imports them all,
//! or those selected as in the timeline (click, Ctrl+click, Shift+click, a
//! rubber band, Ctrl+A), and says how many and what they take. Then the
//! page copies them into the library folder, with their progress, and says
//! what it did. While reading, when nothing is new and once done, the page
//! says so in text. Its actions sit in the header's centre
//! ([`FolderImportPage::header_items`]); errors go to the notifications.
//!
//! From a device, the user may also have the files imported deleted from
//! it, with a check box in the header: off each time a device is read, and
//! confirmed with their number before the import starts. Each file is
//! deleted only once its copy is verified and stored.
//!
//! Reading and copying run on the source's threads. Leaving the page
//! stops neither: it shows where they are when opened again. Cancel stops
//! after the current file, keeping what was copied.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gtk::{glib, prelude::*};

use crate::{
    format,
    header_actions::HeaderItem,
    import_page::counted,
    layout::TileStyle,
    notifications::Notifications,
    sidebar::thousands,
    source::{
        FolderFailure, FolderProgress, FolderReport, FolderScan, FolderScanStep, ImportBatch,
        ImportFrom, ItemId, LibrarySource, LocalDateTime, LocalFuture, MediaKind, ScannedFile,
        TimelineItem,
    },
    timeline_view::TimelineView,
};

/// How often the bar pulses while a folder is listed.
const PULSE: Duration = Duration::from_millis(100);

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

/// Told the page's title when it changes.
type Retitled = Box<dyn Fn(&str)>;

pub struct FolderImportPage {
    pub widget: gtk::Box,
    /// The text, in place of the grid.
    info: gtk::ScrolledWindow,
    /// The new files, to choose from, once the folder is read.
    grid: gtk::ScrolledWindow,
    files: TimelineView,
    /// What the scan found.
    scan: RefCell<FolderScan>,
    /// Scans so far: the number of the last one.
    scans: Cell<u32>,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// The folder's or the device's name, as the title shows it.
    name: RefCell<String>,
    /// Its path.
    folder: gtk::Label,
    summary: gtk::Label,
    details: gtk::Label,
    progress: gtk::ProgressBar,
    /// "Delete after import": only for a device, off each time one is
    /// read.
    delete: gtk::CheckButton,
    /// "Import All (…)", or "Import Selected (…)" once some are.
    import: gtk::Button,
    cancel: gtk::Button,
    show_imported: gtk::Button,
    state: Cell<State>,
    /// The device read, by name, or `None` for a folder.
    device: RefCell<Option<String>>,
    /// Set to stop the reading or the import under way.
    stop: RefCell<Arc<AtomicBool>>,
    /// Told when the user asks to see what was imported.
    imported: RefCell<Option<Box<dyn Fn()>>>,
    /// Told the title when it changes.
    retitled: RefCell<Option<Retitled>>,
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
    let new = scan.files.len();
    if new == 0 {
        return "Nothing new to import.".to_owned();
    }
    format!(
        "{} new {}, {}.",
        thousands(new),
        if new == 1 {
            "photo or video"
        } else {
            "photos and videos"
        },
        format::file_size(scan.bytes())
    )
}

/// "Import All (58 photos and 2 videos, 5.3 GB)", or "Import Selected
/// (…)" once some are, counting the `files` it imports.
fn import_text<'a>(files: impl Iterator<Item = &'a ScannedFile>, selected: bool) -> String {
    let (mut photos, mut videos, mut bytes) = (0, 0, 0);
    for file in files {
        match file.kind {
            MediaKind::Photo => photos += 1,
            MediaKind::Video { .. } => videos += 1,
        }
        bytes += file.bytes;
    }
    format!(
        "Import {} ({}, {})",
        if selected { "Selected" } else { "All" },
        format::photos_and_videos(photos, videos),
        format::file_size(bytes)
    )
}

/// "Pixel 9 Pro (2,169 photos and videos)": the photos and videos `name`
/// holds, new or not, once `scan` read them.
fn title_text(name: &str, scan: Option<&FolderScan>) -> String {
    let held = scan.map_or(0, |scan| {
        scan.files.len() as u32 + scan.in_library + scan.repeated
    });
    match held {
        0 => name.to_owned(),
        _ => format!(
            "{name} ({})",
            counted(held, "photo or video", "photos and videos")
        ),
    }
}

/// The grid's id of the new file numbered `index` by the scan numbered
/// `scan`: each scan's own, so the grid never takes a thumbnail it kept
/// of another scan's file for one of this scan's.
fn grid_id(scan: u32, index: usize) -> ItemId {
    ItemId(u64::from(scan) << 32 | index as u64)
}

/// The number the scan gave the file shown as `id`.
fn scan_index(id: ItemId) -> u32 {
    id.0 as u32
}

/// The new files of the scan numbered `number` as the grid shows them,
/// newest first.
fn grid_items(number: u32, scan: &FolderScan) -> Vec<TimelineItem> {
    let mut items: Vec<TimelineItem> = scan
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| TimelineItem {
            id: grid_id(number, index),
            captured_at: file.modified.unwrap_or(LocalDateTime(0)),
            aspect_ratio: 1.0,
            kind: file.kind,
            favourite: false,
            hidden: false,
            dated: file.modified.is_some(),
            import: ImportBatch(0),
            replaced: false,
        })
        .collect();
    items.sort_by(|a, b| b.captured_at.cmp(&a.captured_at).then(a.id.cmp(&b.id)));
    items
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
    if report.deleted > 0 {
        lines.push(format!(
            "{} deleted from the device once {} copied and verified.",
            thousands(report.deleted as usize),
            if report.deleted == 1 {
                "it was"
            } else {
                "they were"
            }
        ));
    }
    lines.extend(report.not_deleted.iter().map(failure_text));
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

fn step_text(step: FolderScanStep, device: bool) -> String {
    match step {
        FolderScanStep::Listing { found } => format!(
            "Reading the {}… {} found",
            if device { "device" } else { "folder" },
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
        let folder = paragraph(&["card-subtitle"]);
        folder.set_selectable(true);
        let summary = paragraph(&["settings-title"]);
        let details = paragraph(&["card-subtitle"]);

        let delete = gtk::CheckButton::with_label("Delete after import");
        delete.set_tooltip_text(Some(
            "Delete each file imported from the device once its copy in the library is read \
             back and matches; the other files stay",
        ));

        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.update_property(&[gtk::accessible::Property::Label("Import progress")]);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        content.set_halign(gtk::Align::Center);
        content.append(&folder);
        content.append(&summary);
        content.append(&details);
        content.append(&progress);
        let info = gtk::ScrolledWindow::new();
        info.set_hscrollbar_policy(gtk::PolicyType::Never);
        info.set_vexpand(true);
        info.set_child(Some(&content));

        // The thumbnails are read from the folder or the device itself.
        let thumbnails = {
            let source = Rc::clone(&source);
            Rc::new(move |id: ItemId, edge| source.scanned_thumbnail(scan_index(id), edge))
        };
        let files = TimelineView::with_thumbnails(thumbnails, top_inset as f32, None);
        files.set_style(TileStyle::Square);
        let grid = gtk::ScrolledWindow::new();
        grid.set_hscrollbar_policy(gtk::PolicyType::Never);
        grid.set_vexpand(true);
        grid.set_child(Some(&files));

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("people-view");
        widget.append(&info);
        widget.append(&grid);

        let import = gtk::Button::new();
        import.add_css_class("suggested-action");
        import.set_tooltip_text(Some(
            "Copy the new photos and videos, or those selected, into the library folder",
        ));
        let cancel = gtk::Button::with_label("Cancel");
        let show_imported = gtk::Button::with_label("Show Imported");

        let page = Rc::new(Self {
            widget,
            info,
            grid,
            files,
            scan: RefCell::default(),
            scans: Cell::new(0),
            source,
            notifications: notifications.clone(),
            name: RefCell::default(),
            folder,
            summary,
            details,
            progress,
            delete,
            import,
            cancel,
            show_imported,
            state: Cell::new(State::Idle),
            device: RefCell::default(),
            stop: RefCell::default(),
            imported: RefCell::default(),
            retitled: RefCell::default(),
        });
        page.show_state(State::Idle);
        let weak = Rc::downgrade(&page);
        page.files.connect_selection_changed(move |_| {
            if let Some(page) = weak.upgrade() {
                page.show_chosen();
            }
        });
        let weak = Rc::downgrade(&page);
        page.import.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                let mut chosen = page.chosen_files();
                if chosen.is_empty() {
                    chosen = (0..page.scan.borrow().files.len() as u32).collect();
                }
                page.confirm_and_start(chosen);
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

    /// The header's actions on this page: Delete after import, for a
    /// device, and the import once the folder is read, Cancel while it is
    /// read or imported, then Show Imported. Hidden ones take no place.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![
            HeaderItem::Pinned(self.delete.clone().upcast()),
            HeaderItem::Button(self.import.clone()),
            HeaderItem::Button(self.cancel.clone()),
            HeaderItem::Button(self.show_imported.clone()),
        ]
    }

    /// `imported` is told when the user asks to see what was imported.
    pub fn connect_show_imported(&self, imported: impl Fn() + 'static) {
        self.imported.replace(Some(Box::new(imported)));
    }

    /// `retitled` is told the header's title when it changes.
    pub fn connect_retitled(&self, retitled: impl Fn(&str) + 'static) {
        self.retitled.replace(Some(Box::new(retitled)));
    }

    /// The header's title: the folder's or the device's name, with the
    /// photos and videos it holds once read.
    pub fn title(&self) -> String {
        let name = self.name.borrow();
        if name.is_empty() {
            return "Import from Folder".to_owned();
        }
        let scan = self.scan.borrow();
        title_text(&name, (self.state.get() == State::Ready).then_some(&*scan))
    }

    /// Whether a folder is being read or imported.
    pub fn busy(&self) -> bool {
        matches!(self.state.get(), State::Scanning | State::Importing)
    }

    fn show_state(&self, state: State) {
        self.state.set(state);
        let new = !self.scan.borrow().files.is_empty();
        self.import.set_visible(state == State::Ready && new);
        self.cancel.set_visible(self.busy());
        self.cancel.set_sensitive(true);
        self.show_imported.set_visible(false);
        self.progress.set_visible(self.busy());
        self.details.set_visible(
            matches!(state, State::Ready | State::Done) && !self.details.label().is_empty(),
        );
        self.delete.set_visible(
            self.device.borrow().is_some()
                && new
                && matches!(state, State::Ready | State::Importing),
        );
        self.delete.set_sensitive(state == State::Ready);
        // Photos first: the new ones alone, else the text.
        let choosing = state == State::Ready && new;
        self.grid.set_visible(choosing);
        self.info.set_visible(!choosing);
        if let Some(retitled) = self.retitled.borrow().as_ref() {
            retitled(&self.title());
        }
    }

    /// Names on the import button the files it imports: all of them, or
    /// those selected.
    fn show_chosen(&self) {
        let scan = self.scan.borrow();
        let chosen = self.chosen_files();
        let label = if chosen.is_empty() {
            import_text(scan.files.iter(), false)
        } else {
            import_text(
                chosen
                    .iter()
                    .filter_map(|index| scan.files.get(*index as usize)),
                true,
            )
        };
        self.import.set_label(&label);
    }

    /// The numbers of the files chosen in the grid.
    fn chosen_files(&self) -> Vec<u32> {
        self.files
            .selected_items()
            .iter()
            .map(|item| scan_index(item.id))
            .collect()
    }

    /// Selects every new file, as Ctrl+A does: whether they are shown.
    pub fn choose_all(&self) -> bool {
        if !self.grid.is_drawable() {
            return false;
        }
        self.files.select_all();
        true
    }

    /// A new flag to stop what starts now.
    fn new_stop(&self) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(Arc::clone(&stop));
        stop
    }

    /// Reads `from`, a folder or a device, and shows what it holds.
    /// Refused while another is read or imported: returns whether it
    /// started.
    pub fn scan(self: &Rc<Self>, from: ImportFrom) -> bool {
        if self.busy() {
            self.notifications
                .show("Another import is under way. Wait for it, or cancel it.");
            return false;
        }
        let (name, location, device) = match &from {
            ImportFrom::Folder(folder) => (
                folder.file_name().map_or_else(
                    || folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                folder.display().to_string(),
                None,
            ),
            ImportFrom::Device { name, uri } => {
                (name.clone(), location_text(uri), Some(name.clone()))
            }
        };
        let reading = if device.is_some() {
            "Reading the device…"
        } else {
            "Reading the folder…"
        };
        let on_device = device.is_some();
        self.device.replace(device);
        self.name.replace(name);
        self.folder.set_label(&location);
        self.summary.set_label(reading);
        self.details.set_label("");
        self.progress.set_fraction(0.0);
        self.progress.set_text(Some(reading));
        self.delete.set_active(false);
        self.scan.replace(FolderScan::default());
        self.files.set_items(Vec::new());
        self.show_state(State::Scanning);
        let stop = self.new_stop();
        // Listing a folder reports nothing until it is read, which takes a
        // while for a phone's camera folder of thousands of files: the bar
        // pulses on its own until the files are compared.
        let listing = Rc::new(Cell::new(true));
        let pulsing = Rc::clone(&listing);
        let bar = self.progress.downgrade();
        glib::timeout_add_local(PULSE, move || match bar.upgrade() {
            Some(bar) if pulsing.get() => {
                bar.pulse();
                glib::ControlFlow::Continue
            }
            _ => glib::ControlFlow::Break,
        });
        let progress = self.progress.clone();
        let compared = Rc::clone(&listing);
        let scan = self.source.scan_folder(
            from,
            Box::new(move |step| {
                if let FolderScanStep::Comparing { done, total } = step {
                    compared.set(false);
                    progress.set_fraction(f64::from(done) / f64::from(total.max(1)));
                }
                progress.set_text(Some(&step_text(step, on_device)));
            }),
            stop,
        );
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            let scan = scan.await;
            listing.set(false);
            match scan {
                Ok(Some(scan)) => {
                    page.summary.set_label(&summary_text(&scan));
                    page.details.set_label(&details_text(&scan));
                    if scan.unreadable > 0 {
                        page.notifications.show(&format!(
                            "{} on {} could not be read.",
                            counted(scan.unreadable, "file", "files"),
                            page.name.borrow()
                        ));
                    }
                    page.scans.set(page.scans.get().wrapping_add(1));
                    page.files.set_items(grid_items(page.scans.get(), &scan));
                    page.scan.replace(scan);
                    page.show_chosen();
                    page.show_state(State::Ready);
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
        true
    }

    /// Starts the import of the files numbered `chosen`, once the user
    /// confirmed the deletion from the device if asked for.
    fn confirm_and_start(self: &Rc<Self>, chosen: Vec<u32>) {
        if self.state.get() != State::Ready || chosen.is_empty() {
            return;
        }
        let device = self.device.borrow().clone();
        let Some(device) = device.filter(|_| self.delete.is_active()) else {
            self.start(chosen, false);
            return;
        };
        let count = chosen.len() as u32;
        let question = gtk::AlertDialog::builder()
            .message(format!(
                "Delete {} from {device}?",
                counted(count, "File", "Files")
            ))
            .detail(format!(
                "Glister imports the {} new {} and deletes each one from {device} once its copy \
                 in the library is read back and matches. A file that fails to copy stays on \
                 the device, and so does every other file.",
                thousands(count as usize),
                if count == 1 { "file" } else { "files" }
            ))
            .buttons(["Cancel", "Import and Delete"])
            .cancel_button(0)
            .default_button(0)
            .modal(true)
            .build();
        let parent = self.widget.root().and_downcast::<gtk::Window>();
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            if question.choose_future(parent.as_ref()).await == Ok(1) && page.delete.is_active() {
                page.start(chosen, true);
            }
        });
    }

    fn start(self: &Rc<Self>, chosen: Vec<u32>, delete_from_device: bool) {
        if self.state.get() != State::Ready {
            return;
        }
        self.progress.set_fraction(0.0);
        self.progress.set_text(Some("Copying…"));
        self.show_state(State::Importing);
        let stop = self.new_stop();
        let progress = self.progress.clone();
        let import = self.source.import_folder(
            chosen,
            delete_from_device,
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

/// A device's location, as text: its path if it has one, or else its URI
/// unescaped. Only the text is read: naming a phone's files through GIO
/// may already ask its daemon.
fn location_text(uri: &str) -> String {
    glib::filename_from_uri(uri)
        .map(|(path, _)| path.display().to_string())
        .ok()
        .or_else(|| glib::Uri::unescape_string(uri, None::<&str>).map(String::from))
        .unwrap_or_else(|| uri.to_owned())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::source::{MediaKind, ScannedFile};

    #[test]
    fn a_device_location_reads_as_a_path_or_a_plain_uri() {
        assert_eq!(
            location_text("file:///media/user/EOS%20DIGITAL"),
            "/media/user/EOS DIGITAL"
        );
        assert_eq!(
            location_text("mtp://Google_Pixel_9_Pro_1A2B/Internal%20shared%20storage/"),
            "mtp://Google_Pixel_9_Pro_1A2B/Internal shared storage/"
        );
    }

    #[test]
    fn counts_and_reports_read_plainly() {
        let photo = ScannedFile {
            kind: MediaKind::Photo,
            modified: None,
            bytes: 1_000_000,
        };
        let scan = FolderScan {
            files: vec![photo; 1_248],
            in_library: 12,
            repeated: 0,
            unsupported: 1,
            unreadable: 0,
        };
        // Sizes as the locale writes them.
        let size = format::file_size;
        assert_eq!(
            summary_text(&scan),
            format!("1,248 new photos and videos, {}.", size(1_248_000_000))
        );
        assert_eq!(
            title_text("Pixel 9 Pro", Some(&scan)),
            "Pixel 9 Pro (1,260 photos and videos)"
        );
        assert_eq!(title_text("Pixel 9 Pro", None), "Pixel 9 Pro");
        let video = ScannedFile {
            kind: MediaKind::Video {
                duration: Duration::ZERO,
            },
            ..photo
        };
        assert_eq!(
            import_text([photo, photo, video].iter(), false),
            format!("Import All (2 photos and 1 video, {})", size(3_000_000))
        );
        assert_eq!(
            import_text([video].iter(), true),
            format!("Import Selected (1 video, {})", size(1_000_000))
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
            deleted: 240,
            not_deleted: Some(FolderFailure {
                count: 5,
                reason: "could not be deleted from the device".to_owned(),
                error: Some("Operation not supported".to_owned()),
            }),
        };
        assert_eq!(
            report_headline(&report),
            "Imported 245 photos and videos in 12.3 s."
        );
        assert_eq!(
            report_details(&report),
            "3 the library already held, or repeated in the folder, skipped.\n\
             2 could not be read: Permission denied (os error 13).\n\
             240 deleted from the device once they were copied and verified.\n\
             5 could not be deleted from the device: Operation not supported.\n\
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
