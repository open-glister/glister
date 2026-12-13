// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Export…": copies of the selection, or of the picture viewed, in a
//! folder, for sharing. It shows in the window's frosted card
//! ([`crate::window_card`]): no title, the Export button says what it
//! will do ("Export 12 Photos and 3 Videos"). Esc, Cancel and a click
//! beside the card close it.
//!
//! Photos leave as JPEG copies: their size (the original's, or a long edge
//! of 2048, 3840 or a custom number of pixels, never larger than the
//! original, as the words beside the list say) and the JPEG quality. Videos leave as they are ("Original"),
//! or smaller: the standard heights under the tallest video chosen, among
//! 2160p, 1080p, 720p and 480p; a video already that small goes as it is.
//! Each row shows only when the selection holds its kind.
//!
//! One bar says what the choices give before exporting: the size of the
//! originals, read from the library in one query before the panel shows,
//! and, inside it, about what the copies will take ([`estimated_size`]),
//! which follows the choices: a size alone, which the bar's tooltip says
//! is an estimate.
//!
//! The metadata goes as Settings say ("Remove location", on until turned
//! off, and "Remove all metadata"): the panel has no row for it. The sizes,
//! the quality and the folder stay as last used in the session; the folder
//! starts as Downloads. Export closes the panel; the progress, with
//! Cancel, then what was exported, its numbers first, show in the
//! notifications while the user goes on browsing, with "Show in Files" to
//! see the copies. One export runs at a time.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gtk::{gio, glib, prelude::*};

use crate::{
    format::file_size,
    import_page::counted,
    notifications::{Notifications, Report},
    sidebar::thousands,
    source::{
        ExportMetadata, ExportProgress, ExportReport, ExportSettings, ExportSize, ItemId,
        LibrarySource, MediaKind, TimelineItem,
    },
    window_card::{self, SizeBar, WindowCard},
};

/// The photos' sizes offered, as the list shows them, with their long
/// edge.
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
/// The videos' heights offered under "Original", tallest first: a
/// video's height as it is named, its short side.
const VIDEO_HEIGHTS: [u32; 4] = [2160, 1080, 720, 480];

/// About what a JPEG takes for each pixel at a quality, in bytes, by the
/// export's encoder (4:2:0 below quality 90, 4:4:4 from 90 up). Quality
/// 90 is measured: 76 photos exported at 2048 pixels took 0.25 byte a
/// pixel. The others stand to it as JPEG sizes usually do. Between two of
/// them, in proportion.
const JPEG_BYTES_PER_PIXEL: [(u8, f64); 5] =
    [(50, 0.07), (75, 0.11), (90, 0.25), (95, 0.37), (100, 0.75)];

/// The choices the panel keeps for the session. The metadata is not
/// among them: it goes as Settings say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    /// The entry chosen in the size list: one of [`SIZES`], or custom.
    pub size: u32,
    /// The custom long edge, in pixels.
    pub custom_edge: u32,
    pub quality: u8,
    /// The videos' height at most; `None` for their own.
    pub video_height: Option<u32>,
    /// The folder last chosen; Downloads until then.
    pub folder: Option<PathBuf>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            size: DEFAULT_SIZE,
            custom_edge: DEFAULT_CUSTOM_EDGE,
            quality: DEFAULT_QUALITY,
            video_height: None,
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

/// The metadata kept, as Settings say: removing all of it removes the
/// location too.
pub fn metadata(remove_location: bool, remove_all: bool) -> ExportMetadata {
    match (remove_location, remove_all) {
        (_, true) => ExportMetadata::Nothing,
        (true, false) => ExportMetadata::WithoutLocation,
        (false, false) => ExportMetadata::Everything,
    }
}

/// "Export 12 Photos and 3 Videos", the Export button's label.
pub fn export_label(photos: u32, videos: u32) -> String {
    let kinds: Vec<String> = [(photos, "Photo", "Photos"), (videos, "Video", "Videos")]
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, one, many)| counted(count, one, many))
        .collect();
    if kinds.is_empty() {
        "Export".to_owned()
    } else {
        format!("Export {}", kinds.join(" and "))
    }
}

/// The heights offered for videos whose tallest is `tallest` pixels on
/// its short side: the standard ones strictly smaller.
pub fn video_heights(tallest: u32) -> Vec<u32> {
    VIDEO_HEIGHTS
        .into_iter()
        .filter(|height| *height < tallest)
        .collect()
}

