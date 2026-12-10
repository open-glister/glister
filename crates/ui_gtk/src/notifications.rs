// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The one place the interface tells the user what happens: a frosted
//! pill at the bottom of the window, shown only while it has something to
//! say, as wide as what it says.
//!
//! It says one thing at a time:
//!
//! - a note, which goes away by itself ([`Notifications::show`]); one
//!   about an action that can be undone offers "Undo", as GNOME's toasts
//!   do ([`Notifications::show_undoable`]);
//! - what a job did, after a tick, its numbers first
//!   ([`Notifications::show_result`]): it stays longer, and until closed
//!   when something went wrong;
//! - otherwise a job that runs while the user goes on browsing (an
//!   import, an export, the face scan; [`Notifications::start_job`]): the
//!   pill fills with the accent as far as the job is, and ends with
//!   Cancel when the job can be cancelled. Of several, it shows the one
//!   started last that can be cancelled, so that the face scan never
//!   hides an export's Cancel, else the one started last.
//!
//! A note or a result takes the pill over from a job, which comes back
//! once it is gone.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use gtk::{glib, prelude::*};

use crate::sidebar::thousands;

/// How long a note stays.
const SHOWN_FOR: Duration = Duration::from_secs(4);

/// How long what a job did stays: there is more to read, and a button to
/// reach.
const RESULT_SHOWN_FOR: Duration = Duration::from_secs(10);

/// How long the pill takes to pass from a job to a note or back.
const TRANSITION: Duration = Duration::from_millis(200);

/// How wide a note's text gets before it wraps, in pixels and in
/// characters.
const MAX_WIDTH: i32 = 440;
const MAX_WIDTH_CHARS: i32 = 60;

/// The pill's corner radius, as its CSS draws it.
pub const NOTE_RADIUS: f32 = 12.0;

/// A button after what a job did: its label, and what it does.
pub type ResultAction<'a> = (&'a str, Box<dyn Fn()>);

/// What a job did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// How many the job did: the first number.
    pub done: u32,
    /// What that number counts: "photos exported".
    pub caption: String,
    /// Its other numbers, with what they count; those not zero.
    pub stats: Vec<(u32, &'static str)>,
    /// A line on the job: "Copied in 12.3 s."
    pub summary: String,
    /// What went wrong or was left undone, one fact a line.
    pub notes: String,
}

impl Report {
    /// The report in a sentence, its numbers first: "214 photos imported,
    /// 3 already in the library. Copied in 12.3 s.", then its notes, one a
    /// line.
    pub fn text(&self) -> String {
        let mut text = format!("{} {}", thousands(self.done as usize), self.caption);
        for (count, what) in &self.stats {
            text.push_str(&format!(", {} {what}", thousands(*count as usize)));
        }
        text.push('.');
        for more in [&self.summary, &self.notes] {
            if !more.is_empty() {
                text.push_str(if more == &self.notes { "\n" } else { " " });
                text.push_str(more);
            }
        }
        text
    }
}

/// A job the pill shows.
struct Running {
    id: u32,
    text: String,
    fraction: f64,
    /// What Cancel calls; `None` for a job that cannot be cancelled.
    cancel: Option<Rc<dyn Fn()>>,
    /// Cancel was clicked: it says it stops until it ends.
    stopping: bool,
}

/// The note shown.
struct Shown {
    /// What its button does, if it has one.
    action: Option<Box<dyn Fn()>>,
    /// Whether that button undoes an action.
    undo: bool,
    /// Hides it once its time is up.
    hide: Option<glib::SourceId>,
}

/// How a note shows.
struct Note<'a> {
    message: &'a str,
    /// After a tick: what a job did.
    tick: bool,
    /// Its button: the label, and what it does.
    action: Option<ResultAction<'a>>,
    /// Whether that button undoes an action.
    undo: bool,
    /// How long it stays; `None` until closed.
    shown_for: Option<Duration>,
}

