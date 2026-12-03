// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The one place the interface tells the user what happened: a frosted
//! note at the bottom of the window, which goes away by itself. Every
//! status and error message goes through [`Notifications::show`].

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
    hide: Rc<RefCell<Option<glib::SourceId>>>,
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
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        widget.add_css_class("notification");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.append(&label);
        widget.set_visible(false);
        // Read out by screen readers as it appears.
        widget.set_accessible_role(gtk::AccessibleRole::Status);
        Self {
            widget,
            label,
            hide: Rc::default(),
        }
    }

    /// Tells the user `message`, in place of any note shown.
    pub fn show(&self, message: &str) {
        glister_profiler::profile!("notification shown");
        self.label.set_label(message);
        self.widget.set_visible(true);
        if let Some(previous) = self.hide.take() {
            previous.remove();
        }
        let widget = self.widget.clone();
        let hide = Rc::clone(&self.hide);
        self.hide
            .replace(Some(glib::timeout_add_local_once(SHOWN_FOR, move || {
                hide.take();
                widget.set_visible(false);
            })));
    }
}