/// About what a JPEG of `quality` takes for each of its pixels, in bytes.
fn jpeg_bytes_per_pixel(quality: u8) -> f64 {
    let table = JPEG_BYTES_PER_PIXEL;
    let quality = quality.clamp(table[0].0, table[table.len() - 1].0);
    let above = table
        .iter()
        .position(|(step, _)| *step >= quality)
        .unwrap_or(table.len() - 1)
        .max(1);
    let ((low, light), (high, heavy)) = (table[above - 1], table[above]);
    light + (heavy - light) * f64::from(quality - low) / f64::from(high - low)
}

/// About what the copies of `sizes` will take, in bytes: a guess for the
/// panel's bar, not a promise.
///
/// - A photo: its copy's pixels, fitted to `long_edge` and never
///   enlarged, times what a JPEG of `quality` takes for each
///   ([`JPEG_BYTES_PER_PIXEL`]); its file's size when its pixel size is
///   unknown.
/// - A video: its file's size as it is; made smaller, to `video_height`
///   on its short side, that size times the share of its pixels left, as
///   if each pixel kept its bits.
pub fn estimated_size(
    sizes: &[ExportSize],
    long_edge: Option<u32>,
    quality: u8,
    video_height: Option<u32>,
) -> u64 {
    let per_pixel = jpeg_bytes_per_pixel(quality);
    sizes
        .iter()
        .map(|item| {
            let (long, short) = (
                f64::from(item.width.max(item.height)),
                f64::from(item.width.min(item.height)),
            );
            if short == 0.0 {
                return item.bytes;
            }
            if item.video {
                let scale = video_height.map_or(1.0, |height| (f64::from(height) / short).min(1.0));
                (item.bytes as f64 * scale * scale).round() as u64
            } else {
                let scale = long_edge.map_or(1.0, |edge| (f64::from(edge) / long).min(1.0));
                (long * short * scale * scale * per_pixel).round() as u64
            }
        })
        .sum()
}

/// "12 of 48".
pub fn progress_text(progress: ExportProgress) -> String {
    format!(
        "{} of {}",
        thousands(progress.done as usize),
        thousands(progress.total as usize)
    )
}

/// What an export into `folder` did, as the notifications say it: "12
/// photos and 3 videos exported" first, then what went wrong.
pub fn report_of(report: &ExportReport, folder: &Path) -> Report {
    let (photos, videos) = (report.photos, report.videos);
    let photo = if photos == 1 { "photo" } else { "photos" };
    let (done, caption) = match (photos, videos) {
        (_, 0) => (photos, format!("{photo} exported")),
        (0, _) => (
            videos,
            format!("{} exported", if videos == 1 { "video" } else { "videos" }),
        ),
        _ => (
            photos,
            format!(
                "{photo} and {} exported",
                counted(videos, "video", "videos")
            ),
        ),
    };
    Report {
        done,
        caption,
        stats: Vec::new(),
        summary: format!(
            "Copied to {} in {:.1} s.",
            folder_label(folder),
            report.elapsed.as_secs_f64()
        ),
        notes: report_notes(report),
    }
}

/// What else an export did, or did not, one fact a line.
pub fn report_notes(report: &ExportReport) -> String {
    let mut lines = Vec::new();
    match report.not_reduced {
        0 => {}
        1 => lines.push(
            "1 video copied at its original size: it could not be made smaller safely.".to_owned(),
        ),
        count => lines.push(format!(
            "{} videos copied at their original size: they could not be made smaller safely.",
            thousands(count as usize)
        )),
    }
    lines.extend(report.failed.iter().map(|failure| {
        format!(
            "{} {}: {}.",
            thousands(failure.count as usize),
            failure.reason,
            failure.error.trim_end_matches('.')
        )
    }));
    if report.cancelled {
        lines.push("Cancelled: the rest was not exported.".to_owned());
    }
    if let Some(stopped) = &report.stopped {
        lines.push(format!("The export stopped. {stopped}"));
    }
    lines.join("\n")
}

/// A label for the left column of the panel's form.
fn row_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(1.0);
    label.add_css_class("dim-label");
    label
}

