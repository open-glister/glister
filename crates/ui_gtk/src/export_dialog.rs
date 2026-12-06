// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Export…": JPEG copies of the selection, or of the picture viewed, in
//! a folder, for sharing. One small dialog: the size (the original's, or
//! a long edge of 2048, 3840 or a custom number of pixels, never larger
//! than the original), the JPEG quality, the metadata kept and the folder;
//! then the progress, with Cancel, and what was exported.
//!
//! The location goes as Settings say ("Remove location", on until turned
//! off); "Remove all metadata" removes it too. The size, the quality and
//! the folder stay as last used in the session; the folder starts as Downloads. Videos are
//! left out. Closing the dialog while it exports stops the export after
//! the current photo, as Cancel does.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gtk::{gio, glib, prelude::*};

use crate::{
    import_page::counted,
    notifications::Notifications,
    sidebar::thousands,
    small_dialog,
    source::{
        ExportMetadata, ExportProgress, ExportReport, ExportSettings, ItemId, LibrarySource,
        MediaKind, TimelineItem,
    },
};

/// The sizes offered, as the list shows them, with their long edge.
const SIZES: [(&str, Option<u32>); 3] = [
    ("Original size", None),
    ("2048 pixels", Some(2048)),
    ("3840 pixels", Some(3840)),
];
/// The list's last entry: a long edge typed in.
const CUSTOM: &str = "Custom";
/// The size chosen at first: large enough for any screen up to 2K and
/// light enough to send.
const DEFAULT_SIZE: u32 = 1;
const DEFAULT_CUSTOM_EDGE: u32 = 1600;
const DEFAULT_QUALITY: u8 = 90;

/// The choices the dialog keeps for the session. The metadata is not
/// among them: all of it stays unless asked each time, and the location
/// goes as Settings say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    /// The entry chosen in the size list: one of [`SIZES`], or custom.
    pub size: u32,
    /// The custom long edge, in pixels.
    pub custom_edge: u32,
    pub quality: u8,
    /// The folder last chosen; Downloads until then.
    pub folder: Option<PathBuf>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            size: DEFAULT_SIZE,
            custom_edge: DEFAULT_CUSTOM_EDGE,
            quality: DEFAULT_QUALITY,
            folder: None,
        }
    }
}

impl Choices {
    /// The long edge the choices give: `None` for the original's size.
    pub fn long_edge(&self) -> Option<u32> {
        SIZES
            .get(self.size as usize)
            .map_or(Some(self.custom_edge), |(_, edge)| *edge)
    }

    /// The folder the copies go to: the one last chosen, else Downloads,
    /// else the home folder.
    pub fn folder(&self) -> PathBuf {
        self.folder.clone().unwrap_or_else(|| {
            glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(glib::home_dir)
        })
    }
}

/// The metadata kept, as Settings say of the location and the box of the
/// rest: removing all of it removes the location too.
pub fn metadata(remove_location: bool, remove_all: bool) -> ExportMetadata {
    match (remove_location, remove_all) {
        (_, true) => ExportMetadata::Nothing,
        (true, false) => ExportMetadata::WithoutLocation,
        (false, false) => ExportMetadata::Everything,
    }
}

/// "Export 12 Photos", the dialog's title.
pub fn title(photos: u32) -> String {
    match photos {
        0 => "Export Photos".to_owned(),
        1 => "Export Photo".to_owned(),
        _ => format!("Export {} Photos", thousands(photos as usize)),
    }
}

/// "12 of 48".
pub fn progress_text(progress: ExportProgress) -> String {
    format!(
        "{} of {}",
        thousands(progress.done as usize),
        thousands(progress.total as usize)
    )
}

/// "Exported 12 photos to Pictures."
pub fn report_headline(report: &ExportReport, folder: &Path) -> String {
    let name = folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    format!(
        "Exported {} to {name}.",
        counted(report.exported, "photo", "photos")
    )
}

