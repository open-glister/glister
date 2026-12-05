// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings → Background work: a slider with three stops, Innocuous,
//! Balanced and Aggressive, setting how many threads background work
//! uses: the face scan, shrinking heavy pictures and re-encoding heavy
//! videos. It always runs at idle priority. The caption says what the
//! stop means on this machine. Each stop reached is stored in the library;
//! the scan follows it within seconds, shrinking from its next job.

use std::{cell::Cell, rc::Rc};

use gtk::{glib, prelude::*};

use crate::{
    notifications::Notifications,
    source::{BackgroundUsage, LibrarySource},
};

const STOPS: [(BackgroundUsage, &str, gtk::Align); 3] = [
    (BackgroundUsage::Innocuous, "Innocuous", gtk::Align::Start),
    (BackgroundUsage::Balanced, "Balanced", gtk::Align::Center),
    (BackgroundUsage::Aggressive, "Aggressive", gtk::Align::End),
];

fn position(usage: BackgroundUsage) -> f64 {
    STOPS
        .iter()
        .position(|(stop, _, _)| *stop == usage)
        .unwrap_or(1) as f64
}

fn usage_at(value: f64) -> BackgroundUsage {
    STOPS[(value.round().clamp(0.0, 2.0)) as usize].0
}

/// "Uses 14 of 32 processors, only while they are otherwise idle."
fn caption(source: &dyn LibrarySource, usage: BackgroundUsage) -> String {
    let (threads, processors) = source.background_threads(usage);
    format!(
        "Uses {threads} of {processors} {}, only while they have nothing else to do.",
        if processors == 1 {
            "processor"
        } else {
            "processors"
        }
    )
}

/// The Background work card.
pub(crate) fn background_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
) -> gtk::Box {
    let title = gtk::Label::new(Some("Background resource usage"));
    title.add_css_class("settings-title");
    title.set_xalign(0.0);
    let intro = gtk::Label::new(Some(
        "How many processors finding faces, shrinking pictures and re-encoding videos may \
         use. Whatever you choose, they give way to everything else you do.",
    ));
    let detail = gtk::Label::new(None);
    for label in [&intro, &detail] {
        label.add_css_class("card-subtitle");
        label.set_xalign(0.0);
        label.set_wrap(true);
    }
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 2.0, 1.0);
    scale.set_round_digits(0);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.update_property(&[gtk::accessible::Property::Label(
        "Background resource usage",
    )]);
    // The stops' names in a row of their own: GTK centres a mark's text on
    // its tick, which pushes the end ones past the slider.
    let names = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for (index, (_, name, align)) in STOPS.iter().enumerate() {
        scale.add_mark(index as f64, gtk::PositionType::Bottom, None);
        let label = gtk::Label::new(Some(name));
        label.add_css_class("card-subtitle");
        label.set_halign(*align);
        label.set_hexpand(true);
        names.append(&label);
    }
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("settings-card");
    card.append(&title);
    card.append(&intro);
    card.append(&scale);
    card.append(&names);
    card.append(&detail);

    // The stop stored, which the slider returns to if storing fails.
    let stored = Rc::new(Cell::new(BackgroundUsage::default()));
    scale.set_sensitive(false);
    let read = source.background_usage();
    {
        let (scale, detail, source, stored) = (
            scale.clone(),
            detail.clone(),
            Rc::clone(source),
            Rc::clone(&stored),
        );
        let notifications = notifications.clone();
        glib::spawn_future_local(async move {
            let usage = read.await.unwrap_or_default();
            stored.set(usage);
            scale.set_value(position(usage));
            detail.set_label(&caption(source.as_ref(), usage));
            scale.set_sensitive(true);
            let (weak_detail, source) = (detail.downgrade(), Rc::clone(&source));
            scale.connect_value_changed(move |scale| {
                // On a stop, however the value was set.
                let usage = usage_at(scale.value());
                if scale.value() != position(usage) {
                    scale.set_value(position(usage));
                    return;
                }
                if let Some(detail) = weak_detail.upgrade() {
                    detail.set_label(&caption(source.as_ref(), usage));
                }
                if usage == stored.get() {
                    return;
                }
                glister_profiler::profile!("settings: background usage {usage:?}");
                let previous = stored.replace(usage);
                let write = source.set_background_usage(usage);
                let (scale, stored, notifications) =
                    (scale.downgrade(), Rc::clone(&stored), notifications.clone());
                glib::spawn_future_local(async move {
                    if let Err(error) = write.await {
                        notifications.show(&error);
                        // Back to what the library holds.
                        stored.set(previous);
                        if let Some(scale) = scale.upgrade() {
                            scale.set_value(position(previous));
                        }
                    }
                });
            });
        });
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stop_is_one_setting() {
        for (index, (usage, _, _)) in STOPS.iter().enumerate() {
            assert_eq!(position(*usage), index as f64);
            assert_eq!(usage_at(index as f64 + 0.3), *usage);
        }
        assert_eq!(usage_at(-1.0), BackgroundUsage::Innocuous);
        assert_eq!(usage_at(5.0), BackgroundUsage::Aggressive);
    }
}
