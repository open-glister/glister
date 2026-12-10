// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings → Rescaling → Videos: what "Shrink…" in Heavy videos makes of
//! large videos. Two linked toggles choose HEVC or AV1; a slider the
//! quality, from 0 (the smallest files) to 9, each level one step of the
//! encoder's constant quality, even the lowest losing little; a list the
//! resolution cap, by the short side, never scaling up. The sound is
//! always copied as it is. The settings say how, never when: nothing is
//! re-encoded until asked. Each change is stored in the library, the
//! slider's once it rests, then Heavy videos is listed again.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use gtk::{glib, prelude::*};

use crate::{
    notifications::Notifications,
    rescaling_settings::RescalingCard,
    source::{LibrarySource, MAX_VIDEO_QUALITY, VIDEO_SHORT_SIDES, VideoCodec, VideoRescaling},
};

/// How long the slider rests before its value is stored.
const SETTLE: Duration = Duration::from_millis(300);

const CODECS: [(VideoCodec, &str); 2] = [(VideoCodec::Hevc, "HEVC"), (VideoCodec::Av1, "AV1")];

/// The resolution caps, as the list shows them: keeping the size first,
/// then [`VIDEO_SHORT_SIDES`] in order.
const CAPS: [&str; 5] = ["Keep the size", "720p", "1080p", "1440p", "4K"];

/// What a codec does, under its toggles.
fn codec_text(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::Hevc => {
            "HEVC (H.265) plays on phones, computers and televisions of the last ten years. \
             It is made on the graphics card when it can, quickly."
        }
        VideoCodec::Av1 => {
            "AV1 makes smaller files than HEVC at the same quality, on the processor, more \
             slowly; older devices cannot play it."
        }
    }
}

/// The cap's place in [`CAPS`].
fn cap_position(cap: Option<u32>) -> u32 {
    cap.and_then(|side| {
        VIDEO_SHORT_SIDES
            .iter()
            .position(|offered| *offered == side)
    })
    .map_or(0, |index| index as u32 + 1)
}

/// `cap` as the list names it: "1080p", "4K".
pub(crate) fn cap_text(cap: Option<u32>) -> &'static str {
    CAPS[cap_position(cap) as usize]
}

/// The cap at `position` in [`CAPS`].
fn cap_at(position: u32) -> Option<u32> {
    position
        .checked_sub(1)
        .and_then(|index| VIDEO_SHORT_SIDES.get(index as usize).copied())
}

/// "3 of 9".
fn quality_text(quality: u8) -> String {
    format!("{quality} of {MAX_VIDEO_QUALITY}")
}

