// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Importing a Shotwell library: what it holds, and that Glister leaves it
//! and the files untouched; then the import's progress and what it did.
//! The page's actions sit in the header's centre
//! ([`ImportPage::header_items`]). Errors go to the notifications.
//!
//! The import runs on the library's thread. Leaving the page does not
//! stop it: the page shows its outcome when opened again.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{glib, prelude::*};

use crate::{
    header_actions::HeaderItem,
    notifications::Notifications,
    sidebar::thousands,
    source::{
        ImportReport, ImportStep, LibrarySource, LocalFuture, ShotwellLibrary, ShotwellSearch,
    },
};

/// What the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Looking,
    Found,
    NotFound,
    Importing,
    Done,
}

pub struct ImportPage {
    pub widget: gtk::ScrolledWindow,
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    /// What Shotwell's library holds, or why there is none.
    summary: gtk::Label,
    folder: gtk::Label,
    /// "Don't touch my files", said plainly.
    untouched: gtk::Box,
    progress: gtk::ProgressBar,
    result: gtk::Label,
    import: gtk::Button,
    show_photos: gtk::Button,
    state: Cell<State>,
    /// A search just made, which opening the page need not repeat.
    fresh: Cell<bool>,
    /// Told when the user asks to see the photos.
    photos: RefCell<Option<Box<dyn Fn()>>>,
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

/// "12,345 photos and 678 videos, in 901 events, with 23 tags."
fn contents(library: &ShotwellLibrary) -> String {
    format!(
        "{} and {}, in {}, with {}.",
        counted(library.photos, "photo", "photos"),
        counted(library.videos, "video", "videos"),
        counted(library.events, "event", "events"),
        counted(library.tags, "tag", "tags"),
    )
}

/// `value` and the noun that goes with it.
pub(crate) fn counted(value: u32, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        thousands(value as usize),
        if value == 1 { one } else { many }
    )
}

/// What an import did, in a few plain sentences.
fn report_text(report: &ImportReport) -> String {
    let mut text = format!(
        "Imported {}, {} and {} in {:.1} s.",
        counted(
            report.added + report.updated,
            "photo or video",
            "photos and videos"
        ),
        counted(report.events, "event", "events"),
        counted(report.tags, "tag", "tags"),
        report.elapsed.as_secs_f64(),
    );
    if report.updated > 0 {
        text.push_str(&format!(
            " {} of them, imported before, were brought up to date.",
            thousands(report.updated as usize)
        ));
    }
    if report.outside > 0 {
        text.push_str(&format!(
            " {} outside the library's folder were left out.",
            thousands(report.outside as usize)
        ));
    }
    if report.missing > 0 {
        // A line of its own: in a library moved by hand, most can be.
        text.push_str(&format!(
            "\n\n{} of {} not found: they stay in the library, marked missing.",
            thousands(report.missing as usize),
            counted(report.added + report.updated, "original", "originals"),
        ));
    }
    text.push_str(if report.shotwell_unchanged {
        "\n\nShotwell's library is unchanged: same size, date and checksum as before."
    } else {
        "\n\nShotwell's library changed during the import, though Glister only read it: \
         Shotwell may be running."
    });
    text.push_str(
        "\n\nThe photos are on the timeline. Their details fill in as Glister reads the \
         files, in the background.",
    );
    text
}

fn step_text(step: ImportStep) -> &'static str {
    match step {
        ImportStep::Checking => "Noting the state of Shotwell's library…",
        ImportStep::Importing => "Importing…",
        ImportStep::Verifying => "Checking that Shotwell's library is unchanged…",
    }
}

