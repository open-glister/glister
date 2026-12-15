// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a folder or a device: a phone, a camera, an SD card, a USB
//! drive or any folder. While the page reads it, it says how far it is,
//! centred. Then it shows the new photos and videos and nothing else,
//! newest first, their thumbnails read from the folder or the device as
//! they scroll into view. The header's title counts the photos and videos
//! it holds; its one button imports them all, or those selected as in the
//! timeline (click, Ctrl+click, Shift+click, a rubber band, Ctrl+A), and
//! says how many and what they take. As it copies them into the library
//! folder, each file the library then holds turns green. Its actions sit
//! in the header's centre ([`FolderImportPage::header_items`]). How far
//! the reading and the copying are, with Cancel, then what the import
//! did, its numbers first, with "Show Imported", and errors go to the
//! notifications, in every view.
//!
//! Files dropped on an album or a tag of the sidebar are imported the same
//! way, then added to it or given it ([`Then`]), with those the library
//! held already: the title says where they go, and the import's report
//! what was added. When none of them is new, they are added at once.
//!
//! From a device, the user may also have the files imported deleted from
//! it, with a check box in the header: off each time a device is read, and
//! confirmed with their number before the import starts. Each file is
//! deleted only once its copy is verified and stored.
//!
//! Reading and copying run on the source's threads. Leaving the page
//! stops neither: it shows where they are when opened again, from the
//! folder's sidebar row or the device's, and the timeline shows each file
//! once stored. Cancel stops after the current file, keeping what was
//! copied.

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
    format,
    header_actions::HeaderItem,
    import_page::counted,
    layout::TileStyle,
    notifications::{Job, Notifications, Report},
    sidebar::thousands,
    source::{
        FolderFailure, FolderProgress, FolderReport, FolderScan, FolderScanStep, ImportBatch,
        ImportFrom, ItemId, LibrarySource, LocalDateTime, LocalFuture, MediaKind, ScannedFile,
        TimelineItem,
    },
    timeline_view::TimelineView,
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

/// Told each time what the page shows changes.
type Changed = Box<dyn Fn()>;

/// What an import does with its files once the library holds them: adds
/// them to the album, or gives them the tag, they were dropped on.
pub struct Then {
    /// Where they go, as the title says it in place of the files' name:
    /// "For the album “Summer”".
    pub label: String,
    /// Does it to the items that hold the files, those imported and those
    /// the library held already, and says so: in the import's report, if
    /// there was an import.
    pub run: Box<dyn Fn(Vec<ItemId>, Option<Report>)>,
}

pub struct FolderImportPage {
    pub widget: gtk::Box,
    /// The text, in place of the grid: while reading, when nothing is new,
    /// when the reading stopped.
    info: gtk::ScrolledWindow,
    /// The grid of new files.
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
    /// Turns while the folder or the device is read.
    spinner: gtk::Spinner,
    /// What is under way, or what the folder holds.
    summary: gtk::Label,
    details: gtk::Label,
    /// How far the reading or the copying is, in the notifications.
    job: RefCell<Option<Rc<Job>>>,
    /// "Delete after import": only for a device, off each time one is
    /// read.
    delete: gtk::CheckButton,
    /// "Import All (…)", or "Import Selected (…)" once some are.
    import: gtk::Button,
    /// "Check All Files": reads the device again with the files older than
    /// how far it was imported.
    check_all: gtk::Button,
    state: Cell<State>,
    /// The device read, by name, or `None` for a folder.
    device: RefCell<Option<String>>,
    /// What was read last.
    from: RefCell<Option<ImportFrom>>,
    /// What becomes of the files read last once the library holds them,
    /// until it is done.
    then: RefCell<Option<Then>>,
    /// Set to stop the reading or the import under way.
    stop: RefCell<Arc<AtomicBool>>,
    /// Told when the user asks to see what was imported.
    imported: RefCell<Option<Box<dyn Fn()>>>,
    /// Told each time what the page shows changes: its title, whether it
    /// imports.
    changed: RefCell<Option<Changed>>,
}

/// A centred line of text.
fn paragraph(classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::new(None);
    for class in classes {
        label.add_css_class(class);
    }
    label.set_justify(gtk::Justification::Center);
    label.set_wrap(true);
    // Narrower than the page, which then keeps its width in every state.
    label.set_max_width_chars(60);
    label
}

/// "Nothing new to import.", or what is new.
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
        scan.files.len() as u32 + scan.in_library + scan.repeated + scan.imported_before
    });
    match held {
        0 => name.to_owned(),
        _ => format!(
            "{name} ({})",
            counted(held, "photo or video", "photos and videos")
        ),
    }
}

