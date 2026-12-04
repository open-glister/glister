// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! A Motion Photo's clip, played in the viewer over its photo.
//!
//! - The viewer asks the library where the clip of each photo it shows
//!   lies in its file; a photo that has one gets a "Motion" badge, which
//!   comes and goes with the header.
//! - The badge, or Space, plays the clip once, or stops it; pressing and
//!   holding the photo plays it until released.
//! - The clip is drawn over the photo, in its place, so nothing moves
//!   ([`PictureView::set_clip`]); the sink turns its frames upright as
//!   the phone recorded them. At its end, or once stopped, the photo
//!   shows again, as it was.
//! - It plays through the viewer's player ([`video_player::clip`]), with
//!   its sound, from its bytes inside the photo, which is only read. A
//!   clip that cannot be played says so in a note, and the photo stays.
//!
//! The viewer asks only for photos whose original is there.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use gtk::{glib, prelude::*};

use crate::{
    frame_profile,
    hover_preview::Playing,
    notifications::Notifications,
    picture_view::PictureView,
    source::{EmbeddedVideo, ItemId, LibrarySource},
    video_player,
};

/// The badge's corner radius, as its CSS draws it.
pub const BADGE_RADIUS: f32 = 18.0;

/// The clip playing.
struct Clip {
    /// Loading GStreamer and starting the pipeline.
    starting: Option<glib::JoinHandle<()>>,
    playing: Option<Playing>,
    /// Its first frame is drawn.
    drawn: bool,
    /// It plays while the photo is pressed: releasing it stops it.
    held: bool,
    /// When it was asked for, for --profile.
    asked: Instant,
}

/// The photo shown.
struct Shown {
    item: ItemId,
    /// Asking the library where its clip is.
    finding: Option<glib::JoinHandle<()>>,
    /// Where its clip is, once found; `None` while asking, or for a photo
    /// without one.
    video: Option<EmbeddedVideo>,
    clip: Option<Clip>,
}

pub struct MotionPhoto {
    /// The badge, to lay over the viewer's picture; hidden unless the
    /// photo shown has a clip.
    pub widget: gtk::Button,
    icon: gtk::Image,
    source: Rc<dyn LibrarySource>,
    picture: PictureView,
    notifications: Notifications,
    shown: RefCell<Option<Shown>>,
    /// Whether the badge is shown while the photo has a clip: it comes
    /// and goes with the viewer's header.
    revealed: Cell<bool>,
    /// Off while the viewer draws face boxes, which belong to the photo,
    /// not to a frame of its clip.
    enabled: Cell<bool>,
}

impl MotionPhoto {
    /// Plays the clips of `source`'s Motion Photos over `picture`, telling
    /// failures through `notifications`.
    pub fn new(
        source: Rc<dyn LibrarySource>,
        picture: &PictureView,
        notifications: &Notifications,
    ) -> Rc<Self> {
        let icon = gtk::Image::from_icon_name("media-playback-start-symbolic");
        let label = gtk::Label::new(Some("Motion"));
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        content.append(&icon);
        content.append(&label);
        let widget = gtk::Button::new();
        widget.set_child(Some(&content));
        widget.add_css_class("motion-badge");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        // The picture keeps the focus, and with it Space and the arrows.
        widget.set_focus_on_click(false);
        widget.set_can_focus(false);
        widget.set_visible(false);
        let motion = Rc::new(Self {
            widget,
            icon,
            source,
            picture: picture.clone(),
            notifications: notifications.clone(),
            shown: RefCell::default(),
            revealed: Cell::new(false),
            enabled: Cell::new(true),
        });
        motion.show_state();
        let weak = Rc::downgrade(&motion);
        motion.widget.connect_clicked(move |_| {
            if let Some(motion) = weak.upgrade() {
                motion.toggle();
            }
        });
        motion
    }

