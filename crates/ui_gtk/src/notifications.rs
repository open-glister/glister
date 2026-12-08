// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The one place the interface tells the user what happened: a frosted
//! pane at the bottom of the window. Every status and error message goes
//! through [`Notifications::show`], as a note that goes away by itself. A
//! note about an action that can be undone offers an "Undo" button, as
//! GNOME's toasts do ([`Notifications::show_undoable`]).
//!
//! The same pane holds a job that runs while the user goes on browsing
//! (an export): its progress, with Cancel, while it runs
//! ([`Notifications::start_job`]), with a note above it. Then a card
//! centred over the window says what it did, its numbers first, as an
//! import's card says it ([`Job::report`]), until a click puts it away.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::{glib, prelude::*};

use crate::report_card::{Report, ReportCard};

/// How long a note stays.
const SHOWN_FOR: Duration = Duration::from_secs(4);

/// The note's corner radius, as its CSS draws it.
pub const NOTE_RADIUS: f32 = 12.0;

/// What a button of the pane does, once set.
type Action = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// A button under a job's report: its label, and what it does.
pub type ReportAction<'a> = (&'a str, Box<dyn Fn()>);

#[derive(Clone)]
pub struct Notifications {
    /// The frosted pane, for the window's glass frame.
    pub widget: gtk::Box,
    /// A job's report, frosted too, centred over the window.
    pub report: Rc<ReportCard>,
    note: gtk::Box,
    label: gtk::Label,
    /// Shown with a note about an action that can be undone.
    undo: gtk::Button,
    shown: Rc<RefCell<Shown>>,
    job: gtk::Box,
    job_label: gtk::Label,
    job_progress: gtk::ProgressBar,
    job_cancel: gtk::Button,
    on_cancel: Action,
    /// Whether a job holds the pane's progress.
    running: Rc<Cell<bool>>,
    report_action: gtk::Button,
    on_report_action: Action,
}

/// The note shown.
#[derive(Default)]
struct Shown {
    /// What its Undo button does, if it has one.
    on_undo: Option<Box<dyn Fn()>>,
    /// Hides it once its time is up.
    hide: Option<glib::SourceId>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self::new(0)
    }
}

/// A button that runs what `action` holds when clicked, then `after`.
fn run_on_click(button: &gtk::Button, action: &Action, after: impl Fn() + 'static) {
    let action = Rc::clone(action);
    button.connect_clicked(move |_| {
        if let Some(action) = action.borrow().as_ref() {
            action();
        }
        after();
    });
}

impl Notifications {
    /// Notifications for a window whose header is `top_inset` high.
    pub fn new(top_inset: i32) -> Self {
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.set_max_width_chars(60);
        let undo = gtk::Button::with_label("Undo");
        undo.set_valign(gtk::Align::Center);
        undo.set_visible(false);
        let note = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        note.set_halign(gtk::Align::Center);
        note.append(&label);
        note.append(&undo);
        note.set_visible(false);

        let job_label = gtk::Label::new(None);
        job_label.add_css_class("numeric");
        let job_progress = gtk::ProgressBar::new();
        job_progress.set_valign(gtk::Align::Center);
        job_progress.set_size_request(200, -1);
        job_progress.update_property(&[gtk::accessible::Property::Label("Progress")]);
        let job_cancel = gtk::Button::with_label("Cancel");
        job_cancel.set_valign(gtk::Align::Center);
        let job = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        job.set_halign(gtk::Align::Center);
        job.append(&job_label);
        job.append(&job_progress);
        job.append(&job_cancel);
        job.set_visible(false);

        let report = Rc::new(ReportCard::new(top_inset));
        let report_action = gtk::Button::new();
        report_action.add_css_class("flat");
        report_action.set_halign(gtk::Align::Center);
        report_action.set_margin_top(10);
        report.widget.append(&report_action);

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 12);
        widget.add_css_class("notification");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.append(&note);
        widget.append(&job);
        widget.set_visible(false);
        // Read out by screen readers as it appears.
        widget.set_accessible_role(gtk::AccessibleRole::Status);
        // The pane shows while any of its rows does.
        let rows = [note.clone(), job.clone()];
        for row in &rows {
            let (pane, rows) = (widget.downgrade(), rows.clone().map(|row| row.downgrade()));
            row.connect_visible_notify(move |_| {
                if let Some(pane) = pane.upgrade() {
                    pane.set_visible(
                        rows.iter()
                            .any(|row| row.upgrade().is_some_and(|row| row.get_visible())),
                    );
                }
            });
        }