/// What `files`, dropped or pasted, are called: "IMG_1.jpg and 2 more".
fn files_name(files: &[PathBuf]) -> String {
    let first = files
        .first()
        .and_then(|file| file.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match files.len() {
        0 | 1 => first,
        more => format!("{first} and {} more", thousands(more - 1)),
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
            located: false,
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
    if scan.imported_before > 0 {
        lines.push(format!(
            "{} imported before, left unread.",
            thousands(scan.imported_before as usize)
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

/// What the report's main number counts: "photos and videos imported".
fn imported_caption(imported: u32) -> &'static str {
    if imported == 1 {
        "photo or video imported"
    } else {
        "photos and videos imported"
    }
}

/// The report's other numbers, with what they count, those not zero:
/// from a `device`, or a folder.
fn report_stats(report: &FolderReport, device: bool) -> Vec<(u32, &'static str)> {
    let repeated = if device {
        "repeated on the device"
    } else {
        "repeated in the folder"
    };
    [
        (report.in_library, "already in the library"),
        (report.imported_before, "imported before"),
        (report.repeated, repeated),
        (report.deleted, "deleted from the device"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .collect()
}

/// What else an import did, or did not, one fact a line.
fn report_notes(report: &FolderReport) -> String {
    let mut lines: Vec<String> = report.failed.iter().map(failure_text).collect();
    lines.extend(report.not_deleted.iter().map(failure_text));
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
    lines.join("\n")
}

/// "Copied in 12.3 s."
fn elapsed_text(report: &FolderReport) -> String {
    format!("Copied in {:.1} s.", report.elapsed.as_secs_f64())
}

/// "Comparing with the library: 2,666 of 4,303" files. Listing has no
/// such text: how many files there are is known only once it ends.
fn comparing_text(done: u32, total: u32) -> String {
    format!(
        "Comparing with the library: {} of {}",
        thousands(done as usize),
        thousands(total as usize)
    )
}

/// What an import did, as the notifications say it: from a `device`, or a
/// folder.
fn report_of(report: &FolderReport, device: bool) -> Report {
    Report {
        done: report.imported,
        caption: imported_caption(report.imported).to_owned(),
        stats: report_stats(report, device),
        summary: elapsed_text(report),
        notes: report_notes(report),
    }
}

impl FolderImportPage {
    pub fn new(
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
        top_inset: i32,
    ) -> Rc<Self> {
        let summary = paragraph(&["settings-title"]);
        let details = paragraph(&["card-subtitle"]);

        // Centred in the room below the header.
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        content.set_halign(gtk::Align::Center);
        content.set_valign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(32, 32);
        spinner.set_halign(gtk::Align::Center);
        content.append(&spinner);
        content.append(&summary);
        content.append(&details);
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
        grid.set_child(Some(&files));
        grid.set_vexpand(true);

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.add_css_class("people-view");
        widget.append(&info);
        widget.append(&grid);

        let import = gtk::Button::new();
        import.add_css_class("suggested-action");
        import.set_tooltip_text(Some(
            "Copy the new photos and videos, or those selected, into the library folder",
        ));
        let delete = gtk::CheckButton::with_label("Delete after import");
        delete.set_tooltip_text(Some(
            "Delete each file imported from the device once its copy in the library is read \
             back and matches; the other files stay",
        ));
        // A little apart from the button it changes.
        delete.set_margin_start(6);
        let check_all = gtk::Button::with_label("Check All Files");
        check_all.set_tooltip_text(Some(
            "Also compare the files older than the last import from this device, which are \
             left unread: after its clock was reset, say",
        ));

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
            spinner,
            summary,
            details,
            job: RefCell::default(),
            delete,
            import,
            check_all,
            state: Cell::new(State::Idle),
            device: RefCell::default(),
            from: RefCell::default(),
            then: RefCell::default(),
            stop: RefCell::default(),
            imported: RefCell::default(),
            changed: RefCell::default(),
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
        page.check_all.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                let from = page.from.borrow().clone();
                if let Some(ImportFrom::Device { name, uri, .. }) = from {
                    page.scan(
                        ImportFrom::Device {
                            name,
                            uri,
                            all: true,
                        },
                        None,
                    );
                }
            }
        });
        page
    }

    /// The header's actions on this page: once the folder is read, Check
    /// All Files for a device that left files unread, the import, then
    /// Delete after import, for a device. Hidden ones take no place.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![
            HeaderItem::Button(self.check_all.clone()),
            HeaderItem::Button(self.import.clone()),
            HeaderItem::Pinned(self.delete.clone().upcast()),
        ]
    }

    /// `imported` is told when the user asks to see what was imported,
    /// with "Show Imported" after what an import did.
    pub fn connect_show_imported(&self, imported: impl Fn() + 'static) {
        self.imported.replace(Some(Box::new(imported)));
    }

    /// `changed` is told each time what the page shows changes: its
    /// title ([`Self::title`]), whether it imports ([`Self::importing`]).
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.changed.replace(Some(Box::new(changed)));
    }

    /// The header's title: the folder's or the device's name, or the
    /// album or the tag its files go to, with the photos and videos it
    /// holds once read.
    pub fn title(&self) -> String {
        let name = self.name.borrow();
        if name.is_empty() {
            return "Import from Folder".to_owned();
        }
        let scan = self.scan.borrow();
        let then = self.then.borrow();
        let name = then.as_ref().map_or(name.as_str(), |then| &then.label);
        title_text(name, (self.state.get() == State::Ready).then_some(&*scan))
    }

    /// Whether files are being copied into the library.
    pub fn importing(&self) -> bool {
        self.state.get() == State::Importing
    }

    /// Whether what a folder or a device holds is shown, read and not
    /// imported yet.
    pub fn ready(&self) -> bool {
        self.state.get() == State::Ready
    }

    /// Whether a folder is being read or imported.
    pub fn busy(&self) -> bool {
        matches!(self.state.get(), State::Scanning | State::Importing)
    }

    /// The name of the folder, not a device, being read or imported.
    pub fn busy_folder(&self) -> Option<String> {
        (self.busy() && self.device.borrow().is_none()).then(|| self.name.borrow().clone())
    }

    fn show_state(&self, state: State) {
        self.state.set(state);
        let new = !self.scan.borrow().files.is_empty();
        let ready = state == State::Ready;
        self.import.set_visible(ready && new);
        self.delete
            .set_visible(ready && new && self.device.borrow().is_some());
        self.check_all
            .set_visible(ready && self.scan.borrow().imported_before > 0);
        if !self.busy() {
            self.job.replace(None);
        }
        let scanning = state == State::Scanning;
        // It turns only while it shows.
        self.spinner.set_visible(scanning);
        self.spinner.set_spinning(scanning);
        self.details
            .set_visible((ready || scanning) && !self.details.label().is_empty());
        // Photos first: the new ones alone, else the text.
        let grid = new && matches!(state, State::Ready | State::Importing | State::Done);
        self.grid.set_visible(grid);
        self.info.set_visible(!grid);
        // Chosen while ready only: then they show what is imported.
        self.files.set_can_target(ready);
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed();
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

    /// Selects every new file, as Ctrl+A does: whether they are shown to
    /// choose from.
    pub fn choose_all(&self) -> bool {
        if self.state.get() != State::Ready || !self.grid.is_drawable() {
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

    /// Reads `from`, a folder or a device, and shows what it holds; its
    /// files are `then` added to an album or given a tag once the library
    /// holds them, at once if it holds them all already.
    /// Refused while another is read or imported: returns whether it
    /// started.
    pub fn scan(self: &Rc<Self>, from: ImportFrom, then: Option<Then>) -> bool {
        if self.busy() {
            self.notifications
                .show("Another import is under way. Wait for it, or cancel it.");
            return false;
        }
        self.then.replace(then);
        let (name, device) = match &from {
            ImportFrom::Folder(folder) => (
                folder.file_name().map_or_else(
                    || folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                None,
            ),
            ImportFrom::Files(files) => (files_name(files), None),
            ImportFrom::Device { name, .. } => (name.clone(), Some(name.clone())),
        };
        // A device sends its list of files slowly, and nothing can tell
        // how many there are before it ends: no number until then.
        let (reading, wait) = match &from {
            ImportFrom::Folder(_) => ("Reading the folder…".to_owned(), ""),
            ImportFrom::Files(_) => ("Reading the files…".to_owned(), ""),
            ImportFrom::Device { name, .. } => (
                format!("Listing the photos and videos on {name}…"),
                "This can take a few minutes.",
            ),
        };
        self.summary.set_label(&reading);
        self.device.replace(device);
        self.from.replace(Some(from.clone()));
        self.name.replace(name);
        self.details.set_label(wait);
        self.delete.set_active(false);
        self.scan.replace(FolderScan::default());
        self.files.set_items(Vec::new());
        self.show_state(State::Scanning);
        let stop = self.new_stop();
        let job = self.start_job(format!("{reading} {wait}").trim_end());
        let summary = self.summary.clone();
        // While listing, the spinner turns; comparing knows how far it is.
        let scan = self.source.scan_folder(
            from,
            Box::new(move |step| {
                if let FolderScanStep::Comparing { done, total } = step {
                    summary.set_label("Comparing with the library…");
                    if let Some(job) = job.upgrade() {
                        job.progress(
                            f64::from(done) / f64::from(total.max(1)),
                            &comparing_text(done, total),
                        );
                    }
                }
            }),
            stop,
        );
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            let scan = scan.await;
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
                    // Nothing to import: what the library holds of them
                    // is added now.
                    let now = if scan.files.is_empty() {
                        page.then.take().map(|then| (then, scan.held.clone()))
                    } else {
                        None
                    };
                    page.scan.replace(scan);
                    page.show_chosen();
                    page.show_state(State::Ready);
                    if let Some((then, held)) = now
                        && !held.is_empty()
                    {
                        (then.run)(held, None);
                    }
                }
                Ok(None) => {
                    page.then.take();
                    page.summary.set_label("Cancelled.");
                    page.show_state(State::Idle);
                }
                Err(error) => {
                    page.then.take();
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
        self.show_state(State::Importing);
        let stop = self.new_stop();
        let job = self.start_job("Copying…");
        let (files, scan) = (self.files.clone(), self.scans.get());
        let import = self.source.import_folder(
            chosen,
            delete_from_device,
            Box::new(move |done| {
                let fraction = if done.bytes_total > 0 {
                    done.bytes_done as f64 / done.bytes_total as f64
                } else {
                    0.0
                };
                if let Some(job) = job.upgrade() {
                    job.progress(fraction, &format!("Copying {}", progress_text(&done)));
                }
            }),
            Box::new(move |index| files.show_imported(grid_id(scan, index as usize))),
            stop,
        );
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            match import.await {
                Ok(report) => {
                    let then = page.then.take();
                    // Green alone says what the library now holds.
                    page.files.clear_selection();
                    page.show_state(State::Done);
                    let device = page.device.borrow().is_some();
                    let shown = report_of(&report, device);
                    match then {
                        Some(then) => {
                            let mut items = page.scan.borrow().held.clone();
                            items.extend(report.items);
                            (then.run)(items, Some(shown));
                        }
                        None => {
                            let weak = Rc::downgrade(&page);
                            let show: Box<dyn Fn()> = Box::new(move || {
                                if let Some(page) = weak.upgrade()
                                    && let Some(imported) = page.imported.borrow().as_ref()
                                {
                                    imported();
                                }
                            });
                            let action = (report.imported > 0).then_some(("Show Imported", show));
                            page.notifications.show_result(&shown, action);
                        }
                    }
                }
                Err(error) => {
                    // Nothing was copied: the user may make room and retry.
                    page.show_state(State::Ready);
                    page.notifications.show(&error);
                }
            }
        });
    }

    /// Shows the reading or the copying in the notifications, saying
    /// `text`, with Cancel, which stops it after the current file, until
    /// the page is no longer busy.
    fn start_job(self: &Rc<Self>, text: &str) -> std::rc::Weak<Job> {
        let stop = Arc::clone(&self.stop.borrow());
        let cancel = Box::new(move || stop.store(true, Ordering::Relaxed));
        let job = Rc::new(self.notifications.start_job(text, Some(cancel)));
        let weak = Rc::downgrade(&job);
        self.job.replace(Some(job));
        weak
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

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
            held: Vec::new(),
            repeated: 0,
            unsupported: 1,
            unreadable: 0,
            imported_before: 3,
        };
        // Sizes as the locale writes them.
        let size = format::file_size;
        assert_eq!(
            title_text("Pixel 9 Pro", Some(&scan)),
            "Pixel 9 Pro (1,263 photos and videos)"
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
            "12 already in the library.\n3 imported before, left unread.\n1 file Glister does \
             not import."
        );
        assert_eq!(
            summary_text(&FolderScan::default()),
            "Nothing new to import."
        );
        assert_eq!(
            comparing_text(2_666, 4_303),
            "Comparing with the library: 2,666 of 4,303"
        );

        let report = FolderReport {
            imported: 245,
            items: Vec::new(),
            in_library: 3,
            repeated: 2,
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
            imported_before: 1_200,
        };
        assert_eq!(imported_caption(245), "photos and videos imported");
        assert_eq!(
            report_stats(&report, true),
            [
                (3, "already in the library"),
                (1_200, "imported before"),
                (2, "repeated on the device"),
                (240, "deleted from the device")
            ]
        );
        assert_eq!(
            report_stats(&report, false)[2],
            (2, "repeated in the folder")
        );
        assert_eq!(elapsed_text(&report), "Copied in 12.3 s.");
        assert_eq!(
            report_notes(&report),
            "2 could not be read: Permission denied (os error 13).\n\
             5 could not be deleted from the device: Operation not supported.\n\
             Cancelled: the other files were not copied."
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