    /// The viewer shows the photo `item`: its badge shows if it has a
    /// clip. Call it once the picture shows the item.
    pub fn show(self: &Rc<Self>, item: ItemId) {
        if self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.item == item)
        {
            // Shown again, as it was: the photo, not the clip.
            self.stop();
            return;
        }
        self.hide();
        let video = self.source.motion_video(item);
        let weak = Rc::downgrade(self);
        let finding = glib::spawn_future_local(async move {
            let video = video.await;
            if let Some(motion) = weak.upgrade() {
                motion.found(item, video);
            }
        });
        self.shown.replace(Some(Shown {
            item,
            finding: Some(finding),
            video: None,
            clip: None,
        }));
    }

    /// The library said where the clip of `item` is, or that it has none.
    fn found(&self, item: ItemId, video: Option<EmbeddedVideo>) {
        let has_clip = video.is_some();
        {
            let mut shown = self.shown.borrow_mut();
            let Some(shown) = shown.as_mut().filter(|shown| shown.item == item) else {
                return;
            };
            shown.finding = None;
            shown.video = video;
        }
        self.widget
            .set_visible(has_clip && self.revealed.get() && self.enabled.get());
    }

    /// The viewer shows something else: the clip playing stops, and the
    /// badge hides.
    pub fn hide(&self) {
        self.stop();
        if let Some(finding) = self.shown.take().and_then(|shown| shown.finding) {
            finding.abort();
        }
        self.widget.set_visible(false);
    }

    /// Shows the badge with the viewer's header while the photo has a
    /// clip, or hides it with it.
    pub fn reveal(&self, revealed: bool) {
        self.revealed.set(revealed);
        let has_clip = self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.video.is_some());
        self.widget
            .set_visible(revealed && has_clip && self.enabled.get());
    }

    /// Turns the clip off while the viewer draws face boxes, stopping one
    /// playing and hiding the badge, or back on.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.set(enabled);
        if !enabled {
            self.stop();
        }
        let revealed = self.revealed.get();
        self.reveal(revealed);
    }

    /// Plays the clip once, or stops it: the badge and Space. Whether the
    /// photo shown has one.
    pub fn toggle(self: &Rc<Self>) -> bool {
        if !self.enabled.get() {
            return false;
        }
        let playing = match self.shown.borrow().as_ref() {
            Some(shown) if shown.video.is_some() => shown.clip.is_some(),
            _ => return false,
        };
        if playing {
            self.stop();
        } else {
            self.play(false);
        }
        true
    }

    /// The photo is pressed and held: plays the clip until released.
    /// Whether the photo shown has one.
    pub fn hold(self: &Rc<Self>) -> bool {
        if !self.enabled.get() {
            return false;
        }
        {
            let mut shown = self.shown.borrow_mut();
            let Some(shown) = shown.as_mut().filter(|shown| shown.video.is_some()) else {
                return false;
            };
            if let Some(clip) = &mut shown.clip {
                clip.held = true;
                return true;
            }
        }
        self.play(true);
        true
    }

    /// The photo is released: stops the clip it played.
    pub fn release(&self) {
        let held = self
            .shown
            .borrow()
            .as_ref()
            .and_then(|shown| shown.clip.as_ref())
            .is_some_and(|clip| clip.held);
        if held {
            self.stop();
        }
    }

    /// Starts the clip of the photo shown, `held` or once.
    fn play(self: &Rc<Self>, held: bool) {
        let Some((item, video)) = self.shown.borrow().as_ref().and_then(|shown| {
            let video = shown.video.clone()?;
            Some((shown.item, video))
        }) else {
            return;
        };
        let weak = Rc::downgrade(self);
        let starting = video_player::clip(video, move |failure| {
            if let Some(motion) = weak.upgrade() {
                motion.ended(item, failure);
            }
        });
        let weak = Rc::downgrade(self);
        let starting = glib::spawn_future_local(async move {
            let started = starting.await;
            if let Some(motion) = weak.upgrade() {
                motion.started(item, started);
            }
        });
        if let Some(shown) = self.shown.borrow_mut().as_mut() {
            shown.clip = Some(Clip {
                starting: Some(starting),
                playing: None,
                drawn: false,
                held,
                asked: Instant::now(),
            });
        }
        self.show_state();
    }

    /// The pipeline of the clip of `item` started, or could not.
    fn started(self: &Rc<Self>, item: ItemId, started: Result<Playing, String>) {
        let playing = match started {
            Ok(playing) => playing,
            Err(error) => {
                self.ended(item, Some(error));
                return;
            }
        };
        let mut shown = self.shown.borrow_mut();
        let Some(clip) = shown
            .as_mut()
            .filter(|shown| shown.item == item)
            .and_then(|shown| shown.clip.as_mut())
        else {
            return;
        };
        clip.starting = None;
        // Its first frame replaces the photo.
        let weak = Rc::downgrade(self);
        let paintable = playing.paintable.downgrade();
        video_player::on_first_frame(&playing.paintable, move || {
            if let (Some(motion), Some(paintable)) = (weak.upgrade(), paintable.upgrade()) {
                motion.first_frame(item, &paintable);
            }
        });
        clip.playing = Some(playing);
    }

    /// The first frame of `item`'s clip, in `paintable`, is decoded: the
    /// picture shows the clip.
    fn first_frame(&self, item: ItemId, paintable: &gtk::gdk::Paintable) {
        let mut shown = self.shown.borrow_mut();
        let Some(clip) = shown
            .as_mut()
            .filter(|shown| shown.item == item)
            .and_then(|shown| shown.clip.as_mut())
            .filter(|clip| {
                clip.playing
                    .as_ref()
                    .is_some_and(|playing| playing.paintable == *paintable)
            })
        else {
            return;
        };
        clip.drawn = true;
        self.picture.set_clip(Some(paintable));
        frame_profile::next_paint(
            &self.picture,
            clip.asked,
            "viewer: Motion Photo clip, first frame".to_owned(),
        );
    }

    /// The clip of `item` played to its end, or stopped on `failure`.
    fn ended(&self, item: ItemId, failure: Option<String>) {
        let current = self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.item == item && shown.clip.is_some());
        if !current {
            return;
        }
        self.stop();
        if let Some(failure) = failure {
            self.notifications
                .show(&format!("Cannot play this Motion Photo: {failure}"));
        }
    }

    /// Stops the clip playing, if any: the photo shows again.
    fn stop(&self) {
        let clip = self
            .shown
            .borrow_mut()
            .as_mut()
            .and_then(|shown| shown.clip.take());
        let Some(clip) = clip else {
            return;
        };
        if let Some(starting) = clip.starting {
            starting.abort();
        }
        if clip.drawn {
            self.picture.set_clip(None);
        }
        // Dropping it stops its pipeline.
        drop(clip.playing);
        self.show_state();
    }

    fn show_state(&self) {
        let playing = self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.clip.is_some());
        let (icon, tooltip) = if playing {
            ("media-playback-stop-symbolic", "Stop (Space)")
        } else {
            (
                "media-playback-start-symbolic",
                "Play the motion (Space), or press and hold the photo",
            )
        };
        self.icon.set_icon_name(Some(icon));
        self.widget.set_tooltip_text(Some(tooltip));
    }
}
