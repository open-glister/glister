// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Change date and time…", for one item or a selection: one small dialog.
//!
//! The first item, in timeline order, is the reference the fields show.
//! There are three ways to change the items:
//!
//! - Year: each item keeps its month, day and time and takes the year
//!   typed. It is the quick path for old prints whose year alone is
//!   known: the year is focused and selected, so typing it then Enter
//!   does it. 29 February becomes the 28th in a common year, and the
//!   dialog says so.
//! - Shift: the reference takes the date and time chosen, and every other
//!   item moves by as much, so the set keeps its order and spacing.
//! - Set: every item takes the date and time chosen.
//!
//! Dates stay full dates and times. A line under the fields shows what the
//! reference becomes. While a field is empty or out of its range, Change
//! and Enter do nothing. The dialog opens in the way last used.

use std::{cell::Cell, rc::Rc};

use gtk::{glib, prelude::*};

use crate::{
    format,
    source::{CivilDateTime, DateChange, ItemId, LocalDateTime, MediaKind, TimelineItem},
};

/// How the dialog changes the items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Year,
    Shift,
    Set,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Year, Mode::Shift, Mode::Set];

    fn label(self) -> &'static str {
        match self {
            Mode::Year => "Year",
            Mode::Shift => "Shift",
            Mode::Set => "Set",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Mode::Year => "Each keeps its day and time; only the year changes.",
            Mode::Shift => {
                "The first takes this date and time, and the others move by as much, \
                 keeping their order and spacing."
            }
            Mode::Set => "Each takes this date and time.",
        }
    }
}

pub fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `time` in `year`: the same month, day and time, but 29 February
/// becomes the 28th in a common year.
pub fn with_year(time: LocalDateTime, year: i32) -> LocalDateTime {
    let civil = time.civil();
    LocalDateTime::from_civil(CivilDateTime {
        year,
        day: civil.day.min(days_in_month(year, civil.month)),
        ..civil
    })
}

/// Where `change` takes an item at `time`, as the library does, the
/// shift's reference being at `reference`.
pub fn moved(change: DateChange, reference: LocalDateTime, time: LocalDateTime) -> LocalDateTime {
    match change {
        DateChange::Set(chosen) => chosen,
        DateChange::Shift { to, .. } => LocalDateTime(time.0 + to.0 - reference.0),
        DateChange::Year(year) => with_year(time, year),
    }
}

/// The change `mode` makes with `chosen` in the fields, `reference` being
/// the first item.
pub fn change_for(mode: Mode, reference: ItemId, chosen: CivilDateTime) -> DateChange {
    let time = LocalDateTime::from_civil(chosen);
    match mode {
        Mode::Year => DateChange::Year(chosen.year),
        Mode::Shift => DateChange::Shift {
            reference,
            to: time,
        },
        Mode::Set => DateChange::Set(time),
    }
}

/// "128 photos and 2 videos".
fn counted(items: &[TimelineItem]) -> String {
    let videos = items
        .iter()
        .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
        .count() as u32;
    format::photos_and_videos(items.len() as u32 - videos, videos)
}

/// What the first of `items` becomes: "128 photos: Mon 12 Mar 2012 →
/// Mon 12 Mar 1990", with the times of day when they differ, to the
/// second when the seconds do.
pub fn preview(items: &[TimelineItem], change: DateChange) -> String {
    let Some(reference) = items.first() else {
        return String::new();
    };
    let (from, to) = (
        reference.captured_at.civil(),
        moved(change, reference.captured_at, reference.captured_at).civil(),
    );
    let time_of_day = |date: CivilDateTime| {
        if from.second == to.second {
            format::time_of_day(date)
        } else {
            format!("{}:{:02}", format::time_of_day(date), date.second)
        }
    };
    let (from_time, to_time) = (time_of_day(from), time_of_day(to));
    let shown = |date, time: &str| {
        if from_time == to_time {
            format::short_date(date)
        } else {
            format!("{} {time}", format::short_date(date))
        }
    };
    format!(
        "{}: {} → {}",
        counted(items),
        shown(from, &from_time),
        shown(to, &to_time)
    )
}

