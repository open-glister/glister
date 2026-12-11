// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The one place the interface tells the user what happens: a frosted
//! pill at the bottom of the window, shown only while it has something to
//! say, as wide as what it says: its size eases from one thing said to the
//! next.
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
//!   pill fills with the accent as far as the job is, or shows a spinner
//!   while nobody knows yet how far it is, and ends with Cancel when the
//!   job can be cancelled. Of several, it shows the one
//!   started last that can be cancelled, so that the face scan never
//!   hides an export's Cancel, else the one started last.
//!
//! A note or a result takes the pill over from a job, which comes back
//! once it is gone.
//!
//! Its button (Cancel, Undo, what a result offers) is in the accent, and
//! fills the pill's end at one distance from its top, its end and its
//! bottom, with corners that follow the pill's. Close, beside it or alone,
//! is plain. The tick is a circle beside the first line, as far from the
//! pill's start as from its top.
//!
//! The pill has two faces in a stack that eases its size: each thing it
//! says is put on the face behind, which then comes to the front. A job's
//! progress alone changes the face in front as it is. Nothing runs between
//! two changes: the stack only ticks during its transition.
//!
//! The text asks for its own width, up to [`MAX_WIDTH_CHARS`] where it
//! wraps, and for nothing less ([`Text`]). Left to itself, a wrapping
//! label trades width for height: it would take any width from one word's
//! up, depending on the height it is offered, in its face as in the
//! window. And the stack, easing from a narrower face, would measure it
//! for a width it cannot have, which GTK warns about.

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

/// How long the pill takes to pass from one thing it says to the next.
const TRANSITION: Duration = Duration::from_millis(200);

/// How wide the pill's text gets before it wraps, in characters.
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
    /// How far it is; `None` until it is known.
    fraction: Option<f64>,
    /// What Cancel calls; `None` for a job that cannot be cancelled.
    cancel: Option<Rc<dyn Fn()>>,
    /// Cancel was clicked: it says it stops until it ends.
    stopping: bool,
}

mod text_imp {
    use gtk::{glib, prelude::*, subclass::prelude::*};

    #[derive(Default)]
    pub struct Text;