#[derive(Clone)]
pub struct Notifications {
    /// The frosted pill, for the window's glass frame.
    pub widget: gtk::Overlay,
    pill: Rc<Pill>,
}

struct Pill {
    widget: gtk::Overlay,
    /// The accent that fills the pill as far as the job shown is,
    /// [`Self::fraction`] of its width.
    fill: gtk::DrawingArea,
    fraction: Rc<Cell<f64>>,
    /// The job, or the note in its place.
    pages: gtk::Stack,
    note: gtk::Box,
    tick: gtk::Image,
    label: gtk::Label,
    /// "Undo", or what a result offers.
    action: gtk::Button,
    close: gtk::Button,
    /// The note shown, if any.
    shown: RefCell<Option<Shown>>,
    job: gtk::Box,
    job_label: gtk::Label,
    job_cancel: gtk::Button,
    /// The jobs under way; the one started last shows.
    jobs: RefCell<Vec<Running>>,
    /// Jobs started so far: the id of the last one.
    started: Cell<u32>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self::new()
    }
}

impl Notifications {
    pub fn new() -> Self {
        let tick = gtk::Image::from_icon_name("object-select-symbolic");
        tick.add_css_class("notification-tick");
        tick.set_valign(gtk::Align::Center);
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_max_width_chars(MAX_WIDTH_CHARS);
        let action = gtk::Button::new();
        action.set_valign(gtk::Align::Center);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("circular");
        close.set_valign(gtk::Align::Center);
        close.set_tooltip_text(Some("Close"));
        let note = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        note.append(&tick);
        note.append(&label);
        note.append(&action);
        note.append(&close);

        let job_label = gtk::Label::new(None);
        job_label.add_css_class("numeric");
        let job_cancel = gtk::Button::with_label("Cancel");
        job_cancel.set_valign(gtk::Align::Center);
        let job = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        job.append(&job_label);
        job.append(&job_cancel);

        let pages = gtk::Stack::new();
        pages.set_transition_type(gtk::StackTransitionType::Crossfade);
        pages.set_transition_duration(TRANSITION.as_millis() as u32);
        // As large as the page shown.
        pages.set_hhomogeneous(false);
        pages.set_vhomogeneous(false);
        pages.add_child(&job);
        pages.add_child(&note);

        // Under the text, from edge to edge of the pill.
        let fill = gtk::DrawingArea::builder()
            .accessible_role(gtk::AccessibleRole::ProgressBar)
            .build();
        fill.update_property(&[
            gtk::accessible::Property::Label("Progress"),
            gtk::accessible::Property::ValueMin(0.0),
            gtk::accessible::Property::ValueMax(1.0),
        ]);
        fill.add_css_class("notification-fill");
        fill.set_visible(false);
        let fraction = Rc::new(Cell::new(0.0));
        let done = Rc::clone(&fraction);
        fill.set_draw_func(move |fill, cairo, width, height| {
            // Its CSS colour is the accent's.
            let colour = fill.color();
            cairo.set_source_rgba(
                colour.red().into(),
                colour.green().into(),
                colour.blue().into(),
                colour.alpha().into(),
            );
            cairo.rectangle(0.0, 0.0, f64::from(width) * done.get(), height.into());
            // A failed fill leaves the pill plain.
            let _ = cairo.fill();
        });

        let widget = gtk::Overlay::new();
        widget.add_css_class("notification");
        widget.set_overflow(gtk::Overflow::Hidden);
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.set_child(Some(&fill));
        widget.add_overlay(&pages);
        widget.set_measure_overlay(&pages, true);
        widget.set_visible(false);
        // Read out by screen readers as it appears.
        widget.set_accessible_role(gtk::AccessibleRole::Status);

        let pill = Rc::new(Pill {
            widget: widget.clone(),
            fill,
            fraction,
            pages,
            note,
            tick,
            label,
            action,
            close,
            shown: RefCell::default(),
            job,
            job_label,
            job_cancel,
            jobs: RefCell::default(),
            started: Cell::default(),
        });
        // Weakly: the pill owns its buttons.
        let weak = Rc::downgrade(&pill);
        pill.action.connect_clicked(move |_| {
            let Some(pill) = weak.upgrade() else {
                return;
            };
            let action = pill.hide_note().and_then(|shown| shown.action);
            if let Some(action) = action {
                action();
            }
        });
        let weak = Rc::downgrade(&pill);
        pill.close.connect_clicked(move |_| {
            if let Some(pill) = weak.upgrade() {
                pill.hide_note();
            }
        });
        let weak = Rc::downgrade(&pill);
        pill.job_cancel.connect_clicked(move |_| {
            let Some(pill) = weak.upgrade() else {
                return;
            };
            let cancel = {
                let mut jobs = pill.jobs.borrow_mut();
                shown_job(&jobs).and_then(|shown| {
                    jobs[shown].stopping = true;
                    jobs[shown].cancel.clone()
                })
            };
            pill.show_current();
            if let Some(cancel) = cancel {
                cancel();
            }
        });
        Self { widget, pill }
    }