/// The folder's name, for its button.
fn folder_label(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// "Export…", in the window's card.
pub struct ExportPanel {
    card: Rc<WindowCard>,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// The session's choices.
    choices: Rc<RefCell<Choices>>,
    /// The form shown, which the card keeps while it shows it.
    form: RefCell<Weak<Form>>,
}

/// The widgets of the panel while it is open, made anew each time.
struct Form {
    /// The photos' size and quality; `None` without photos.
    photos: Option<PhotoRows>,
    /// The videos' size, with the heights it offers after "Original";
    /// `None` without videos.
    videos: Option<(gtk::DropDown, Vec<u32>)>,
    /// The sizes' bar, with what it says of the copies and of the
    /// originals, and the originals' sizes; `None` when the library could
    /// not say them.
    bar: Option<Sizes>,
    folder: gtk::Button,
    cancel: gtk::Button,
    export: gtk::Button,
}

struct PhotoRows {
    sizes: gtk::DropDown,
    custom_edge: gtk::SpinButton,
    quality: gtk::Scale,
}

struct Sizes {
    bar: SizeBar,
    sizes: Vec<ExportSize>,
    /// The originals' size, in bytes.
    originals: u64,
}

impl ExportPanel {
    /// The panel, shown in `card`, exporting through `source` and saying
    /// how it goes in `notifications`.
    pub fn new(
        card: &Rc<WindowCard>,
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
    ) -> Rc<Self> {
        Rc::new(Self {
            card: Rc::clone(card),
            source,
            notifications: notifications.clone(),
            choices: Rc::default(),
            form: RefCell::default(),
        })
    }

    /// Opens the panel for `items`, in timeline order, whose `sizes` the
    /// library gave, if it could. The copies keep `metadata`; the report
    /// offers `show_in_files` for them.
    pub fn open(
        self: &Rc<Self>,
        items: &[TimelineItem],
        sizes: Option<Vec<ExportSize>>,
        metadata: ExportMetadata,
        show_in_files: Rc<dyn Fn(PathBuf)>,
    ) {
        let photos = items
            .iter()
            .filter(|item| item.kind == MediaKind::Photo)
            .count() as u32;
        let videos = items.len() as u32 - photos;
        let ids: Vec<ItemId> = items.iter().map(|item| item.id).collect();
        let content = WindowCard::content();
        let form = Rc::new(Form::new(
            &content,
            (photos, videos),
            sizes,
            &self.choices.borrow(),
        ));
        form.show_sizes(&self.choices.borrow());

        // Each choice is kept for the session, and the bar follows it.
        let changed = {
            let (weak, choices) = (Rc::downgrade(&form), Rc::clone(&self.choices));
            Rc::new(move |change: &dyn Fn(&mut Choices)| {
                change(&mut choices.borrow_mut());
                if let Some(form) = weak.upgrade() {
                    form.show_sizes(&choices.borrow());
                }
            })
        };
        if let Some(rows) = &form.photos {
            let (weak, kept) = (Rc::downgrade(&form), Rc::clone(&changed));
            rows.sizes.connect_selected_notify(move |sizes| {
                let size = sizes.selected();
                if let Some(rows) = weak
                    .upgrade()
                    .as_ref()
                    .and_then(|form| form.photos.as_ref())
                {
                    rows.custom_edge.set_visible(size as usize == SIZES.len());
                }
                kept(&|choices| choices.size = size);
            });
            let kept = Rc::clone(&changed);
            rows.custom_edge.connect_value_changed(move |spin| {
                let edge = spin.value_as_int().max(1) as u32;
                kept(&|choices| choices.custom_edge = edge);
            });
            let kept = Rc::clone(&changed);
            rows.quality.connect_value_changed(move |scale| {
                let quality = scale.value().round().clamp(1.0, 100.0) as u8;
                kept(&|choices| choices.quality = quality);
            });
        }
        if let Some((heights, _)) = &form.videos {
            let (weak, kept) = (Rc::downgrade(&form), Rc::clone(&changed));
            heights.connect_selected_notify(move |_| {
                if let Some(form) = weak.upgrade() {
                    let height = form.video_height();
                    kept(&|choices| choices.video_height = height);
                }
            });
        }
        let weak = Rc::downgrade(self);
        form.folder.connect_clicked(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.choose_folder();
            }
        });
        let card = Rc::downgrade(&self.card);
        form.cancel.connect_clicked(move |_| {
            if let Some(card) = card.upgrade() {
                card.close();
            }
        });
        let weak = Rc::downgrade(self);
        form.export.connect_clicked(move |_| {
            let Some(panel) = weak.upgrade() else {
                return;
            };
            // What the form shows: a height kept from another selection
            // may not be offered for this one.
            let video_height = panel
                .form
                .borrow()
                .upgrade()
                .and_then(|form| form.video_height());
            panel.card.close();
            let choices = panel.choices.borrow().clone();
            export(
                Rc::clone(&panel.source),
                &panel.notifications,
                ids.clone(),
                ExportSettings {
                    long_edge: choices.long_edge(),
                    video_height,
                    quality: choices.quality,
                    metadata,
                    folder: choices.folder(),
                },
                Rc::clone(&show_in_files),
            );
        });

        self.form.replace(Rc::downgrade(&form));
        self.card
            .open(&content, &form.export.clone(), &form.export.clone(), form);
    }

    /// Asks for the folder, starting from the one chosen, and keeps it.
    fn choose_folder(self: &Rc<Self>) {
        let chooser = gtk::FileDialog::builder()
            .title("Export To")
            .accept_label("Select")
            .modal(true)
            .initial_folder(&gio::File::for_path(self.choices.borrow().folder()))
            .build();
        let panel = Rc::downgrade(self);
        let window = self.card.card.root().and_downcast::<gtk::Window>();
        glib::spawn_future_local(async move {
            let Some(folder) = chooser
                .select_folder_future(window.as_ref())
                .await
                .ok()
                .and_then(|folder| folder.path())
            else {
                return;
            };
            let Some(panel) = panel.upgrade() else {
                return;
            };
            if let Some(form) = panel.form.borrow().upgrade() {
                form.show_folder(&folder);
            }
            panel.choices.borrow_mut().folder = Some(folder);
        });
    }
}