/// The rest of what an export did, one fact a line.
pub fn report_details(report: &ExportReport) -> String {
    let mut lines: Vec<String> = report
        .failed
        .iter()
        .map(|failure| {
            format!(
                "{} {}: {}.",
                thousands(failure.count as usize),
                failure.reason,
                failure.error.trim_end_matches('.')
            )
        })
        .collect();
    if report.videos > 0 {
        lines.push(format!(
            "{} left out: Glister exports photos only.",
            counted(report.videos, "video", "videos")
        ));
    }
    if report.cancelled {
        lines.push("Cancelled: the other photos were not exported.".to_owned());
    }
    if let Some(stopped) = &report.stopped {
        lines.push(format!("The export stopped. {stopped}"));
    }
    lines.join("\n")
}

/// What the dialog says before exporting: how copies are made and named,
/// and the videos left out.
fn note_text(videos: u32) -> String {
    let mut note = "JPEG copies named after the originals; no file is replaced. Edits \
                    made in Shotwell are not applied yet."
        .to_owned();
    if videos > 0 {
        note.push_str(&format!(
            " {} left out: Glister exports photos only.",
            counted(videos, "video", "videos")
        ));
    }
    note
}

/// A label for the left column of the dialog's form.
fn row_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(1.0);
    label.add_css_class("dim-label");
    label
}

fn paragraph() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_wrap(true);
    label.set_max_width_chars(48);
    label.set_xalign(0.0);
    label
}

/// What becomes of the location, as Settings say: removed when
/// `removed`.
pub fn location_text(removed: bool) -> &'static str {
    if removed {
        "The location is removed, as set in Settings."
    } else {
        "The location is kept, as set in Settings."
    }
}

/// The folder's name, for its button.
fn folder_label(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The dialog's widgets.
struct Dialog {
    /// Weak: the window's close handler owns the dialog, which would
    /// otherwise keep the closed window, and itself, alive.
    window: glib::WeakRef<gtk::Window>,
    sizes: gtk::DropDown,
    custom_edge: gtk::SpinButton,
    quality: gtk::Scale,
    /// Whether Settings remove the location.
    remove_location: bool,
    remove_all: gtk::CheckButton,
    /// What becomes of the location, as Settings say.
    location: gtk::Label,
    folder: gtk::Button,
    error: gtk::Label,
    pages: gtk::Stack,
    progress: gtk::ProgressBar,
    headline: gtk::Label,
    details: gtk::Label,
    cancel: gtk::Button,
    export: gtk::Button,
    close: gtk::Button,
    /// Set to stop the export under way.
    stop: RefCell<Option<Arc<AtomicBool>>>,
    exporting: Cell<bool>,
}

/// Opens the dialog over `parent` for `items`, in timeline order. Exports
/// through `source`; `choices` are the session's, and keep the new ones;
/// the copies leave without location when `remove_location`. The outcome
/// is also noted through `notifications`.
pub fn open(
    parent: &gtk::Window,
    source: Rc<dyn LibrarySource>,
    notifications: &Notifications,
    items: Vec<TimelineItem>,
    choices: Rc<RefCell<Choices>>,
    remove_location: bool,
) {
    let photos = items
        .iter()
        .filter(|item| item.kind == MediaKind::Photo)
        .count() as u32;
    let videos = items.len() as u32 - photos;
    let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
    let window = gtk::Window::builder()
        .title(title(photos))
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .build();
    let dialog = Rc::new(Dialog::new(
        &window,
        videos,
        &choices.borrow(),
        remove_location,
    ));
    dialog.export.set_sensitive(photos > 0);

    let weak = Rc::downgrade(&dialog);
    let kept = Rc::clone(&choices);
    dialog.sizes.connect_selected_notify(move |sizes| {
        kept.borrow_mut().size = sizes.selected();
        if let Some(dialog) = weak.upgrade() {
            dialog
                .custom_edge
                .set_visible(sizes.selected() as usize == SIZES.len());
        }
    });
    let kept = Rc::clone(&choices);
    dialog.custom_edge.connect_value_changed(move |spin| {
        kept.borrow_mut().custom_edge = spin.value_as_int().max(1) as u32;
    });
    let kept = Rc::clone(&choices);
    dialog.quality.connect_value_changed(move |scale| {
        kept.borrow_mut().quality = scale.value().round().clamp(1.0, 100.0) as u8;
    });
    let weak = Rc::downgrade(&dialog);
    dialog.remove_all.connect_toggled(move |remove_all| {
        if let Some(dialog) = weak.upgrade() {
            // Removing everything removes the location: nothing to say.
            dialog.location.set_visible(!remove_all.is_active());
        }
    });
    let weak = Rc::downgrade(&dialog);
    let kept = Rc::clone(&choices);
    dialog.folder.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.choose_folder(Rc::clone(&kept));
        }
    });
    // Cancel closes the dialog, or, while it exports, stops the export
    // after the current photo and shows what was done.
    let weak = Rc::downgrade(&dialog);
    dialog.cancel.connect_clicked(move |cancel| {
        let Some(dialog) = weak.upgrade() else {
            return;
        };
        match dialog.stop.borrow().as_ref() {
            Some(stop) => {
                stop.store(true, Ordering::Relaxed);
                cancel.set_sensitive(false);
                dialog
                    .headline
                    .set_label("Stopping after the current photo…");
            }
            None => dialog.close(),
        }
    });
    let weak = Rc::downgrade(&dialog);
    dialog.close.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    // Closing while it exports stops the export after the current photo.
    // This handler owns the dialog: the window's handlers go as it is
    // destroyed, and with them the dialog.
    let owned = Rc::clone(&dialog);
    window.connect_close_request(move |_| {
        if let Some(stop) = owned.stop.borrow().as_ref() {
            stop.store(true, Ordering::Relaxed);
        }
        glib::Propagation::Proceed
    });
    let notifications = notifications.clone();
    let weak = Rc::downgrade(&dialog);
    dialog.export.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.start(
                Rc::clone(&source),
                &notifications,
                ids.clone(),
                choices.borrow().clone(),
            );
        }
    });
    window.present();
    dialog.export.grab_focus();
}