    /// Tells the user `message`, in place of any note shown.
    pub fn show(&self, message: &str) {
        Pill::show_note(
            &self.pill,
            Note {
                message,
                tick: false,
                action: None,
                undo: false,
                shown_for: Some(SHOWN_FOR),
            },
        );
    }

    /// Tells the user `message`, about an action that `undo` undoes, with
    /// an "Undo" button that calls it.
    pub fn show_undoable(&self, message: &str, undo: impl Fn() + 'static) {
        Pill::show_note(
            &self.pill,
            Note {
                message,
                tick: false,
                action: Some(("Undo", Box::new(undo))),
                undo: true,
                shown_for: Some(SHOWN_FOR),
            },
        );
    }

    /// Hides the note shown if it offers to undo: another action took its
    /// place as the one Undo would undo.
    pub fn withdraw_undo(&self) {
        let undo = (self.pill.shown.borrow().as_ref()).is_some_and(|shown| shown.undo);
        if undo {
            self.pill.hide_note();
        }
    }

    /// Tells the user `message`, about something that went wrong and
    /// stays wrong (the face scan stopped), until closed.
    pub fn show_problem(&self, message: &str) {
        Pill::show_note(
            &self.pill,
            Note {
                message,
                tick: false,
                action: None,
                undo: false,
                shown_for: None,
            },
        );
    }

    /// Says what a job did, `report`, after a tick when it did something,
    /// with a button labelled `action.0` that calls `action.1`. It goes
    /// away by itself, unless the report notes what went wrong: then it
    /// stays until closed.
    pub fn show_result(&self, report: &Report, action: Option<ResultAction>) {
        Pill::show_note(
            &self.pill,
            Note {
                message: &report.text(),
                tick: report.done > 0,
                action,
                undo: false,
                shown_for: report.notes.is_empty().then_some(RESULT_SHOWN_FOR),
            },
        );
    }

    /// Shows a job's progress, saying `text`, until the [`Job`] is
    /// dropped; with a Cancel button that calls `cancel`, then says it
    /// stops, when the job can be cancelled.
    pub fn start_job(&self, text: &str, cancel: Option<Box<dyn Fn()>>) -> Job {
        glister_profiler::profile!("notification: job shown");
        let pill = &self.pill;
        let id = pill.started.get() + 1;
        pill.started.set(id);
        pill.jobs.borrow_mut().push(Running {
            id,
            text: text.to_owned(),
            fraction: 0.0,
            cancel: cancel.map(Rc::from),
            stopping: false,
        });
        pill.show_current();
        Job {
            pill: Rc::downgrade(pill),
            id,
        }
    }
}