/// Exports `ids` through `source` as `settings` say, its progress, then
/// what it did, in `notifications`, with `show_in_files` for the copies.
fn export(
    source: Rc<dyn LibrarySource>,
    notifications: &Notifications,
    ids: Vec<ItemId>,
    settings: ExportSettings,
    show_in_files: Rc<dyn Fn(PathBuf)>,
) {
    // One export at a time.
    thread_local!(static EXPORTING: Cell<bool> = const { Cell::new(false) });
    if EXPORTING.replace(true) {
        notifications.show("Another export is under way: wait for it, or cancel it.");
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let job = notifications.start_job(
        "Exporting…",
        Some(Box::new(move || stopping.store(true, Ordering::Relaxed))),
    );
    let job = Rc::new(job);
    let folder = settings.folder.clone();
    let shown = Rc::downgrade(&job);
    let export = source.export(
        ids,
        settings,
        Box::new(move |done| {
            if let Some(job) = shown.upgrade() {
                // Within a long video too.
                job.progress(
                    (f64::from(done.done) + done.part) / f64::from(done.total.max(1)),
                    &format!("Exporting {}", progress_text(done)),
                );
            }
        }),
        stop,
    );
    // Closing the window does not cut a copy short: Glister quits once
    // the export ends.
    let hold = gio::Application::default().map(|app| app.hold());
    let notifications = notifications.clone();
    glib::spawn_future_local(async move {
        let outcome = export.await;
        drop(hold);
        drop(job);
        EXPORTING.set(false);
        match outcome {
            Ok(report) => {
                let first = report.copies.first().cloned();
                let action = first.map(|copy| {
                    (
                        "Show in Files",
                        Box::new(move || show_in_files(copy.clone())) as Box<dyn Fn()>,
                    )
                });
                notifications.show_result(&report_of(&report, &folder), action);
            }
            // Nothing was exported: the pill says why until closed.
            Err(error) => notifications.show_result(
                &Report {
                    caption: "copies made".to_owned(),
                    notes: error,
                    ..Report::default()
                },
                None,
            ),
        }
    });
}

impl Form {
    /// The panel's content, in `content`, for `photos` and `videos` of the
    /// `sizes` given.
    fn new(
        content: &gtk::Box,
        (photos, videos): (u32, u32),
        sizes: Option<Vec<ExportSize>>,
        choices: &Choices,
    ) -> Self {
        let form = gtk::Grid::new();
        form.set_row_spacing(12);
        form.set_column_spacing(12);
        let mut row = 0;
        let mut attach = |label: &str, widget: &gtk::Widget| {
            form.attach(&row_label(label), 0, row, 1, 1);
            form.attach(widget, 1, row, 1, 1);
            row += 1;
        };

        let photo_rows = (photos > 0).then(|| {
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
            // What a size means, beside the list; a custom edge between.
            let size_hint = gtk::Label::new(Some("on the long edge,\nnever enlarged"));
            size_hint.add_css_class("dim-label");
            size_hint.add_css_class("caption");
            size_hint.set_xalign(0.0);
            size_row.append(&size_hint);

            let quality = gtk::Scale::with_range(gtk::Orientation::Horizontal, 50.0, 100.0, 1.0);
            quality.set_digits(0);
            quality.set_draw_value(true);
            quality.set_value_pos(gtk::PositionType::Right);
            quality.set_value(f64::from(choices.quality));
            quality.set_hexpand(true);
            quality.update_property(&[gtk::accessible::Property::Label("JPEG quality")]);

            attach(
                if videos > 0 { "Photo size" } else { "Size" },
                size_row.upcast_ref(),
            );
            attach("JPEG quality", quality.upcast_ref());
            PhotoRows {
                sizes,
                custom_edge,
                quality,
            }
        });

        let video_rows = (videos > 0).then(|| {
            let tallest = sizes
                .iter()
                .flatten()
                .filter(|item| item.video)
                .map(|item| item.width.min(item.height))
                .max()
                .unwrap_or(0);
            let offered = video_heights(tallest);
            let names: Vec<String> = std::iter::once("Original".to_owned())
                .chain(offered.iter().map(|height| format!("{height}p")))
                .collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let heights = gtk::DropDown::from_strings(&names);
            // "Original" unless the height last chosen is offered.
            let chosen = choices
                .video_height
                .and_then(|height| offered.iter().position(|offered| *offered == height))
                .map_or(0, |position| position + 1);
            heights.set_selected(chosen as u32);
            heights.set_halign(gtk::Align::Start);
            heights.update_property(&[gtk::accessible::Property::Label("Video size")]);
            attach("Video size", heights.upcast_ref());
            (heights, offered)
        });

        let folder_name = gtk::Label::new(Some(&folder_label(&choices.folder())));
        folder_name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let folder_content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        folder_content.append(&gtk::Image::from_icon_name("folder-symbolic"));
        folder_content.append(&folder_name);
        let folder = gtk::Button::new();
        folder.set_child(Some(&folder_content));
        folder.set_tooltip_text(Some(&choices.folder().display().to_string()));
        folder.set_halign(gtk::Align::Start);
        attach("Folder", folder.upcast_ref());
        content.append(&form);

        let bar = sizes.map(|sizes| {
            let originals = sizes.iter().map(|item| item.bytes).sum();
            let bar = SizeBar::new(&format!("Originals {}", file_size(originals)));
            content.append(&bar.widget);
            Sizes {
                bar,
                sizes,
                originals,
            }
        });

        let (buttons, cancel, export) = window_card::buttons(&export_label(photos, videos));
        content.append(&buttons);

        Self {
            photos: photo_rows,
            videos: video_rows,
            bar,
            folder,
            cancel,
            export,
        }
    }

    /// The videos' height the form shows: `None` for "Original".
    fn video_height(&self) -> Option<u32> {
        let (heights, offered) = self.videos.as_ref()?;
        let chosen = (heights.selected() as usize).checked_sub(1)?;
        offered.get(chosen).copied()
    }

    /// Writes in the bar about what the copies will take with `choices`,
    /// of what the originals take.
    fn show_sizes(&self, choices: &Choices) {
        let Some(bar) = &self.bar else {
            return;
        };
        let copies = estimated_size(
            &bar.sizes,
            choices.long_edge(),
            choices.quality,
            self.video_height(),
        );
        let copies_size = file_size(copies);
        bar.bar.show_part(
            &copies_size,
            copies as f64 / bar.originals.max(1) as f64,
            &format!(
                "The copies will take about {copies_size}, an estimate; the originals take {}.",
                file_size(bar.originals)
            ),
        );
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
    fn the_button_says_what_it_exports() {
        assert_eq!(export_label(12, 0), "Export 12 Photos");
        assert_eq!(export_label(1, 0), "Export 1 Photo");
        assert_eq!(export_label(0, 3), "Export 3 Videos");
        assert_eq!(export_label(1_200, 1), "Export 1,200 Photos and 1 Video");
    }

    #[test]
    fn videos_are_offered_the_standard_heights_under_the_tallest() {
        assert_eq!(video_heights(2160), [1080, 720, 480]);
        // A portrait phone video in 4K is 2160 on its short side.
        assert_eq!(video_heights(3000), [2160, 1080, 720, 480]);
        assert_eq!(video_heights(1080), [720, 480]);
        assert_eq!(video_heights(481), [480]);
        assert!(video_heights(480).is_empty());
        assert!(video_heights(0).is_empty());
    }

    fn photo(width: u32, height: u32, bytes: u64) -> ExportSize {
        ExportSize {
            video: false,
            bytes,
            width,
            height,
        }
    }

    fn video(width: u32, height: u32, bytes: u64) -> ExportSize {
        ExportSize {
            video: true,
            ..photo(width, height, bytes)
        }
    }

    #[test]
    fn a_jpeg_takes_more_for_each_pixel_as_quality_rises() {
        let close = |quality, bytes: f64| (jpeg_bytes_per_pixel(quality) - bytes).abs() < 1e-9;
        assert!(close(90, 0.25) && close(100, 0.75));
        // Under the scale's lowest, the lowest.
        assert!(close(1, 0.07));
        // Between 75 and 90, in proportion.
        assert!(close(80, 0.11 + 0.14 / 3.0));
        assert!((50..100).all(|q| jpeg_bytes_per_pixel(q) < jpeg_bytes_per_pixel(q + 1)));
    }

    #[test]
    fn the_copies_size_is_estimated_from_pixels_and_choices() {
        // A photo: its copy's pixels at the quality's weight.
        let photos = [photo(4000, 3000, 9_000_000)];
        assert_eq!(estimated_size(&photos, None, 90, None), 3_000_000);
        assert_eq!(estimated_size(&photos, Some(2000), 90, None), 750_000);
        // Never enlarged; portrait as landscape.
        assert_eq!(
            estimated_size(&[photo(3000, 4000, 1)], Some(8000), 100, None),
            9_000_000
        );
        // Its file's size when its pixel size is unknown.
        assert_eq!(
            estimated_size(&[photo(0, 0, 777)], Some(2048), 90, None),
            777
        );

        // A video as it is: its size. Smaller: its pixels' share.
        let videos = [
            video(3840, 2160, 400_000_000),
            video(1080, 1920, 100_000_000),
            video(0, 0, 5),
        ];
        assert_eq!(estimated_size(&videos, None, 90, None), 500_000_005);
        assert_eq!(
            estimated_size(&videos, None, 90, Some(1080)),
            100_000_000 + 100_000_000 + 5
        );
        assert_eq!(
            estimated_size(&videos, None, 90, Some(720)),
            44_444_444 + 44_444_444 + 5
        );
        // Photos and videos together, each by its own choice.
        let both = [photos[0], videos[0]];
        assert_eq!(
            estimated_size(&both, Some(2000), 90, Some(1080)),
            750_000 + 100_000_000
        );
        assert_eq!(estimated_size(&[], None, 90, None), 0);
    }

    #[test]
    fn the_report_says_each_outcome_once() {
        let report = ExportReport {
            photos: 1_204,
            videos: 3,
            copies: Vec::new(),
            not_reduced: 2,
            failed: vec![ExportFailure {
                count: 2,
                reason: "could not be read".to_owned(),
                error: "Permission denied (os error 13)".to_owned(),
            }],
            cancelled: true,
            stopped: Some("The disk is full.".to_owned()),
            elapsed: Duration::from_secs(3),
        };
        let notes = "2 videos copied at their original size: they could not be made smaller \
                     safely.\n\
                     2 could not be read: Permission denied (os error 13).\n\
                     Cancelled: the rest was not exported.\n\
                     The export stopped. The disk is full.";
        assert_eq!(
            report_of(&report, Path::new("/home/user/Pictures/Shared")),
            Report {
                done: 1_204,
                caption: "photos and 3 videos exported".to_owned(),
                stats: Vec::new(),
                summary: "Copied to Shared in 3.0 s.".to_owned(),
                notes: notes.to_owned(),
            }
        );
        assert_eq!(report_notes(&ExportReport::default()), "");
        let said = |photos, videos| {
            let report = ExportReport {
                photos,
                videos,
                ..ExportReport::default()
            };
            report_of(&report, Path::new("/tmp/Shared")).text()
        };
        assert_eq!(
            said(12, 3),
            "12 photos and 3 videos exported. Copied to Shared in 0.0 s."
        );
        assert_eq!(
            said(1, 1),
            "1 photo and 1 video exported. Copied to Shared in 0.0 s."
        );
        assert_eq!(said(1, 0), "1 photo exported. Copied to Shared in 0.0 s.");
        assert_eq!(said(0, 2), "2 videos exported. Copied to Shared in 0.0 s.");
        assert_eq!(
            progress_text(ExportProgress {
                done: 3,
                total: 1_000,
                part: 0.5
            }),
            "3 of 1,000"
        );
    }
}
