// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings → Rescaling → Photos: what "Shrink…" in Heavy pictures makes
//! of large photos. Three linked toggles choose JPEG, JPEG XL or JPEG XL
//! lossless; a slider the long edge the first two downscale to, from 2,048
//! to 8,192 pixels by 256 (never up), and another the quality they encode
//! at, from 70 to 99. The settings say how, never when: nothing is shrunk
//! until asked. Each change is stored in the library, a slider's once it
//! rests, then Heavy pictures is listed again.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::{glib, prelude::*};

use crate::{
    notifications::Notifications,
    sidebar::thousands,
    source::{
        LONG_EDGE_STEP, LibrarySource, MAX_LONG_EDGE, MAX_PHOTO_QUALITY, MIN_LONG_EDGE,
        MIN_PHOTO_QUALITY, PhotoEncoding, PhotoRescaling,
    },
};

/// How long the slider rests before its value is stored.
const SETTLE: Duration = Duration::from_millis(300);

const ENCODINGS: [(PhotoEncoding, &str); 3] = [
    (PhotoEncoding::Jpeg, "JPEG"),
    (PhotoEncoding::JpegXl, "JPEG XL"),
    (PhotoEncoding::JpegXlLossless, "JPEG XL lossless"),
];

/// What a mode does, under its toggles.
fn mode_text(encoding: PhotoEncoding) -> &'static str {
    match encoding {
        PhotoEncoding::Jpeg => {
            "JPEG at the quality below, downscaled to the long edge. Opens everywhere."
        }
        PhotoEncoding::JpegXl => {
            "JPEG XL at the quality below, downscaled to the long edge. Smaller than JPEG \
             at the same quality; some applications cannot open it yet."
        }
        PhotoEncoding::JpegXlLossless => {
            "For uncompressed scans: JPEG XL lossless at full size, every pixel kept."
        }
    }
}

/// "4,096 px".
pub(crate) fn edge_text(edge: u32) -> String {
    format!("{} px", thousands(edge as usize))
}

/// `value` brought to the nearest long edge the slider offers.
fn snapped(value: f64) -> u32 {
    let (from, to, by) = (MIN_LONG_EDGE, MAX_LONG_EDGE, LONG_EDGE_STEP);
    let steps = ((value - f64::from(from)) / f64::from(by)).round().max(0.0) as u32;
    (from + steps * by).min(to)
}

/// A Rescaling card, Photos or Videos, which the settings page keeps
/// while it shows it.
pub(crate) struct RescalingCard {
    pub widget: gtk::Box,
    _state: Rc<dyn std::any::Any>,
}

impl RescalingCard {
    /// `widget`, kept working by `state`.
    pub(crate) fn new(widget: gtk::Box, state: Rc<dyn std::any::Any>) -> Self {
        Self {
            widget,
            _state: state,
        }
    }
}

/// The Rescaling card; `changed` is told after each change is stored.
pub(crate) fn rescaling_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    changed: impl Fn() + 'static,
) -> RescalingCard {
    let title = gtk::Label::new(Some("Photos"));
    title.add_css_class("settings-title");
    title.set_xalign(0.0);
    let intro = gtk::Label::new(Some(
        "What “Shrink…” in Heavy pictures does to the photos you select.",
    ));
    let explanation = gtk::Label::new(Some(mode_text(PhotoEncoding::default())));
    for label in [&intro, &explanation] {
        label.add_css_class("card-subtitle");
        label.set_xalign(0.0);
        label.set_wrap(true);
    }

    let modes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    modes.add_css_class("linked");
    modes.set_halign(gtk::Align::Start);
    let mut toggles: Vec<(PhotoEncoding, gtk::ToggleButton)> = Vec::new();
    for (encoding, label) in ENCODINGS {
        let toggle = gtk::ToggleButton::with_label(label);
        if let Some((_, first)) = toggles.first() {
            toggle.set_group(Some(first));
        }
        modes.append(&toggle);
        toggles.push((encoding, toggle));
    }

    let (from, to, by) = (MIN_LONG_EDGE, MAX_LONG_EDGE, LONG_EDGE_STEP);
    let scale = gtk::Scale::with_range(
        gtk::Orientation::Horizontal,
        f64::from(from),
        f64::from(to),
        f64::from(by),
    );
    scale.set_increments(f64::from(by), f64::from(by * 4));
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.update_property(&[gtk::accessible::Property::Label("Long edge")]);
    let edge_label = gtk::Label::new(Some("Long edge"));
    let edge_value = gtk::Label::new(None);
    edge_value.set_width_chars(9);
    edge_value.set_xalign(1.0);
    let edge_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    edge_row.append(&edge_label);
    edge_row.append(&scale);
    edge_row.append(&edge_value);

    let quality = gtk::Scale::with_range(
        gtk::Orientation::Horizontal,
        f64::from(MIN_PHOTO_QUALITY),
        f64::from(MAX_PHOTO_QUALITY),
        1.0,
    );
    quality.set_increments(1.0, 5.0);
    quality.set_round_digits(0);
    quality.set_draw_value(false);
    quality.set_hexpand(true);
    quality.update_property(&[gtk::accessible::Property::Label("Quality")]);
    let quality_value = gtk::Label::new(None);
    quality_value.set_width_chars(9);
    quality_value.set_xalign(1.0);
    let quality_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    quality_row.append(&gtk::Label::new(Some("Quality")));
    quality_row.append(&quality);
    quality_row.append(&quality_value);
    let quality_explanation = gtk::Label::new(Some(
        "From 70 (smaller files) to 99. Cameras save at about 90 to 95.",
    ));
    quality_explanation.add_css_class("card-subtitle");
    quality_explanation.set_xalign(0.0);
    quality_explanation.set_wrap(true);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.append(&title);
    card.append(&intro);
    card.append(&crate::settings_window::warning(
        "The originals go to the Trash.",
    ));
    card.append(&modes);
    card.append(&explanation);
    card.append(&edge_row);
    card.append(&quality_row);
    card.append(&quality_explanation);

    let state = Rc::new(Card {
        source: Rc::clone(source),
        notifications: notifications.clone(),
        toggles,
        scale,
        edge_row,
        edge_value,
        quality,
        quality_row,
        quality_value,
        explanation,
        stored: Cell::new(PhotoRescaling::default()),
        showing: Cell::new(true),
        settling: RefCell::default(),
        changed: Box::new(changed),
    });
    state.show(PhotoRescaling::default());
    for (encoding, toggle) in &state.toggles {
        let (weak, encoding) = (Rc::downgrade(&state), *encoding);
        toggle.connect_toggled(move |toggle| {
            if let Some(card) = weak.upgrade()
                && toggle.is_active()
                && !card.showing.get()
            {
                card.store(PhotoRescaling {
                    encoding,
                    ..card.chosen()
                });
            }
        });
    }
    let weak = Rc::downgrade(&state);
    state.scale.connect_value_changed(move |scale| {
        let Some(card) = weak.upgrade() else {
            return;
        };
        let edge = snapped(scale.value());
        if f64::from(edge) != scale.value() {
            scale.set_value(f64::from(edge));
            return;
        }
        card.edge_value.set_label(&edge_text(edge));
        card.store_once_rested();
    });
    let weak = Rc::downgrade(&state);
    state.quality.connect_value_changed(move |scale| {
        let Some(card) = weak.upgrade() else {
            return;
        };
        card.quality_value
            .set_label(&(scale.value().round() as u8).to_string());
        card.store_once_rested();
    });
    let read = source.photo_rescaling();
    let weak = Rc::downgrade(&state);
    glib::spawn_future_local(async move {
        let result = read.await;
        let Some(card) = weak.upgrade() else {
            return;
        };
        match result {
            Ok(rescaling) => {
                card.stored.set(rescaling);
                card.show(rescaling);
            }
            Err(error) => card.notifications.show(&error),
        }
    });
    RescalingCard::new(card, state)
}