impl ImportPage {
    pub fn new(
        source: Rc<dyn LibrarySource>,
        notifications: &Notifications,
        top_inset: i32,
    ) -> Rc<Self> {
        let heading = gtk::Label::new(Some("Shotwell library"));
        heading.add_css_class("people-heading");
        heading.set_xalign(0.0);
        let summary = paragraph(&["settings-title"]);
        let folder = paragraph(&["card-subtitle"]);
        folder.set_selectable(true);

        let untouched = gtk::Box::new(gtk::Orientation::Vertical, 8);
        untouched.add_css_class("settings-card");
        untouched.append(&{
            let title = paragraph(&["settings-title"]);
            title.set_label("Don't touch my files");
            title
        });
        untouched.append(&{
            let text = paragraph(&["card-subtitle"]);
            text.set_label(
                "Glister adopts the pictures where they are: it never moves, renames or \
                 changes them. It only reads Shotwell's library, which stays as it is, so \
                 Shotwell keeps working as before.",
            );
            text
        });

        let progress = gtk::ProgressBar::new();
        progress.set_show_text(true);
        progress.set_visible(false);
        progress.update_property(&[gtk::accessible::Property::Label("Import progress")]);
        let result = paragraph(&["card-subtitle"]);
        result.set_visible(false);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        content.set_halign(gtk::Align::Center);
        content.append(&heading);
        content.append(&summary);
        content.append(&folder);
        content.append(&untouched);
        content.append(&progress);
        content.append(&result);
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_child(Some(&content));
        widget.add_css_class("people-view");

        let import = gtk::Button::with_label("Import");
        import.add_css_class("suggested-action");
        import.set_tooltip_text(Some("Import Shotwell's library, reading it only"));
        let show_photos = gtk::Button::with_label("Show Photos");

        let page = Rc::new(Self {
            widget,
            source,
            notifications: notifications.clone(),
            summary,
            folder,
            untouched,
            progress,
            result,
            import,
            show_photos,
            state: Cell::new(State::Looking),
            fresh: Cell::new(false),
            photos: RefCell::default(),
        });
        page.show_state(State::Looking);
        let weak = Rc::downgrade(&page);
        page.import.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.start();
            }
        });
        let weak = Rc::downgrade(&page);
        page.show_photos.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade()
                && let Some(photos) = page.photos.borrow().as_ref()
            {
                photos();
            }
        });
        page
    }

    /// The header's actions on this page: Import, then Show Photos once
    /// imported. Hidden ones take no place.
    pub fn header_items(&self) -> Vec<HeaderItem> {
        vec![
            HeaderItem::Button(self.import.clone()),
            HeaderItem::Button(self.show_photos.clone()),
        ]
    }

    /// `photos` is told when the user asks to see the photos.
    pub fn connect_show_photos(&self, photos: impl Fn() + 'static) {
        self.photos.replace(Some(Box::new(photos)));
    }

    /// The page is opened: it looks for Shotwell's library again, unless
    /// it just did or an import runs.
    pub fn opened(self: &Rc<Self>) {
        if self.fresh.replace(false) || self.state.get() == State::Importing {
            return;
        }
        glib::spawn_future_local(self.search());
    }

    /// Looks for Shotwell's library and shows what it holds, or where it
    /// was looked for. Opening the page next does not look again.
    pub fn search(self: &Rc<Self>) -> LocalFuture<()> {
        let page = Rc::clone(self);
        Box::pin(async move {
            if page.state.get() == State::Importing {
                return;
            }
            page.show_state(State::Looking);
            let search = page.source.shotwell().await;
            if page.state.get() == State::Importing {
                return;
            }
            page.fresh.set(true);
            page.show_search(search);
        })
    }

    fn show_search(&self, search: Result<ShotwellSearch, String>) {
        match search {
            Ok(ShotwellSearch::Found(library)) => {
                self.summary.set_label(&contents(&library));
                match &library.folder {
                    Some(folder) => self.folder.set_label(&format!("From {folder}")),
                    None => self
                        .folder
                        .set_label("It has no photos or videos to import."),
                }
                let found = library.folder.is_some();
                self.show_state(if found { State::Found } else { State::NotFound });
            }
            Ok(ShotwellSearch::NotFound { looked_at }) => {
                self.summary.set_label("No Shotwell library found.");
                self.folder
                    .set_label(&format!("Glister looks for it at {looked_at}"));
                self.show_state(State::NotFound);
            }
            Err(error) => {
                self.summary.set_label(&error);
                self.folder.set_label("");
                self.show_state(State::NotFound);
            }
        }
    }

    fn show_state(&self, state: State) {
        self.state.set(state);
        let found = matches!(state, State::Found | State::Importing | State::Done);
        self.untouched.set_visible(found);
        self.folder
            .set_visible(!matches!(state, State::Looking) && !self.folder.label().is_empty());
        self.summary.set_visible(state != State::Looking);
        self.import
            .set_visible(matches!(state, State::Found | State::Importing));
        self.import.set_sensitive(state == State::Found);
        self.show_photos.set_visible(state == State::Done);
        self.progress.set_visible(state == State::Importing);
        self.result.set_visible(state == State::Done);
    }

    fn start(self: &Rc<Self>) {
        if self.state.get() != State::Found {
            return;
        }
        self.show_state(State::Importing);
        self.progress.set_fraction(0.0);
        self.progress
            .set_text(Some(step_text(ImportStep::Checking)));
        let progress = self.progress.clone();
        let import = self.source.import_shotwell(Box::new(move |step| {
            let done = match step {
                ImportStep::Checking => 0.0,
                ImportStep::Importing => 1.0,
                ImportStep::Verifying => 2.0,
            };
            progress.set_fraction(done / 3.0);
            progress.set_text(Some(step_text(step)));
        }));
        let page = Rc::clone(self);
        glib::spawn_future_local(async move {
            match import.await {
                Ok(report) => {
                    page.result.set_label(&report_text(&report));
                    page.show_state(State::Done);
                    page.notifications.show(if report.shotwell_unchanged {
                        "Shotwell's library is imported, and unchanged."
                    } else {
                        "Shotwell's library is imported. It changed meanwhile: Shotwell may be running."
                    });
                }
                Err(error) => {
                    page.show_state(State::Found);
                    page.notifications.show(&error);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn counts_and_reports_read_plainly() {
        let library = ShotwellLibrary {
            photos: 12_345,
            videos: 1,
            events: 901,
            tags: 23,
            folder: Some("/photos".to_owned()),
        };
        assert_eq!(
            contents(&library),
            "12,345 photos and 1 video, in 901 events, with 23 tags."
        );
        let report = ImportReport {
            added: 2,
            updated: 1_000,
            outside: 3,
            missing: 1_001,
            events: 4,
            tags: 0,
            elapsed: Duration::from_millis(420),
            shotwell_unchanged: true,
        };
        let text = report_text(&report);
        assert!(
            text.starts_with(
                "Imported 1,002 photos and videos, 4 events and 0 tags in 0.4 s. 1,000 of them, \
                 imported before, were brought up to date. 3 outside the library's folder were \
                 left out.\n\n1,001 of 1,002 originals not found: they stay in the library, \
                 marked missing."
            ),
            "{text}"
        );
        assert!(text.contains("unchanged: same size, date and checksum"));
    }
}
