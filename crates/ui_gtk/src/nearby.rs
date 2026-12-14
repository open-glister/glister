// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! "Show pictures nearby", in a located picture's menu: the photos and
//! videos taken within a distance of it, the picture among them, as a
//! page in the timeline layout ([`crate::collection_page`]). The distance
//! is a view control at the header's right: a slider over steps from
//! 100 m to 100 km, each about two and a half times the one before, 1 km
//! at first; it keeps its choice while Glister runs.

use gtk::prelude::*;

/// The distances the slider offers, in metres.
pub const DISTANCES: [u32; 10] = [
    100, 250, 500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000,
];

/// 1 km: the step the slider starts at.
const FIRST_STEP: usize = 3;

/// `metres` as the slider shows it: "250 m", "1 km", "2.5 km".
pub fn distance_label(metres: u32) -> String {
    if metres < 1_000 {
        format!("{metres} m")
    } else {
        format!("{} km", f64::from(metres) / 1_000.0)
    }
}

/// The header's distance slider, its value shown beside it.
pub struct DistanceSlider {
    pub widget: gtk::Box,
    scale: gtk::Scale,
}

impl DistanceSlider {
    pub fn new() -> Self {
        let last = (DISTANCES.len() - 1) as f64;
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, last, 1.0);
        scale.set_value(FIRST_STEP as f64);
        // Whole steps only, while dragging too.
        scale.set_round_digits(0);
        scale.set_draw_value(false);
        scale.set_size_request(120, -1);
        scale.set_valign(gtk::Align::Center);
        scale.update_property(&[gtk::accessible::Property::Label("Distance")]);
        let value = gtk::Label::new(None);
        value.add_css_class("numeric");
        // As wide as the widest value: the slider never moves.
        value.set_width_chars(6);
        value.set_xalign(0.0);
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        widget.set_tooltip_text(Some("Distance from the picture"));
        widget.append(&scale);
        widget.append(&value);
        let slider = Self { widget, scale };
        let show = {
            let scale = slider.scale.clone();
            move || {
                let text = distance_label(metres_at(&scale));
                value.set_label(&text);
                scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
            }
        };
        show();
        slider.scale.connect_value_changed(move |_| show());
        slider
    }

    /// The distance chosen, in metres.
    pub fn metres(&self) -> u32 {
        metres_at(&self.scale)
    }

    /// Calls `changed` whenever another distance is chosen.
    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        self.scale.connect_value_changed(move |_| changed());
    }
}

/// The distance `scale` stands at, in metres.
fn metres_at(scale: &gtk::Scale) -> u32 {
    let step = scale
        .value()
        .round()
        .clamp(0.0, (DISTANCES.len() - 1) as f64);
    DISTANCES[step as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_read_in_metres_then_kilometres() {
        let labels: Vec<String> = DISTANCES.into_iter().map(distance_label).collect();
        assert_eq!(
            labels,
            [
                "100 m", "250 m", "500 m", "1 km", "2.5 km", "5 km", "10 km", "25 km", "50 km",
                "100 km"
            ]
        );
        assert_eq!(DISTANCES[FIRST_STEP], 1_000);
    }
}