/// The Videos card; `changed` is told after each change is stored.
pub(crate) fn video_rescaling_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    changed: impl Fn() + 'static,
) -> RescalingCard {
    let title = gtk::Label::new(Some("Videos"));
    title.add_css_class("settings-title");
    title.set_xalign(0.0);
    let intro = gtk::Label::new(Some(
        "How “Shrink…” in Heavy videos re-encodes large videos. Nothing is re-encoded \
         until you select videos there and ask. The sound is always kept as it is.",
    ));
    let explanation = gtk::Label::new(Some(codec_text(VideoCodec::default())));
    let quality_explanation = gtk::Label::new(Some(
        "Even the lowest quality keeps the picture close to the original; each step up \
         makes files about a tenth larger.",
    ));
    for label in [&intro, &explanation, &quality_explanation] {
        label.add_css_class("card-subtitle");
        label.set_xalign(0.0);
        label.set_wrap(true);
    }

    let codecs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    codecs.add_css_class("linked");
    codecs.set_halign(gtk::Align::Start);
    let mut toggles: Vec<(VideoCodec, gtk::ToggleButton)> = Vec::new();
    for (codec, label) in CODECS {
        let toggle = gtk::ToggleButton::with_label(label);
        if let Some((_, first)) = toggles.first() {
            toggle.set_group(Some(first));
        }
        codecs.append(&toggle);
        toggles.push((codec, toggle));
    }

    let scale = gtk::Scale::with_range(
        gtk::Orientation::Horizontal,
        0.0,
        f64::from(MAX_VIDEO_QUALITY),
        1.0,
    );
    scale.set_increments(1.0, 3.0);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.update_property(&[gtk::accessible::Property::Label("Quality")]);
    let quality_value = gtk::Label::new(None);
    quality_value.set_width_chars(7);
    quality_value.set_xalign(1.0);
    let quality_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    quality_row.append(&gtk::Label::new(Some("Quality")));
    quality_row.append(&scale);
    quality_row.append(&quality_value);

    let caps = gtk::DropDown::from_strings(&CAPS);
    caps.update_property(&[gtk::accessible::Property::Label("Resolution")]);
    let cap_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    cap_row.append(&gtk::Label::new(Some("Resolution")));
    cap_row.append(&caps);
    let cap_explanation = gtk::Label::new(Some(
        "Larger videos are scaled down to it by their short side, keeping their shape; \
         smaller ones keep their size.",
    ));
    cap_explanation.add_css_class("card-subtitle");
    cap_explanation.set_xalign(0.0);
    cap_explanation.set_wrap(true);

    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.append(&title);
    card.append(&intro);
    card.append(&crate::settings_window::warning(
        "Re-encoding moves the originals to the Trash: they can be restored from \
         there for 30 days, then they are deleted for good.",
    ));
    card.append(&codecs);
    card.append(&explanation);
    card.append(&quality_row);
    card.append(&quality_explanation);
    card.append(&cap_row);
    card.append(&cap_explanation);

    let state = Rc::new(Card {
        source: Rc::clone(source),
        notifications: notifications.clone(),
        toggles,
        scale,
        quality_value,
        caps,
        explanation,
        stored: Cell::new(VideoRescaling::default()),
        showing: Cell::new(true),
        settling: RefCell::default(),
        changed: Box::new(changed),
    });
    state.show(VideoRescaling::default());
    for (codec, toggle) in &state.toggles {
        let (weak, codec) = (Rc::downgrade(&state), *codec);
        toggle.connect_toggled(move |toggle| {
            if let Some(card) = weak.upgrade()
                && toggle.is_active()
                && !card.showing.get()
            {
                card.store(VideoRescaling {
                    codec,
                    ..card.stored.get()
                });
            }
        });
    }
    let weak = Rc::downgrade(&state);
    state.caps.connect_selected_notify(move |caps| {
        if let Some(card) = weak.upgrade()
            && !card.showing.get()
        {
            card.store(VideoRescaling {
                max_short_side: cap_at(caps.selected()),
                ..card.stored.get()
            });
        }
    });
    let weak = Rc::downgrade(&state);
    state.scale.connect_value_changed(move |scale| {
        let Some(card) = weak.upgrade() else {
            return;
        };
        let quality = scale
            .value()
            .round()
            .clamp(0.0, f64::from(MAX_VIDEO_QUALITY)) as u8;
        if f64::from(quality) != scale.value() {
            scale.set_value(f64::from(quality));
            return;
        }
        card.quality_value.set_label(&quality_text(quality));
        if card.showing.get() {
            return;
        }
        // Stored once it rests: a drag crosses many values.
        if let Some(pending) = card.settling.take() {
            pending.remove();
        }
        let weak = Rc::downgrade(&card);
        card.settling
            .replace(Some(glib::timeout_add_local_once(SETTLE, move || {
                if let Some(card) = weak.upgrade() {
                    card.settling.take();
                    card.store(VideoRescaling {
                        quality,
                        ..card.stored.get()
                    });
                }
            })));
    });
    let read = source.video_rescaling();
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
    toggles: Vec<(VideoCodec, gtk::ToggleButton)>,
    scale: gtk::Scale,
    quality_value: gtk::Label,
    caps: gtk::DropDown,
    explanation: gtk::Label,
    /// The settings as last stored.
    stored: Cell<VideoRescaling>,
    /// While the card shows a value: not a change by the user.
    showing: Cell<bool>,
    /// The slider's value waiting to be stored.
    settling: RefCell<Option<glib::SourceId>>,
    changed: Box<dyn Fn()>,
}

impl Card {
    fn show(&self, rescaling: VideoRescaling) {
        self.showing.set(true);
        // The group turns the others off.
        if let Some((_, toggle)) = self
            .toggles
            .iter()
            .find(|(codec, _)| *codec == rescaling.codec)
        {
            toggle.set_active(true);
        }
        self.scale.set_value(f64::from(rescaling.quality));
        self.quality_value
            .set_label(&quality_text(rescaling.quality));
        self.caps
            .set_selected(cap_position(rescaling.max_short_side));
        self.explanation.set_label(codec_text(rescaling.codec));
        self.showing.set(false);
    }

    /// Stores `rescaling`, then shows it, or what was stored before if it
    /// cannot be.
    fn store(self: &Rc<Self>, rescaling: VideoRescaling) {
        glister_profiler::profile!(
            "settings: videos re-encoded as {:?}, quality {}, cap {:?}",
            rescaling.codec,
            rescaling.quality,
            rescaling.max_short_side
        );
        self.show(rescaling);
        let stored = self.source.set_video_rescaling(rescaling);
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
    fn the_list_offers_each_cap_once() {
        assert_eq!(CAPS.len(), VIDEO_SHORT_SIDES.len() + 1);
        assert_eq!(cap_position(None), 0);
        assert_eq!(cap_at(0), None);
        for side in VIDEO_SHORT_SIDES {
            assert_eq!(cap_at(cap_position(Some(side))), Some(side));
        }
        // Not one the list offers: kept at full size.
        assert_eq!(cap_position(Some(1000)), 0);
        assert_eq!(cap_at(9), None);
        assert_eq!(cap_text(Some(1080)), "1080p");
        assert_eq!(cap_text(Some(2160)), "4K");
        assert_eq!(cap_text(None), "Keep the size");
    }
}
