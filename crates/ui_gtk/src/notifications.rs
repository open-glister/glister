// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The one place the interface tells the user what happened: a frosted
//! note at the bottom of the window, which goes away by itself. Every
//! status and error message goes through [`Notifications::show`]. A note
//! about an action that can be undone offers an "Undo" button, as GNOME's
//! toasts do ([`Notifications::show_undoable`]).

use std::{cell::RefCell, rc::Rc, time::Duration};

use gtk::{glib, prelude::*};

/// How long a note stays.
const SHOWN_FOR: Duration = Duration::from_secs(4);

/// The note's corner radius, as its CSS draws it.
pub const NOTE_RADIUS: f32 = 12.0;

#[derive(Clone)]
pub struct Notifications {
    /// The frosted pane, for the window's glass frame.
    pub widget: gtk::Box,
    label: gtk::Label,
    /// Shown with a note about an action that can be undone.
    undo: gtk::Button,
    shown: Rc<RefCell<Shown>>,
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
        Self::new()
    }
}

impl Notifications {
    pub fn new() -> Self {
        let label = gtk::Label::new(None);
        label.set_wrap(true);
        label.set_max_width_chars(60);
        let undo = gtk::Button::with_label("Undo");
        undo.set_valign(gtk::Align::Center);
        undo.set_visible(false);
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        widget.add_css_class("notification");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.append(&label);
        widget.append(&undo);
        widget.set_visible(false);
        // Read out by screen readers as it appears.
        widget.set_accessible_role(gtk::AccessibleRole::Status);
        let shown: Rc<RefCell<Shown>> = Rc::default();
        // Weakly: the note owns its button.
        let (note, state) = (widget.downgrade(), Rc::clone(&shown));
        undo.connect_clicked(move |_| {
            let on_undo = state.borrow_mut().on_undo.take();
            if let Some(note) = note.upgrade() {
                hide(&note, &state);
            }
            if let Some(on_undo) = on_undo {
                on_undo();
            }
        });
        Self {
            widget,
            label,
            undo,
            shown,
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
            hide(&self.widget, &self.shown);
        }
    }

    fn show_note(&self, message: &str, on_undo: Option<Box<dyn Fn()>>) {
        glister_profiler::profile!("notification shown");
        self.label.set_label(message);
        self.undo.set_visible(on_undo.is_some());
        self.widget.set_visible(true);
        let (note, state) = (self.widget.clone(), Rc::clone(&self.shown));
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

/// Hides `note`, whose state is `shown`, now.
fn hide(note: &gtk::Box, shown: &RefCell<Shown>) {
    let Shown { hide, .. } = shown.take();
    if let Some(pending) = hide {
        pending.remove();
    }
    note.set_visible(false);
}