/// The note for items on 29 February when `change` sets a common year.
pub fn leap_day_note(items: &[TimelineItem], change: DateChange) -> Option<String> {
    let DateChange::Year(year) = change else {
        return None;
    };
    let on_leap_day = items.iter().any(|item| {
        let date = item.captured_at.civil();
        (date.month, date.day) == (2, 29)
    });
    (on_leap_day && !is_leap_year(year))
        .then(|| format!("{year} is not a leap year: 29 February becomes 28 February."))
}

/// What changing the dates of `items` did, as the undo history says it.
pub fn changed_what(items: &[TimelineItem]) -> String {
    format!("changed the date of {}", counted(items))
}

/// The date and time fields.
struct Fields {
    year: gtk::SpinButton,
    month: gtk::SpinButton,
    day: gtk::SpinButton,
    hour: gtk::SpinButton,
    minute: gtk::SpinButton,
    second: gtk::SpinButton,
    /// While [`Fields::show`] writes them. Writing a field's text empties
    /// it first, both steps signalling a change: what the fields hold is
    /// read once all are written.
    showing: Cell<bool>,
}

/// A field from `min` to `max`, `digits` wide.
fn field(name: &str, min: f64, max: f64, digits: i32) -> gtk::SpinButton {
    let spin = gtk::SpinButton::with_range(min, max, 1.0);
    spin.set_orientation(gtk::Orientation::Vertical);
    spin.set_numeric(true);
    spin.set_width_chars(digits + 1);
    spin.set_tooltip_text(Some(name));
    // Leaving a field that holds no value in its range puts its last value
    // back, rather than the nearest bound (an empty year would be 1).
    spin.set_update_policy(gtk::SpinButtonUpdatePolicy::IfValid);
    if digits == 2 {
        // "08", as clocks and dates show it.
        spin.connect_output(|spin| {
            spin.set_text(&format!("{:02}", spin.value() as i32));
            glib::Propagation::Stop
        });
    }
    spin
}

/// The whole number typed in `spin`, if it is within its range. The text,
/// not the value: a spin button takes in what was typed only on Enter or
/// when it loses the focus.
fn typed(spin: &gtk::SpinButton) -> Option<i32> {
    let (min, max) = spin.range();
    let value = spin.text().trim().parse::<i32>().ok()?;
    (min..=max).contains(&f64::from(value)).then_some(value)
}

impl Fields {
    fn new() -> Self {
        Self {
            year: field("Year", 1.0, 9999.0, 4),
            month: field("Month", 1.0, 12.0, 2),
            day: field("Day", 1.0, 31.0, 2),
            hour: field("Hours", 0.0, 23.0, 2),
            minute: field("Minutes", 0.0, 59.0, 2),
            second: field("Seconds", 0.0, 59.0, 2),
            showing: Cell::new(false),
        }
    }

    fn all(&self) -> [&gtk::SpinButton; 6] {
        [
            &self.year,
            &self.month,
            &self.day,
            &self.hour,
            &self.minute,
            &self.second,
        ]
    }

    /// The date and time typed, a day the month lacks taken as its last;
    /// `None` while a field is empty or out of its range. The day field
    /// goes to 31 whatever the month, so that typing a year digit by digit
    /// (2, 20, 202, 2028) never loses a 29 February on the way.
    fn chosen(&self) -> Option<CivilDateTime> {
        let (year, month) = (typed(&self.year)?, typed(&self.month)? as u32);
        Some(CivilDateTime {
            year,
            month,
            day: (typed(&self.day)? as u32).min(days_in_month(year, month)),
            hour: typed(&self.hour)? as u32,
            minute: typed(&self.minute)? as u32,
            second: typed(&self.second)? as u32,
        })
    }

