// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings: People on or off, the scan's progress, and deleting every
//! face data.

use std::{cell::RefCell, rc::Rc};

use gtk::{glib, prelude::*};

use crate::{
    people_pages::{PeopleContext, scan_text},
    people_source::ScanStatus,
};

pub struct SettingsPage {
    pub widget: gtk::ScrolledWindow,
    switch: gtk::Switch,
    handler: RefCell<Option<glib::SignalHandlerId>>,
    status: gtk::Label,
    delete: gtk::Button,
}

impl SettingsPage {
    /// `enabled` is told when People is turned on or off, or deleted.
    pub fn new(
        context: &Rc<PeopleContext>,
        top_inset: i32,
        enabled: impl Fn(bool) + 'static,
    ) -> Rc<Self> {
        let title = gtk::Label::new(Some("Recognise people"));
        title.add_css_class("settings-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.update_property(&[gtk::accessible::Property::Label("Recognise people")]);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(&title);
        row.append(&switch);
        let explanation = gtk::Label::new(Some(
            "Glister finds and groups faces on this computer; nothing leaves it.",
        ));
        explanation.add_css_class("card-subtitle");
        explanation.set_xalign(0.0);
        explanation.set_wrap(true);
        let status = gtk::Label::new(None);
        status.add_css_class("scan-status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        let delete = gtk::Button::with_label("Delete all face data…");
        delete.add_css_class("destructive-action");
        delete.set_halign(gtk::Align::Start);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("settings-card");
        card.append(&row);
        card.append(&explanation);
        card.append(&status);
        card.append(&delete);
        let heading = gtk::Label::new(Some("People"));
        heading.add_css_class("people-heading");
        heading.set_xalign(0.0);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        content.set_halign(gtk::Align::Center);
        content.append(&heading);
        content.append(&card);
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_child(Some(&content));
        widget.add_css_class("people-view");

        let page = Rc::new(Self {
            widget,
            switch,
            handler: RefCell::default(),
            status,
            delete,
        });
        let enabled = Rc::new(enabled);
        let weak_context = Rc::downgrade(context);
        let weak_page = Rc::downgrade(&page);
        let on_switch = Rc::clone(&enabled);
        let handler = page.switch.connect_state_set(move |switch, on| {
            let (Some(context), Some(page)) = (weak_context.upgrade(), weak_page.upgrade()) else {
                return glib::Propagation::Stop;
            };
            glister_profiler::profile!("people: turned {}", if on { "on" } else { "off" });
            let stored = context.source.set_enabled(on);
            let switch = switch.clone();
            let enabled = Rc::clone(&on_switch);
            switch.set_sensitive(false);
            glib::spawn_future_local(async move {
                let result = stored.await;
                switch.set_sensitive(true);
                match result {
                    Ok(()) => {
                        page.set_enabled(on);
                        context.notifications.show(if on {
                            "People is on. Glister looks for faces on this computer."
                        } else {
                            "People is off. What it found is kept until deleted."
                        });
                        enabled(on);
                    }
                    Err(error) => {
                        page.set_enabled(!on);
                        context.notifications.show(&error);
                    }
                }
            });
            // The switch moves once the setting is stored.
            glib::Propagation::Stop
        });
        page.handler.replace(Some(handler));

        let weak_context = Rc::downgrade(context);
        let weak_page = Rc::downgrade(&page);
        page.delete.connect_clicked(move |button| {
            let (Some(context), Some(page)) = (weak_context.upgrade(), weak_page.upgrade()) else {
                return;
            };
            let dialog = gtk::AlertDialog::builder()
                .message("Delete all face data?")
                .detail(
                    "Every face, name and correction is deleted from this computer, and \
                     People is turned off. This cannot be undone.",
                )
                .buttons(["Cancel", "Delete"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let parent = button.root().and_downcast::<gtk::Window>();
            let enabled = Rc::clone(&enabled);
            glib::spawn_future_local(async move {
                if dialog.choose_future(parent.as_ref()).await != Ok(1) {
                    return;
                }
                glister_profiler::profile!("people: delete all requested");
                page.delete.set_sensitive(false);
                let result = context.source.delete_all().await;
                page.delete.set_sensitive(true);
                match result {
                    Ok(()) => {
                        page.set_enabled(false);
                        context
                            .notifications
                            .show("All face data deleted. People is off.");
                        enabled(false);
                    }
                    Err(error) => context.notifications.show(&error),
                }
            });
        });
        page
    }

    /// Shows People as on or off, without turning it on or off.
    pub fn set_enabled(&self, on: bool) {
        if let Some(handler) = self.handler.borrow().as_ref() {
            self.switch.block_signal(handler);
            self.switch.set_active(on);
            self.switch.set_state(on);
            self.switch.unblock_signal(handler);
        }
        self.status.set_visible(on);
    }

    pub fn set_status(&self, context: &PeopleContext) {
        let status = context.source.scan_status();
        let text = scan_text(&status).unwrap_or_else(|| {
            if status == ScanStatus::Off {
                "The face scan has not started yet.".to_owned()
            } else {
                "Every photo is scanned.".to_owned()
            }
        });
        self.status.set_label(&text);
    }
}