struct Card {
    source: Rc<dyn LibrarySource>,
    notifications: Notifications,
    toggles: Vec<(PhotoEncoding, gtk::ToggleButton)>,
    scale: gtk::Scale,
    edge_row: gtk::Box,
    edge_value: gtk::Label,
    quality: gtk::Scale,
    quality_row: gtk::Box,
    quality_value: gtk::Label,
    explanation: gtk::Label,
    /// The settings as last stored.
    stored: Cell<PhotoRescaling>,
    /// While the card shows a value: not a change by the user.
    showing: Cell<bool>,
    /// The sliders' values waiting to be stored.
    settling: RefCell<Option<glib::SourceId>>,
    changed: Box<dyn Fn()>,
}

impl Card {
    /// Shows `rescaling`; the sliders only matter in the lossy modes,
    /// which downscale.
    fn show(&self, rescaling: PhotoRescaling) {
        self.showing.set(true);
        // The group turns the others off.
        if let Some((_, toggle)) = self
            .toggles
            .iter()
            .find(|(encoding, _)| *encoding == rescaling.encoding)
        {
            toggle.set_active(true);
        }
        self.scale.set_value(f64::from(rescaling.long_edge));
        self.edge_value.set_label(&edge_text(rescaling.long_edge));
        self.edge_row.set_sensitive(rescaling.encoding.downscales());
        self.quality.set_value(f64::from(rescaling.quality));
        self.quality_value.set_label(&rescaling.quality.to_string());
        self.quality_row
            .set_sensitive(rescaling.encoding.downscales());
        self.explanation.set_label(mode_text(rescaling.encoding));
        self.showing.set(false);
    }

    /// What the sliders show, in the mode last stored.
    fn chosen(&self) -> PhotoRescaling {
        PhotoRescaling {
            long_edge: snapped(self.scale.value()),
            quality: self.quality.value().round() as u8,
            ..self.stored.get()
        }
    }

    /// Stores what the sliders show once they rest: a drag crosses many
    /// values. Not while the card itself sets them.
    fn store_once_rested(self: &Rc<Self>) {
        if self.showing.get() {
            return;
        }
        if let Some(pending) = self.settling.take() {
            pending.remove();
        }
        let weak = Rc::downgrade(self);
        self.settling
            .replace(Some(glib::timeout_add_local_once(SETTLE, move || {
                if let Some(card) = weak.upgrade() {
                    card.settling.take();
                    card.store(card.chosen());
                }
            })));
    }

    /// Stores `rescaling`, then shows it, or what was stored before if it
    /// cannot be.
    fn store(self: &Rc<Self>, rescaling: PhotoRescaling) {
        glister_profiler::profile!(
            "settings: photos rescaled as {:?}, long edge {}, quality {}",
            rescaling.encoding,
            rescaling.long_edge,
            rescaling.quality
        );
        self.show(rescaling);
        let stored = self.source.set_photo_rescaling(rescaling);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = stored.await;
            let Some(card) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(()) => {
                    card.stored.set(rescaling);
                    (card.changed)();
                }
                Err(error) => {
                    card.show(card.stored.get());
                    card.notifications.show(&error);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slider_takes_the_settings_steps() {
        assert_eq!(snapped(2048.0), 2048);
        assert_eq!(snapped(4100.0), 4096);
        assert_eq!(snapped(4300.0), 4352);
        assert_eq!(snapped(100.0), 2048);
        assert_eq!(snapped(9000.0), 8192);
    }
}