    #[glib::object_subclass]
    impl ObjectSubclass for Text {
        const NAME: &'static str = "GlisterNotificationText";
        type Type = super::Text;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Text {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Text {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            let (_, width, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            if orientation == gtk::Orientation::Horizontal {
                (width, width, -1, -1)
            } else {
                let (minimum, natural, _, _) = child.measure(gtk::Orientation::Vertical, width);
                (minimum, natural, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    /// Holds a wrapping label at the size of its text: it asks for the
    /// label's natural width, the height the label has at that width, and
    /// nothing less, whatever size it is asked about.
    pub struct Text(ObjectSubclass<text_imp::Text>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Text {
    fn new(label: &gtk::Label) -> Self {
        let text: Self = glib::Object::new();
        label.set_parent(&text);
        text
    }
}

/// What a face of the pill says.
struct Said<'a> {
    text: &'a str,
    /// After a tick: what a job did.
    tick: bool,
    /// After a spinner: a job not yet known how far it is.
    working: bool,
    /// Its button's label, if it has one.
    action: Option<&'a str>,
    /// Whether that button can be clicked: not while a job stops.
    sensitive: bool,
    /// Whether Close shows: it stays until closed.
    close: bool,
}

/// One of the pill's two faces.
struct Slot {
    widget: gtk::Box,
    tick: gtk::Image,
    spinner: gtk::Spinner,
    label: gtk::Label,
    /// "Cancel", "Undo", or what a result offers.
    action: gtk::Button,
    close: gtk::Button,
}

impl Slot {
    fn new() -> Self {
        let tick = gtk::Image::from_icon_name("object-select-symbolic");
        tick.add_css_class("notification-tick");
        // In the pill's corner, beside the first line.
        tick.set_valign(gtk::Align::Start);
        // In the tick's place.
        let spinner = gtk::Spinner::new();
        spinner.add_css_class("notification-spinner");
        spinner.set_valign(gtk::Align::Start);
        spinner.set_visible(false);
        let label = gtk::Label::new(None);
        // A job's numbers keep their width as they count.
        label.add_css_class("numeric");
        // Its margins, which a button's label does not take.
        label.add_css_class("notification-text");
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_max_width_chars(MAX_WIDTH_CHARS);
        let action = gtk::Button::new();
        action.add_css_class("suggested-action");
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.set_tooltip_text(Some("Close"));
        // At the pill's end, whatever width the stack gives the face
        // while it eases to another.
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        buttons.set_hexpand(true);
        buttons.set_halign(gtk::Align::End);
        buttons.append(&action);
        buttons.append(&close);
        // Its CSS spaces what it holds.
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("notification-face");
        widget.append(&tick);
        widget.append(&spinner);
        widget.append(&Text::new(&label));
        widget.append(&buttons);
        Self {
            widget,
            tick,
            spinner,
            label,
            action,
            close,
        }
    }

    fn show(&self, said: &Said) {
        if self.label.label() != said.text {
            self.label.set_label(said.text);
        }
        self.tick.set_visible(said.tick);
        // It turns only while it shows.
        self.spinner.set_visible(said.working);
        self.spinner.set_spinning(said.working);
        self.action.set_visible(said.action.is_some());
        if let Some(label) = said.action {
            self.action.set_label(label);
        }
        self.action.set_sensitive(said.sensitive);
        self.close.set_visible(said.close);
    }
}

/// Whose words the face in front shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Speaker {
    Note,
    /// The job of this id.
    Job(u32),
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
    /// Its two faces: the one in front, and the one the next thing said
    /// is put on.
    pages: gtk::Stack,
    slots: [Slot; 2],
    front: Cell<usize>,
    /// Whose words the face in front shows, while the pill shows.
    speaker: Cell<Option<Speaker>>,
    /// The note shown, if any.
    shown: RefCell<Option<Shown>>,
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
        let slots = [Slot::new(), Slot::new()];
        let pages = gtk::Stack::new();
        pages.set_transition_type(gtk::StackTransitionType::Crossfade);
        pages.set_transition_duration(TRANSITION.as_millis() as u32);
        // As large as the face in front, easing from the size of the one
        // it replaces.
        pages.set_hhomogeneous(false);
        pages.set_vhomogeneous(false);
        pages.set_interpolate_size(true);
        for slot in &slots {
            pages.add_child(&slot.widget);
        }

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
            slots,
            front: Cell::new(0),
            speaker: Cell::default(),
            shown: RefCell::default(),
            jobs: RefCell::default(),
            started: Cell::default(),
        });
        for (index, slot) in pill.slots.iter().enumerate() {
            // Weakly: the pill owns its buttons. The face behind fades
            // away for a moment still: its buttons do nothing.
            let weak = Rc::downgrade(&pill);
            slot.action.connect_clicked(move |_| {
                if let Some(pill) = weak.upgrade()
                    && pill.front.get() == index
                {
                    pill.act();
                }
            });
            let weak = Rc::downgrade(&pill);
            slot.close.connect_clicked(move |_| {
                if let Some(pill) = weak.upgrade()
                    && pill.front.get() == index
                {
                    pill.hide_note();
                }
            });
        }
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
            fraction: None,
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
        pill.turn_to(&Said {
            text: note.message,
            tick: note.tick,
            working: false,
            action: note.action.as_ref().map(|(label, _)| *label),
            sensitive: true,
            close: note.shown_for.is_none(),
        });
        pill.speaker.set(Some(Speaker::Note));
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

    /// The face in front.
    fn front(&self) -> &Slot {
        &self.slots[self.front.get()]
    }

    /// Puts `said` on the face behind and brings it to the front: the
    /// stack eases to its size while the pill shows, and takes it at once
    /// while it is hidden.
    fn turn_to(&self, said: &Said) {
        let back = 1 - self.front.get();
        self.slots[back].show(said);
        self.front.set(back);
        self.pages.set_visible_child(&self.slots[back].widget);
    }

    /// What the button of the face in front does: the note's action, else
    /// it cancels the job shown.
    fn act(&self) {
        if self.shown.borrow().is_some() {
            let action = self.hide_note().and_then(|shown| shown.action);
            if let Some(action) = action {
                action();
            }
            return;
        }
        let cancel = {
            let mut jobs = self.jobs.borrow_mut();
            shown_job(&jobs).and_then(|shown| {
                jobs[shown].stopping = true;
                jobs[shown].cancel.clone()
            })
        };
        self.show_current();
        if let Some(cancel) = cancel {
            cancel();
        }
    }

    /// Shows what the pill says now: the note, else a job, else nothing.
    fn show_current(&self) {
        let noted = self.shown.borrow().is_some();
        let jobs = self.jobs.borrow();
        let job = shown_job(&jobs).map(|shown| &jobs[shown]);
        let fraction = job.and_then(|job| job.fraction);
        if let Some(fraction) = fraction {
            self.fraction.set(fraction);
            self.fill
                .update_property(&[gtk::accessible::Property::ValueNow(fraction)]);
            self.fill.queue_draw();
        }
        // The note is on its face already ([`Self::show_note`]).
        if let (false, Some(job)) = (noted, job) {
            let said = Said {
                text: if job.stopping {
                    "Stopping…"
                } else {
                    &job.text
                },
                tick: false,
                working: job.fraction.is_none(),
                action: job.cancel.is_some().then_some("Cancel"),
                sensitive: !job.stopping,
                close: false,
            };
            // Its progress changes the face as it is; another job, or one
            // back after a note, comes on the other.
            if self.speaker.get() == Some(Speaker::Job(job.id)) {
                self.front().show(&said);
            } else {
                self.turn_to(&said);
                self.speaker.set(Some(Speaker::Job(job.id)));
            }
        }
        self.fill.set_visible(fraction.is_some() && !noted);
        let shows = noted || job.is_some();
        if !shows {
            self.speaker.set(None);
        }
        self.widget.set_visible(shows);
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
    /// Shows `fraction` of it done, saying `text`. Until then, a spinner
    /// says it works.
    pub fn progress(&self, fraction: f64, text: &str) {
        let Some(pill) = self.pill.upgrade() else {
            return;
        };
        if let Some(job) = (pill.jobs.borrow_mut().iter_mut()).find(|job| job.id == self.id) {
            job.fraction = Some(fraction.clamp(0.0, 1.0));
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// How many warnings GLib logged so far, counted from the first call
    /// on: they are still printed.
    fn warnings() -> usize {
        static WARNINGS: AtomicUsize = AtomicUsize::new(0);
        static COUNTED: std::sync::Once = std::sync::Once::new();
        COUNTED.call_once(|| {
            glib::log_set_writer_func(|level, fields| {
                if matches!(level, glib::LogLevel::Warning | glib::LogLevel::Critical) {
                    WARNINGS.fetch_add(1, Ordering::Relaxed);
                }
                glib::log_writer_default(level, fields)
            });
        });
        WARNINGS.load(Ordering::Relaxed)
    }

    /// Runs the main loop until `done` holds, or panics after five seconds.
    fn run_until(what: &str, done: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "waiting for {what}");
            context.iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[gtk::test]
    fn the_pill_eases_to_what_it_says_and_shows_it_whole_without_a_warning() {
        // As the application styles it, whichever test ran before.
        crate::style::install();
        let before = warnings();
        let notifications = Notifications::new();
        let (widget, pill) = (&notifications.widget, &notifications.pill);
        // As the window holds it: over its content, at its natural size.
        let frame = gtk::Overlay::new();
        frame.add_overlay(widget);
        let window = gtk::Window::new();
        window.set_default_size(900, 600);
        window.set_child(Some(&frame));
        window.present();

        // The first thing said shows at once: there is no size to ease from.
        notifications.show("Saved.");
        assert!(!pill.pages.is_transition_running());
        run_until("the note", || widget.width() > 0);
        let (short_width, short_height) = (widget.width(), widget.height());
        // Its text shows whole, wrapped no narrower than it asks to be.
        let whole = |slot: &Slot| {
            let (_, natural, _, _) = slot.label.measure(gtk::Orientation::Horizontal, -1);
            let (text_width, text_height) = slot.label.layout().pixel_size();
            // Its margins are its parent's to hold.
            let held = slot.label.parent().expect("its holder").width();
            held >= natural
                && slot.label.width() >= text_width
                && slot.label.height() >= text_height
        };
        assert!(whole(pill.front()));
        assert_eq!(pill.front().label.layout().line_count(), 1);

        // A long result with its notes, a button and Close: the pill eases
        // to it, and shows every line.
        let report = Report {
            done: 1214,
            caption: "photos and videos imported".to_owned(),
            stats: vec![(3, "already in the library"), (2, "repeated in the folder")],
            summary: "Copied in 12.3 s.".into(),
            notes: "1 could not be read: Input/output error (os error 5).\n\
                    1 file Glister does not import, left out.\n\
                    Cancelled: the other files were not copied."
                .into(),
        };
        notifications.show_result(&report, Some(("Show Imported", Box::new(|| {}))));
        assert!(pill.pages.is_transition_running());
        run_until("the result", || !pill.pages.is_transition_running());
        run_until("its size", || widget.width() > short_width);
        let face = pill.front();
        assert!(whole(face), "the result shows whole");
        assert!(face.label.layout().line_count() >= 5);
        assert!(widget.height() > short_height);
        // The buttons stand at the pill's end, as far from its top and
        // bottom as from its end.
        let close = face.close.compute_bounds(widget).expect("Close");
        let action = face.action.compute_bounds(widget).expect("the action");
        let (width, height) = (widget.width() as f32, widget.height() as f32);
        let inset = width - (close.x() + close.width());
        assert!(inset > 0.0);
        assert!(action.x() + action.width() <= close.x());
        for button in [&action, &close] {
            assert_eq!(button.y(), inset);
            assert_eq!(height - (button.y() + button.height()), inset);
        }

        // A job comes on the other face, and its progress changes it there.
        pill.hide_note();
        assert!(!widget.is_visible());
        let job = notifications.start_job("Copying…", Some(Box::new(|| {})));
        assert!(
            !pill.pages.is_transition_running(),
            "hidden, it had no size"
        );
        run_until("the job", || widget.width() > 0);
        job.progress(0.5, "Copying 607 of 1,214 (2.1 GB of 4.3 GB)");
        assert!(!pill.pages.is_transition_running());
        run_until("its progress", || whole(pill.front()));
        assert_eq!(pill.front().label.layout().line_count(), 1);

        // Back to a short note: it eases again, to the size it had.
        notifications.show("Saved.");
        assert!(pill.pages.is_transition_running());
        run_until("the note again", || !pill.pages.is_transition_running());
        run_until("its size", || widget.width() == short_width);
        assert_eq!(widget.height(), short_height);
        assert!(whole(pill.front()));

        assert_eq!(warnings(), before, "GTK warned while the pill changed");
        window.close();
    }

    /// The pill over a window's content, shown, with its window.
    fn shown_pill() -> (Notifications, gtk::Window) {
        // As the application styles it, whichever test ran before.
        crate::style::install();
        let notifications = Notifications::new();
        let frame = gtk::Overlay::new();
        frame.add_overlay(&notifications.widget);
        let window = gtk::Window::new();
        window.set_default_size(900, 600);
        window.set_child(Some(&frame));
        window.present();
        (notifications, window)
    }

    #[gtk::test]
    fn the_tick_follows_the_pills_end_and_a_button_centres_its_label() {
        let (notifications, window) = shown_pill();
        let (widget, pill) = (&notifications.widget, &notifications.pill);
        let report = Report {
            done: 2,
            caption: "photos imported".to_owned(),
            ..Report::default()
        };
        notifications.show_result(&report, Some(("Show Imported", Box::new(|| {}))));
        run_until("the result", || widget.width() > 0);
        let face = pill.front();
        assert_eq!(face.label.layout().line_count(), 1);
        let within = |inner: &gtk::Widget, outer: &gtk::Widget| {
            let bounds = inner.compute_bounds(outer).expect("its place");
            let (width, height) = (outer.width() as f32, outer.height() as f32);
            // Its distance from the start, the top, the end and the bottom.
            (
                bounds.x(),
                bounds.y(),
                width - (bounds.x() + bounds.width()),
                height - (bounds.y() + bounds.height()),
            )
        };
        // The tick's circle is as far from the pill's start as from its
        // top and bottom: a pixel apart at most, when the line's height is
        // odd.
        let (start, top, _, bottom) = within(face.tick.upcast_ref(), widget.upcast_ref());
        assert!(start > 0.0);
        assert!((start - top).abs() <= 1.0, "{start} {top}");
        assert!((start - bottom).abs() <= 1.0, "{start} {bottom}");
        // The text starts 12px after it.
        let text = face.label.compute_bounds(widget).expect("the text");
        let tick = face.tick.compute_bounds(widget).expect("the tick");
        assert_eq!(text.x() - (tick.x() + tick.width()), 12.0);
        // The button's label fills it between its paddings: as much of
        // the button before it as after.
        let label = face.action.child().expect("the button's label");
        let (before, _, after, _) = within(&label, face.action.upcast_ref());
        assert_eq!((before, after), (0.0, 0.0));

        // Without a tick, the text keeps 18px from the pill's start and,
        // without a button, from its end.
        pill.hide_note();
        notifications.show("Saved.");
        run_until("the note", || widget.width() > 0);
        let face = pill.front();
        let (start, _, end, _) = within(face.label.upcast_ref(), widget.upcast_ref());
        assert_eq!((start, end), (18.0, 18.0));
        window.close();
    }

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
        // Until it says how far it is, a spinner says it works.
        let scan = notifications.start_job("Looking for faces", None);
        assert!(widget.is_visible() && !pill.fill.is_visible());
        assert!(pill.front().spinner.is_visible() && pill.front().spinner.is_spinning());
        assert!(!pill.front().action.is_visible());
        let cancelled = Rc::new(Cell::new(false));
        let cancel = Rc::clone(&cancelled);
        let export =
            notifications.start_job("Exporting…", Some(Box::new(move || cancel.set(true))));
        export.progress(0.5, "Exporting 1 of 2");
        scan.progress(0.25, "Looking for faces: 1 of 4");
        assert_eq!(pill.front().label.label(), "Exporting 1 of 2");
        assert_eq!(pill.fraction.get(), 0.5);
        assert!(pill.fill.is_visible() && !pill.front().spinner.is_visible());
        assert!(pill.front().action.is_visible());
        assert_eq!(pill.front().action.label().as_deref(), Some("Cancel"));
        assert!(pill.front().action.has_css_class("suggested-action"));

        // Its progress changes the face in front; anything else comes on
        // the other face.
        let job_face = pill.front.get();
        export.progress(0.6, "Exporting 1 of 2");
        assert_eq!(pill.front.get(), job_face);

        // A note takes the pill over, without the fill, then gives it back.
        notifications.show("Rotated 1 photo.");
        assert_ne!(pill.front.get(), job_face);
        assert_eq!(
            pill.pages.visible_child().as_ref(),
            Some(pill.front().widget.upcast_ref())
        );
        assert_eq!(pill.front().label.label(), "Rotated 1 photo.");
        assert!(!pill.fill.is_visible() && !pill.front().tick.is_visible());
        assert!(!pill.front().action.is_visible());
        // The face behind fades away: its Cancel no longer cancels.
        pill.slots[job_face].action.emit_clicked();
        assert!(!cancelled.get() && notifications.widget.is_visible());
        pill.hide_note();
        assert_eq!(pill.front().label.label(), "Exporting 1 of 2");
        assert!(pill.fill.is_visible());

        // Cancel says it stops; the progress no longer says otherwise.
        pill.front().action.emit_clicked();
        assert!(cancelled.get());
        export.progress(1.0, "Exporting 2 of 2");
        assert_eq!(pill.front().label.label(), "Stopping…");
        assert!(!pill.front().action.is_sensitive());

        // A job that cannot be cancelled, started later, does not hide it.
        let import = notifications.start_job("Importing…", None);
        assert_eq!(pill.front().label.label(), "Stopping…");
        drop(import);

        // Once it ends, the job under it shows again.
        drop(export);
        assert_eq!(pill.front().label.label(), "Looking for faces: 1 of 4");
        assert!(!pill.front().action.is_visible());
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
        let face = pill.front();
        assert!(face.tick.is_visible() && face.action.is_visible());
        assert!(face.action.is_sensitive());
        assert!(!face.close.is_visible(), "it goes away by itself");
        assert_eq!(face.label.label(), "1 photo exported.");
        face.action.emit_clicked();
        assert!(shown.get() && !notifications.widget.is_visible());

        // Nothing done, and why: no tick, and it stays until closed.
        let failed = Report {
            caption: "photos exported".to_owned(),
            notes: "The folder cannot be written.".into(),
            ..Report::default()
        };
        notifications.show_result(&failed, None);
        assert!(!pill.front().tick.is_visible() && !pill.front().action.is_visible());
        // Close is the plain button; the accent is the action's.
        assert!(pill.front().close.has_css_class("flat"));
        assert!(!pill.front().close.has_css_class("suggested-action"));
        assert!(
            pill.shown
                .borrow()
                .as_ref()
                .is_some_and(|shown| shown.hide.is_none())
        );
        pill.front().close.emit_clicked();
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