impl Dialog {
    /// The dialog's content, in `window`.
    fn new(window: &gtk::Window, videos: u32, choices: &Choices, remove_location: bool) -> Self {
        let cancel = gtk::Button::with_label("Cancel");
        let export = gtk::Button::with_label("Export");
        export.add_css_class("suggested-action");
        let close = gtk::Button::with_label("Close");
        close.add_css_class("suggested-action");
        close.set_visible(false);
        window.set_default_widget(Some(&export));

        let mut names: Vec<&str> = SIZES.iter().map(|(name, _)| *name).collect();
        names.push(CUSTOM);
        let sizes = gtk::DropDown::from_strings(&names);
        sizes.set_selected(choices.size.min(SIZES.len() as u32));
        sizes.update_property(&[gtk::accessible::Property::Label("Size")]);
        let custom_edge = gtk::SpinButton::with_range(16.0, 65_535.0, 1.0);
        custom_edge.set_numeric(true);
        custom_edge.set_value(f64::from(choices.custom_edge));
        custom_edge.set_tooltip_text(Some("Long edge, in pixels"));
        custom_edge.set_visible(choices.size as usize == SIZES.len());
        let size_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        size_row.append(&sizes);
        size_row.append(&custom_edge);
        let size_hint = gtk::Label::new(Some("on the long edge, never enlarged"));
        size_hint.add_css_class("dim-label");
        size_hint.set_xalign(0.0);

        let quality = gtk::Scale::with_range(gtk::Orientation::Horizontal, 50.0, 100.0, 1.0);
        quality.set_digits(0);
        quality.set_draw_value(true);
        quality.set_value_pos(gtk::PositionType::Right);
        quality.set_value(f64::from(choices.quality));
        quality.set_hexpand(true);
        quality.update_property(&[gtk::accessible::Property::Label("JPEG quality")]);

        let remove_all = gtk::CheckButton::with_label("Remove all metadata");
        remove_all.set_tooltip_text(Some(
            "The location, the date, the camera, the title, the comment and the tags",
        ));
        let location = gtk::Label::new(Some(location_text(remove_location)));
        location.add_css_class("dim-label");
        location.set_xalign(0.0);
        let metadata = gtk::Box::new(gtk::Orientation::Vertical, 4);
        metadata.append(&remove_all);
        metadata.append(&location);

        let folder_name = gtk::Label::new(Some(&folder_label(&choices.folder())));
        folder_name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let folder_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        folder_content.append(&gtk::Image::from_icon_name("folder-symbolic"));
        folder_content.append(&folder_name);
        let folder = gtk::Button::new();
        folder.set_child(Some(&folder_content));
        folder.set_tooltip_text(Some(&choices.folder().display().to_string()));
        folder.set_halign(gtk::Align::Start);

        let form = gtk::Grid::new();
        form.set_row_spacing(12);
        form.set_column_spacing(12);
        form.attach(&row_label("Size"), 0, 0, 1, 1);
        form.attach(&size_row, 1, 0, 1, 1);
        form.attach(&size_hint, 1, 1, 1, 1);
        form.attach(&row_label("JPEG quality"), 0, 2, 1, 1);
        form.attach(&quality, 1, 2, 1, 1);
        let metadata_label = row_label("Metadata");
        metadata_label.set_valign(gtk::Align::Start);
        form.attach(&metadata_label, 0, 3, 1, 1);
        form.attach(&metadata, 1, 3, 1, 1);
        form.attach(&row_label("Folder"), 0, 4, 1, 1);
        form.attach(&folder, 1, 4, 1, 1);
        let note = paragraph();
        note.add_css_class("dim-label");
        note.set_label(&note_text(videos));
        let error = paragraph();
        error.add_css_class("error");
        error.set_visible(false);
        let settings = gtk::Box::new(gtk::Orientation::Vertical, 18);
        settings.append(&form);
        settings.append(&note);
        settings.append(&error);

        let headline = paragraph();
        headline.add_css_class("settings-title");
        headline.set_label("Exporting…");
        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.update_property(&[gtk::accessible::Property::Label("Export progress")]);
        let details = paragraph();
        details.set_visible(false);
        let running = gtk::Box::new(gtk::Orientation::Vertical, 12);
        running.append(&headline);
        running.append(&progress);
        running.append(&details);

        let pages = gtk::Stack::new();
        // Only as large as the page shown, so that the window shrinks to
        // the report once the export is done; `start` keeps its width.
        pages.set_vhomogeneous(false);
        pages.set_hhomogeneous(false);
        pages.add_named(&settings, Some("settings"));
        pages.add_named(&running, Some("progress"));
        small_dialog::frame(window, &pages, &[&cancel, &export, &close]);

        let escape = gtk::ShortcutController::new();
        escape.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(gtk::NamedAction::new("window.close")),
        ));
        window.add_controller(escape);

        Self {
            window: window.downgrade(),
            sizes,
            custom_edge,
            quality,
            remove_location,
            remove_all,
            location,
            folder,
            error,
            pages,
            progress,
            headline,
            details,
            cancel,
            export,
            close,
            stop: RefCell::default(),
            exporting: Cell::new(false),
        }
    }

    /// Asks for the folder, starting from the one chosen, and keeps it.
    fn choose_folder(self: &Rc<Self>, choices: Rc<RefCell<Choices>>) {
        let chooser = gtk::FileDialog::builder()
            .title("Export To")
            .accept_label("Select")
            .modal(true)
            .initial_folder(&gio::File::for_path(choices.borrow().folder()))
            .build();
        let dialog = Rc::downgrade(self);
        let window = self.window.upgrade();
        glib::spawn_future_local(async move {
            let Some(folder) = chooser
                .select_folder_future(window.as_ref())
                .await
                .ok()
                .and_then(|folder| folder.path())
            else {
                return;
            };
            if let Some(dialog) = dialog.upgrade() {
                dialog.show_folder(&folder);
            }
            choices.borrow_mut().folder = Some(folder);
        });
    }

    fn close(&self) {
        if let Some(window) = self.window.upgrade() {
            window.close();
        }
    }

    fn show_folder(&self, folder: &Path) {
        if let Some(name) = self
            .folder
            .child()
            .and_then(|content| content.last_child())
            .and_downcast::<gtk::Label>()
        {
            name.set_label(&folder_label(folder));
        }
        self.folder
            .set_tooltip_text(Some(&folder.display().to_string()));
    }

    /// Exports `ids` as `choices` and the metadata boxes say, showing the
    /// progress, then what it did. An export that cannot start says why
    /// and leaves the choices to change.
    fn start(
        self: &Rc<Self>,
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
        ids: Vec<ItemId>,
        choices: Choices,
    ) {
        if self.exporting.replace(true) {
            return;
        }
        let folder = choices.folder();
        let settings = ExportSettings {
            long_edge: choices.long_edge(),
            quality: choices.quality,
            metadata: metadata(self.remove_location, self.remove_all.is_active()),
            folder: folder.clone(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(Some(Arc::clone(&stop)));
        self.error.set_visible(false);
        self.export.set_visible(false);
        self.headline.set_label("Exporting…");
        self.progress.set_fraction(0.0);
        self.progress.set_text(Some(""));
        // As wide as the settings were: only the height follows the page.
        self.pages.set_size_request(self.pages.width(), -1);
        self.pages.set_visible_child_name("progress");
        let progress = self.progress.clone();
        let export = source.export(
            ids,
            settings,
            Box::new(move |done| {
                progress.set_fraction(f64::from(done.done) / f64::from(done.total.max(1)));
                progress.set_text(Some(&progress_text(done)));
            }),
            stop,
        );
        let dialog = Rc::clone(self);
        let notifications = notifications.clone();
        glib::spawn_future_local(async move {
            let outcome = export.await;
            dialog.stop.replace(None);
            dialog.exporting.set(false);
            match outcome {
                Ok(report) => {
                    let headline = report_headline(&report, &folder);
                    let details = report_details(&report);
                    dialog.headline.set_label(&headline);
                    dialog.details.set_label(&details);
                    dialog.details.set_visible(!details.is_empty());
                    dialog.progress.set_visible(false);
                    dialog.cancel.set_visible(false);
                    dialog.close.set_visible(true);
                    if let Some(window) = dialog.window.upgrade() {
                        window.set_default_widget(Some(&dialog.close));
                    }
                    dialog.close.grab_focus();
                    notifications.show(&headline);
                }
                Err(error) => {
                    // Nothing was exported: the choices can change.
                    dialog.error.set_label(&error);
                    dialog.error.set_visible(true);
                    dialog.pages.set_visible_child_name("settings");
                    dialog.export.set_visible(true);
                    dialog.cancel.set_sensitive(true);
                    notifications.show(&error);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::source::ExportFailure;

    #[test]
    fn the_sizes_give_their_long_edge() {
        let edge = |size| {
            Choices {
                size,
                custom_edge: 1234,
                ..Choices::default()
            }
            .long_edge()
        };
        assert_eq!(Choices::default().long_edge(), Some(2048));
        assert_eq!(
            [edge(0), edge(1), edge(2), edge(3)],
            [None, Some(2048), Some(3840), Some(1234)]
        );
    }

    #[test]
    fn removing_all_metadata_removes_the_location() {
        assert_eq!(metadata(true, false), ExportMetadata::WithoutLocation);
        assert_eq!(metadata(false, false), ExportMetadata::Everything);
        assert_eq!(metadata(true, true), ExportMetadata::Nothing);
        assert_eq!(metadata(false, true), ExportMetadata::Nothing);
    }

    #[test]
    fn the_report_says_each_outcome_once() {
        let report = ExportReport {
            exported: 1_204,
            copies: Vec::new(),
            videos: 3,
            failed: vec![ExportFailure {
                count: 2,
                reason: "could not be read".to_owned(),
                error: "Permission denied (os error 13)".to_owned(),
            }],
            cancelled: true,
            stopped: Some("The disk is full.".to_owned()),
            elapsed: Duration::from_secs(3),
        };
        assert_eq!(
            report_headline(&report, Path::new("/home/user/Pictures/Shared")),
            "Exported 1,204 photos to Shared."
        );
        assert_eq!(
            report_details(&report),
            "2 could not be read: Permission denied (os error 13).\n\
             3 videos left out: Glister exports photos only.\n\
             Cancelled: the other photos were not exported.\n\
             The export stopped. The disk is full."
        );
        assert_eq!(report_details(&ExportReport::default()), "");
        assert_eq!(title(1), "Export Photo");
        assert_eq!(
            progress_text(ExportProgress {
                done: 3,
                total: 1_000
            }),
            "3 of 1,000"
        );
    }
}