        let shown: Rc<RefCell<Shown>> = Rc::default();
        // Weakly: the note owns its button.
        let (weak_note, state) = (note.downgrade(), Rc::clone(&shown));
        undo.connect_clicked(move |_| {
            let on_undo = state.borrow_mut().on_undo.take();
            if let Some(note) = weak_note.upgrade() {
                hide(&note, &state);
            }
            if let Some(on_undo) = on_undo {
                on_undo();
            }
        });
        let on_cancel: Action = Rc::default();
        let (button, text) = (job_cancel.downgrade(), job_label.downgrade());
        run_on_click(&job_cancel, &on_cancel, move || {
            if let (Some(button), Some(text)) = (button.upgrade(), text.upgrade()) {
                button.set_sensitive(false);
                text.set_label("Stopping…");
            }
        });
        let on_report_action: Action = Rc::default();
        let card = report.widget.downgrade();
        run_on_click(&report_action, &on_report_action, move || {
            if let Some(card) = card.upgrade() {
                card.set_visible(false);
            }
        });
        Self {
            widget,
            note,
            label,
            undo,
            shown,
            job,
            job_label,
            job_progress,
            job_cancel,
            on_cancel,
            running: Rc::default(),
            report,
            report_action,
            on_report_action,
        }
    }

    /// Tells the user `message`, in place of any note shown.
    pub fn show(&self, message: &str) {
        self.show_note(message, None);
    }

    /// Tells the user `message`, about an action that `undo` undoes, with
    /// an "Undo" button that calls it.
    pub fn show_undoable(&self, message: &str, undo: impl Fn() + 'static) {
        self.show_note(message, Some(Box::new(undo)));
    }

    /// Hides the note shown if it offers to undo: another action took its
    /// place as the one Undo would undo.
    pub fn withdraw_undo(&self) {
        if self.shown.borrow().on_undo.is_some() {
            hide(&self.note, &self.shown);
        }
    }

    /// Shows a job's progress, saying `text`, with a Cancel button that
    /// calls `cancel`, then says it stops; in place of the last job's
    /// report. `None` while another job runs.
    pub fn start_job(&self, text: &str, cancel: impl Fn() + 'static) -> Option<Job> {
        if self.running.replace(true) {
            return None;
        }
        glister_profiler::profile!("notification: job shown");
        self.report.widget.set_visible(false);
        self.on_cancel.replace(Some(Box::new(cancel)));
        self.job_cancel.set_sensitive(true);
        self.job_label.set_label(text);
        self.job_progress.set_fraction(0.0);
        self.job.set_visible(true);
        Some(Job {
            notifications: self.clone(),
        })
    }

    fn show_note(&self, message: &str, on_undo: Option<Box<dyn Fn()>>) {
        glister_profiler::profile!("notification shown");
        self.label.set_label(message);
        self.undo.set_visible(on_undo.is_some());
        self.note.set_visible(true);
        let (note, state) = (self.note.clone(), Rc::clone(&self.shown));
        let timeout = glib::timeout_add_local_once(SHOWN_FOR, move || {
            // It ran: there is nothing left to remove.
            state.borrow_mut().hide = None;
            hide(&note, &state);
        });
        let previous = self.shown.replace(Shown {
            on_undo,
            hide: Some(timeout),
        });
        if let Some(previous) = previous.hide {
            previous.remove();
        }
    }
}

/// A job shown in the notifications, from [`Notifications::start_job`]:
/// its progress goes away with it.
pub struct Job {
    notifications: Notifications,
}

impl Job {
    /// Shows `fraction` of it done, saying `text` unless it stops.
    pub fn progress(&self, fraction: f64, text: &str) {
        let notifications = &self.notifications;
        notifications
            .job_progress
            .set_fraction(fraction.clamp(0.0, 1.0));
        if notifications.job_cancel.is_sensitive() {
            notifications.job_label.set_label(text);
        }
    }

    /// Ends it with what it did, `report`, and a button labelled
    /// `action.0` that calls `action.1`, until a click puts it away.
    pub fn report(self, report: &Report, action: Option<ReportAction>) {
        let notifications = &self.notifications;
        notifications.report_action.set_visible(action.is_some());
        if let Some((label, _)) = &action {
            notifications.report_action.set_label(label);
        }
        notifications
            .on_report_action
            .replace(action.map(|(_, call)| call));
        notifications.report.show(report);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let notifications = &self.notifications;
        notifications.job.set_visible(false);
        notifications.on_cancel.replace(None);
        notifications.running.set(false);
    }
}

/// Hides `note`, whose state is `shown`, now.
fn hide(note: &gtk::Box, shown: &RefCell<Shown>) {
    let Shown { hide, .. } = shown.take();
    if let Some(pending) = hide {
        pending.remove();
    }
    note.set_visible(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk::test]
    fn a_job_shows_its_progress_then_its_report_and_one_runs_at_a_time() {
        let notifications = Notifications::new(0);
        let pane = &notifications.widget;
        let cancelled = Rc::new(Cell::new(false));
        let cancel = Rc::clone(&cancelled);
        let job = notifications
            .start_job("Exporting…", move || cancel.set(true))
            .expect("the job");
        assert!(pane.is_visible() && notifications.job.get_visible());
        assert!(notifications.start_job("Another", || {}).is_none());
        job.progress(0.5, "Exporting 1 of 2");
        assert_eq!(notifications.job_label.label(), "Exporting 1 of 2");

        // Cancel says it stops; the progress no longer says otherwise.
        notifications.job_cancel.emit_clicked();
        assert!(cancelled.get());
        job.progress(1.0, "Exporting 2 of 2");
        assert_eq!(notifications.job_label.label(), "Stopping…");

        // Its report, with its button, in place of the progress; a note
        // shows with it.
        let shown = Rc::new(Cell::new(false));
        let show = Rc::clone(&shown);
        let report = Report {
            done: 1,
            caption: "photo exported",
            ..Report::default()
        };
        job.report(
            &report,
            Some(("Show in Files", Box::new(move || show.set(true)))),
        );
        assert!(!notifications.job.get_visible());
        assert!(notifications.report.widget.get_visible());
        notifications.show("Rotated 1 photo.");
        assert!(notifications.note.get_visible() && notifications.report.widget.get_visible());
        hide(&notifications.note, &notifications.shown);
        notifications.report_action.emit_clicked();
        assert!(shown.get());
        assert!(!pane.is_visible() && !notifications.report.widget.get_visible());

        // The next job may start.
        assert!(notifications.start_job("Exporting…", || {}).is_some());
    }
}
