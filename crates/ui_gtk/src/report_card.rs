// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What a job did, its numbers first: how many it did in large, with a
//! tick when it did any, its other numbers below, then a line on the job
//! and what went wrong. A folder import shows it in a card over its files
//! (`folder_import_page.rs`); an export, in the notifications
//! (`notifications.rs`). A click puts it away.

use gtk::prelude::*;

use crate::sidebar::thousands;

/// What a [`ReportCard`] says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// How many the job did: the large number.
    pub done: u32,
    /// What that number counts: "photos exported".
    pub caption: &'static str,
    /// Its other numbers, with what they count; those not zero.
    pub stats: Vec<(u32, &'static str)>,
    /// A line on the job: "Copied in 12.3 s."
    pub summary: String,
    /// What else it did, or did not, one fact a line.
    pub notes: String,
}

pub struct ReportCard {
    pub widget: gtk::Box,
    tick: gtk::Image,
    number: gtk::Label,
    caption: gtk::Label,
    stats: gtk::Box,
    summary: gtk::Label,
    notes: gtk::Label,
}

fn paragraph(margin_top: i32) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class("import-report-note");
    label.set_justify(gtk::Justification::Center);
    label.set_wrap(true);
    label.set_max_width_chars(48);
    label.set_margin_top(margin_top);
    label
}

impl Default for ReportCard {
    fn default() -> Self {
        Self::new()
    }
}

impl ReportCard {
    /// A card, hidden until [`ReportCard::show`].
    pub fn new() -> Self {
        let tick = gtk::Image::from_icon_name("object-select-symbolic");
        tick.add_css_class("import-report-tick");
        tick.set_halign(gtk::Align::Center);
        let number = gtk::Label::new(None);
        number.add_css_class("import-report-number");
        let caption = gtk::Label::new(None);
        caption.add_css_class("import-report-caption");
        let stats = gtk::Box::new(gtk::Orientation::Horizontal, 36);
        stats.set_halign(gtk::Align::Center);
        stats.set_margin_top(12);
        stats.set_homogeneous(true);
        let summary = paragraph(12);
        let notes = paragraph(8);
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 2);
        widget.append(&tick);
        widget.append(&number);
        widget.append(&caption);
        widget.append(&stats);
        widget.append(&summary);
        widget.append(&notes);
        widget.set_visible(false);
        // A click puts it away, for what is under it.
        widget.set_cursor_from_name(Some("pointer"));
        let away = gtk::GestureClick::new();
        let card = widget.downgrade();
        away.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(card) = card.upgrade() {
                card.set_visible(false);
            }
        });
        widget.add_controller(away);
        Self {
            widget,
            tick,
            number,
            caption,
            stats,
            summary,
            notes,
        }
    }

    /// Shows `report`.
    pub fn show(&self, report: &Report) {
        self.tick.set_visible(report.done > 0);
        self.number.set_label(&thousands(report.done as usize));
        self.caption.set_label(report.caption);
        while let Some(stat) = self.stats.first_child() {
            self.stats.remove(&stat);
        }
        for (count, what) in &report.stats {
            let number = gtk::Label::new(Some(&thousands(*count as usize)));
            number.add_css_class("import-report-stat-number");
            let caption = gtk::Label::new(Some(what));
            caption.add_css_class("import-report-stat-caption");
            let stat = gtk::Box::new(gtk::Orientation::Vertical, 0);
            stat.append(&number);
            stat.append(&caption);
            self.stats.append(&stat);
        }
        self.stats.set_visible(!report.stats.is_empty());
        self.summary.set_label(&report.summary);
        self.summary.set_visible(!report.summary.is_empty());
        self.notes.set_label(&report.notes);
        self.notes.set_visible(!report.notes.is_empty());
        self.widget.set_visible(true);
    }
}