    /// Shows `date`, leaving alone a field already showing its value.
    fn show(&self, date: CivilDateTime) {
        let values = [
            date.year,
            date.month as i32,
            date.day as i32,
            date.hour as i32,
            date.minute as i32,
            date.second as i32,
        ];
        self.showing.set(true);
        for (spin, value) in self.all().into_iter().zip(values) {
            if typed(spin) != Some(value) {
                spin.set_value(f64::from(value));
            }
        }
        self.showing.set(false);
    }

    /// The date and time, as "1990 – 03 – 12   14 : 15 : 00".
    fn widget(&self) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        row.set_halign(gtk::Align::Center);
        let separator = |text: &str| {
            let label = gtk::Label::new(Some(text));
            label.add_css_class("dim-label");
            label
        };
        row.append(&self.year);
        row.append(&separator("–"));
        row.append(&self.month);
        row.append(&separator("–"));
        row.append(&self.day);
        let gap = separator("");
        gap.set_margin_start(12);
        row.append(&gap);
        row.append(&self.hour);
        row.append(&separator(":"));
        row.append(&self.minute);
        row.append(&separator(":"));
        row.append(&self.second);
        row
    }
}

/// Opens the dialog over `parent` for `items`, in timeline order. It opens
/// in `mode`, and leaves there the mode last used. `on_change` gets the
/// items' ids and the change once the user confirms it.
pub fn open(
    parent: &gtk::Window,
    items: Vec<TimelineItem>,
    mode: Rc<Cell<Mode>>,
    on_change: impl Fn(Vec<ItemId>, DateChange) + 'static,
) {
    let Some((reference_id, reference)) = items.first().map(|item| (item.id, item.captured_at))
    else {
        return;
    };
    let dialog = gtk::Window::builder()
        .title("Change Date and Time")
        .modal(true)
        .transient_for(parent)
        .destroy_with_parent(true)
        .resizable(false)
        .build();
    let cancel = gtk::Button::with_label("Cancel");
    let confirm = gtk::Button::with_label("Change");
    confirm.add_css_class("suggested-action");
    let header = gtk::HeaderBar::new();
    header.set_show_title_buttons(false);
    header.pack_start(&cancel);
    header.pack_end(&confirm);
    dialog.set_titlebar(Some(&header));
    dialog.set_default_widget(Some(&confirm));

    let modes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    modes.add_css_class("linked");
    modes.set_halign(gtk::Align::Center);
    let mut toggles: Vec<(Mode, gtk::ToggleButton)> = Vec::new();
    for each in Mode::ALL {
        let toggle = gtk::ToggleButton::with_label(each.label());
        if let Some((_, first)) = toggles.first() {
            toggle.set_group(Some(first));
        }
        toggle.set_active(each == mode.get());
        modes.append(&toggle);
        toggles.push((each, toggle));
    }
    let explanation = gtk::Label::new(None);
    explanation.add_css_class("dim-label");
    explanation.set_wrap(true);
    explanation.set_max_width_chars(40);
    explanation.set_justify(gtk::Justification::Center);
    let fields = Rc::new(Fields::new());
    fields.show(reference.civil());
    let preview_line = gtk::Label::new(None);
    preview_line.set_wrap(true);
    preview_line.set_max_width_chars(40);
    preview_line.set_justify(gtk::Justification::Center);
    let note = gtk::Label::new(None);
    note.set_wrap(true);
    note.set_max_width_chars(40);
    note.set_justify(gtk::Justification::Center);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&modes);
    content.append(&explanation);
    content.append(&fields.widget());
    content.append(&preview_line);
    content.append(&note);
    dialog.set_child(Some(&content));

    // The Change button's handler owns the fields. The handlers on the
    // fields hold them, and the button, weakly: a strong reference there
    // would be a cycle, and the closed dialog and its items never freed.
    let items = Rc::new(items);
    let refresh = Rc::new({
        let (fields, items, mode) = (Rc::downgrade(&fields), Rc::clone(&items), Rc::clone(&mode));
        let confirm = confirm.downgrade();
        move || {
            let (Some(fields), Some(confirm)) = (fields.upgrade(), confirm.upgrade()) else {
                return;
            };
            if fields.showing.get() {
                return;
            }
            let mode = mode.get();
            if mode == Mode::Year
                && let Some(year) = typed(&fields.year)
            {
                // Only the year is the user's: the rest is the reference's.
                fields.show(with_year(reference, year).civil());
            }
            let chosen = fields.chosen();
            for spin in fields.all().into_iter().skip(1) {
                spin.set_sensitive(mode != Mode::Year);
            }
            explanation.set_label(mode.explanation());
            let change = chosen.map(|chosen| change_for(mode, reference_id, chosen));
            confirm.set_sensitive(change.is_some());
            preview_line
                .set_label(&change.map_or_else(String::new, |change| preview(&items, change)));
            let leap_day = change.and_then(|change| leap_day_note(&items, change));
            note.set_visible(leap_day.is_some());
            note.set_label(leap_day.as_deref().unwrap_or_default());
        }
    });
    for spin in fields.all() {
        let refresh = Rc::clone(&refresh);
        spin.connect_changed(move |_| refresh());
    }
    for (each, toggle) in toggles {
        let (refresh, mode) = (Rc::clone(&refresh), Rc::clone(&mode));
        toggle.connect_toggled(move |toggle| {
            if toggle.is_active() {
                mode.set(each);
                refresh();
            }
        });
    }
    refresh();

    let weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    let weak = dialog.downgrade();
    let confirming = Rc::clone(&fields);
    confirm.connect_clicked(move |_| {
        // Read from the text, as the preview: a spin button's update()
        // would make an empty field its lowest value.
        let Some(chosen) = confirming.chosen() else {
            return;
        };
        let change = change_for(mode.get(), reference_id, chosen);
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
        on_change(items.iter().map(|item| item.id).collect(), change);
    });
    // Enter in a field confirms: a spin button's own Enter would only take
    // in what was typed, and a second one activate the default button.
    // While a field is not valid, Change does nothing, and Enter neither.
    for spin in fields.all() {
        let enter = gtk::ShortcutController::new();
        enter.set_propagation_phase(gtk::PropagationPhase::Capture);
        let confirm = confirm.downgrade();
        enter.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Return|KP_Enter|ISO_Enter"),
            Some(gtk::CallbackAction::new(move |_, _| {
                if let Some(confirm) = confirm.upgrade() {
                    confirm.emit_clicked();
                }
                glib::Propagation::Stop
            })),
        ));
        spin.add_controller(enter);
    }
    let escape = gtk::ShortcutController::new();
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("window.close")),
    ));
    dialog.add_controller(escape);

    dialog.present();
    fields.year.grab_focus();
    fields.year.select_region(0, -1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> LocalDateTime {
        LocalDateTime::from_civil(CivilDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second: 0,
        })
    }

    fn item(id: u64, captured_at: LocalDateTime, video: bool) -> TimelineItem {
        TimelineItem {
            id: ItemId(id),
            captured_at,
            aspect_ratio: 1.5,
            kind: if video {
                MediaKind::Video {
                    duration: std::time::Duration::from_secs(3),
                }
            } else {
                MediaKind::Photo
            },
            favourite: false,
            dated: true,
            import: crate::source::ImportBatch(0),
        }
    }

    #[test]
    fn leap_years_follow_the_gregorian_rule() {
        assert!(is_leap_year(2012) && is_leap_year(2000) && is_leap_year(1992));
        assert!(!is_leap_year(1990) && !is_leap_year(1900) && !is_leap_year(2100));
    }

    #[test]
    fn a_year_keeps_the_day_and_time_and_the_leap_day_becomes_the_28th() {
        assert_eq!(
            with_year(at(2012, 3, 12, 14, 15), 1990),
            at(1990, 3, 12, 14, 15)
        );
        assert_eq!(
            with_year(at(2012, 2, 29, 23, 59), 1990),
            at(1990, 2, 28, 23, 59)
        );
        assert_eq!(
            with_year(at(2012, 2, 29, 23, 59), 1992),
            at(1992, 2, 29, 23, 59)
        );
    }

    #[test]
    fn each_mode_makes_its_change_from_the_fields() {
        let reference = at(2012, 3, 12, 14, 15);
        let chosen = at(1990, 6, 1, 9, 0);
        assert_eq!(
            change_for(Mode::Year, ItemId(1), chosen.civil()),
            DateChange::Year(1990)
        );
        assert_eq!(
            change_for(Mode::Set, ItemId(1), chosen.civil()),
            DateChange::Set(chosen)
        );
        let shift = change_for(Mode::Shift, ItemId(1), chosen.civil());
        assert_eq!(
            shift,
            DateChange::Shift {
                reference: ItemId(1),
                to: chosen
            }
        );
        assert_eq!(moved(shift, reference, reference), chosen);
        // Another item keeps its distance to the reference.
        let earlier = LocalDateTime(reference.0 - 3600);
        assert_eq!(
            moved(shift, reference, earlier),
            LocalDateTime(chosen.0 - 3600)
        );
    }

    #[test]
    fn the_preview_shows_the_count_and_what_the_first_becomes() {
        let photos: Vec<TimelineItem> = (0..128)
            .map(|id| item(id, at(2012, 3, 12, 14, 15), false))
            .collect();
        let text = preview(&photos, DateChange::Year(1990));
        assert!(text.starts_with("128 photos: "), "{text}");
        assert!(
            text.contains("12") && text.contains("2012") && text.ends_with("1990"),
            "{text}"
        );
        assert!(!text.contains("14:15"), "same time of day: {text}");

        let mut mixed = photos[..1].to_vec();
        mixed.push(item(200, at(2012, 3, 12, 14, 15), true));
        let text = preview(&mixed, DateChange::Set(at(1990, 1, 1, 8, 0)));
        assert!(text.starts_with("1 photo and 1 video: "), "{text}");
        assert!(
            text.contains("14:15") && text.ends_with("1990 08:00"),
            "{text}"
        );

        // A change of seconds alone shows.
        let text = preview(
            &photos[..1],
            DateChange::Set(LocalDateTime(at(2012, 3, 12, 14, 15).0 + 30)),
        );
        assert!(
            text.contains("2012 14:15:00 → ") && text.ends_with("2012 14:15:30"),
            "{text}"
        );
    }

    #[test]
    fn the_leap_day_note_shows_only_for_a_common_year() {
        let items = [
            item(1, at(2012, 3, 12, 14, 15), false),
            item(2, at(2012, 2, 29, 10, 0), false),
        ];
        assert_eq!(
            leap_day_note(&items, DateChange::Year(1990)).as_deref(),
            Some("1990 is not a leap year: 29 February becomes 28 February.")
        );
        assert_eq!(leap_day_note(&items, DateChange::Year(1992)), None);
        assert_eq!(leap_day_note(&items[..1], DateChange::Year(1990)), None);
        let shift = DateChange::Shift {
            reference: ItemId(1),
            to: at(1990, 3, 12, 14, 15),
        };
        assert_eq!(leap_day_note(&items, shift), None);
    }

    #[test]
    fn the_note_counts_photos_and_videos() {
        let items = [
            item(1, at(2012, 3, 12, 14, 15), false),
            item(2, at(2012, 3, 12, 14, 15), false),
            item(3, at(2012, 3, 12, 14, 15), true),
        ];
        assert_eq!(
            changed_what(&items),
            "changed the date of 2 photos and 1 video"
        );
        assert_eq!(changed_what(&items[..1]), "changed the date of 1 photo");
    }
}