impl Pill {
    fn show_note(pill: &Rc<Self>, note: Note) {
        glister_profiler::profile!("notification shown");
        pill.label.set_label(note.message);
        // At least as wide as its text, up to where it wraps: a wrapping
        // label left to choose takes any width from one word's up,
        // depending on the height it is offered.
        let (width, _) = pill
            .label
            .create_pango_layout(Some(note.message))
            .pixel_size();
        pill.label.set_size_request(width.min(MAX_WIDTH), -1);
        pill.tick.set_visible(note.tick);
        pill.action.set_visible(note.action.is_some());
        if let Some((label, _)) = &note.action {
            pill.action.set_label(label);
        }
        pill.close.set_visible(note.shown_for.is_none());
        let hide = note.shown_for.map(|shown_for| {
            let weak = Rc::downgrade(pill);
            glib::timeout_add_local_once(shown_for, move || {
                if let Some(pill) = weak.upgrade() {
                    // It ran: there is nothing left to remove.
                    if let Some(shown) = pill.shown.borrow_mut().as_mut() {
                        shown.hide = None;
                    }
                    pill.hide_note();
                }
            })
        });
        let previous = pill.shown.replace(Some(Shown {
            action: note.action.map(|(_, action)| action),
            undo: note.undo,
            hide,
        }));
        if let Some(previous) = previous.and_then(|previous| previous.hide) {
            previous.remove();
        }
        pill.show_current();
    }

    /// Hides the note shown, now, and returns it.
    fn hide_note(&self) -> Option<Shown> {
        let mut shown = self.shown.take();
        if let Some(pending) = shown.as_mut().and_then(|shown| shown.hide.take()) {
            pending.remove();
        }
        self.show_current();
        shown
    }

    /// Shows what the pill says now: the note, else a job, else nothing.
    fn show_current(&self) {
        let noted = self.shown.borrow().is_some();
        let jobs = self.jobs.borrow();
        let job = shown_job(&jobs).map(|shown| &jobs[shown]);
        if let Some(job) = job {
            self.job_label.set_label(if job.stopping {
                "Stopping…"
            } else {
                &job.text
            });
            self.job_cancel.set_visible(job.cancel.is_some());
            self.job_cancel.set_sensitive(!job.stopping);
            self.fraction.set(job.fraction);
            self.fill
                .update_property(&[gtk::accessible::Property::ValueNow(job.fraction)]);
            self.fill.queue_draw();
        }
        self.fill.set_visible(job.is_some() && !noted);
        if noted {
            self.pages.set_visible_child(&self.note);
        } else if job.is_some() {
            self.pages.set_visible_child(&self.job);
        }
        self.widget.set_visible(noted || job.is_some());
    }
}

/// Which of `jobs` the pill shows: the one started last that can be
/// cancelled, else the one started last.
fn shown_job(jobs: &[Running]) -> Option<usize> {
    (jobs.iter().rposition(|job| job.cancel.is_some())).or(jobs.len().checked_sub(1))
}

/// A job shown in the notifications, from [`Notifications::start_job`]:
/// its progress goes away with it.
pub struct Job {
    pill: Weak<Pill>,
    id: u32,
}

impl Job {
    /// Shows `fraction` of it done, saying `text`.
    pub fn progress(&self, fraction: f64, text: &str) {
        let Some(pill) = self.pill.upgrade() else {
            return;
        };
        if let Some(job) = (pill.jobs.borrow_mut().iter_mut()).find(|job| job.id == self.id) {
            job.fraction = fraction.clamp(0.0, 1.0);
            text.clone_into(&mut job.text);
        }
        pill.show_current();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(pill) = self.pill.upgrade() {
            pill.jobs.borrow_mut().retain(|job| job.id != self.id);
            pill.show_current();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_reads_as_a_sentence_its_numbers_first() {
        let report = Report {
            done: 1214,
            caption: "photos imported".to_owned(),
            stats: vec![(3, "already in the library")],
            summary: "Copied in 12.3 s.".into(),
            notes: "a.jpg: unreadable".into(),
        };
        assert_eq!(
            report.text(),
            "1,214 photos imported, 3 already in the library. Copied in 12.3 s.\na.jpg: unreadable"
        );
        let nothing = Report {
            caption: "photos exported".to_owned(),
            ..Report::default()
        };
        assert_eq!(nothing.text(), "0 photos exported.");
    }

    #[gtk::test]
    fn the_pill_says_one_thing_at_a_time_and_goes_back_to_the_job() {
        let notifications = Notifications::new();
        let (widget, pill) = (&notifications.widget, &notifications.pill);
        assert!(!widget.is_visible());

        // A job that cannot be cancelled, then one that can: the last shows.
        let scan = notifications.start_job("Looking for faces", None);
        assert!(widget.is_visible() && pill.fill.is_visible());
        assert!(!pill.job_cancel.is_visible());
        let cancelled = Rc::new(Cell::new(false));
        let cancel = Rc::clone(&cancelled);
        let export =
            notifications.start_job("Exporting…", Some(Box::new(move || cancel.set(true))));
        export.progress(0.5, "Exporting 1 of 2");
        scan.progress(0.25, "Looking for faces: 1 of 4");
        assert_eq!(pill.job_label.label(), "Exporting 1 of 2");
        assert_eq!(pill.fraction.get(), 0.5);
        assert!(pill.job_cancel.is_visible());

        // A note takes the pill over, without the fill, then gives it back.
        notifications.show("Rotated 1 photo.");
        assert_eq!(
            pill.pages.visible_child().as_ref(),
            Some(pill.note.upcast_ref())
        );
        assert!(!pill.fill.is_visible() && !pill.tick.is_visible());
        pill.hide_note();
        assert_eq!(
            pill.pages.visible_child().as_ref(),
            Some(pill.job.upcast_ref())
        );
        assert!(pill.fill.is_visible());

        // Cancel says it stops; the progress no longer says otherwise.
        pill.job_cancel.emit_clicked();
        assert!(cancelled.get());
        export.progress(1.0, "Exporting 2 of 2");
        assert_eq!(pill.job_label.label(), "Stopping…");
        assert!(!pill.job_cancel.is_sensitive());

        // A job that cannot be cancelled, started later, does not hide it.
        let import = notifications.start_job("Importing…", None);
        assert_eq!(pill.job_label.label(), "Stopping…");
        drop(import);

        // Once it ends, the job under it shows again.
        drop(export);
        assert_eq!(pill.job_label.label(), "Looking for faces: 1 of 4");
        assert_eq!(pill.fraction.get(), 0.25);
        drop(scan);
        assert!(!widget.is_visible());
    }

    #[gtk::test]
    fn a_result_shows_its_tick_and_button_and_stays_when_something_went_wrong() {
        let notifications = Notifications::new();
        let pill = &notifications.pill;
        let shown = Rc::new(Cell::new(false));
        let show = Rc::clone(&shown);
        let report = Report {
            done: 1,
            caption: "photo exported".to_owned(),
            ..Report::default()
        };
        notifications.show_result(
            &report,
            Some(("Show in Files", Box::new(move || show.set(true)))),
        );
        assert!(pill.tick.is_visible() && pill.action.is_visible());
        assert!(!pill.close.is_visible(), "it goes away by itself");
        assert_eq!(pill.label.label(), "1 photo exported.");
        pill.action.emit_clicked();
        assert!(shown.get() && !notifications.widget.is_visible());

        // Nothing done, and why: no tick, and it stays until closed.
        let failed = Report {
            caption: "photos exported".to_owned(),
            notes: "The folder cannot be written.".into(),
            ..Report::default()
        };
        notifications.show_result(&failed, None);
        assert!(!pill.tick.is_visible() && !pill.action.is_visible());
        assert!(
            pill.shown
                .borrow()
                .as_ref()
                .is_some_and(|shown| shown.hide.is_none())
        );
        pill.close.emit_clicked();
        assert!(!notifications.widget.is_visible());

        // An undoable note goes when another action takes Undo's place.
        notifications.show("Saved.");
        notifications.withdraw_undo();
        assert!(notifications.widget.is_visible());
        notifications.show_undoable("Deleted 1 photo.", || {});
        notifications.withdraw_undo();
        assert!(!notifications.widget.is_visible());
    }
}
