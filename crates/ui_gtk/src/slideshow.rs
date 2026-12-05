// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What a slideshow holds while the viewer plays one: the window full
//! screen, the screen kept from blanking, the timer to the next picture,
//! and the controls that come up with the pointer (previous, pause or
//! play, next, close). Ending the slideshow is dropping it: the window
//! leaves full screen, unless it was already, and the screen may blank
//! again.
//!
//! The viewer does the rest (`viewer.rs`): it shows each picture for
//! [`INTERVAL`], cross-fading into the next once it is decoded, and
//! loops at the end. Videos show their poster frame, as in the viewer.

use std::time::Duration;

use gtk::{glib, prelude::*};

use crate::header::set_icon_label;

/// How long each picture stays.
pub const INTERVAL: Duration = Duration::from_secs(4);

/// The radius of the controls' frosted pane, as their CSS draws it.
pub const CONTROLS_RADIUS: f32 = 22.0;

pub struct Slideshow {
    /// Started from the timeline, not the viewer: leaving the slideshow
    /// closes the viewer too.
    pub alone: bool,
    pub paused: bool,
    /// Moves to the next picture; `None` once it has fired.
    pub timer: Option<glib::SourceId>,
    /// The interval is over: the next picture shows once decoded.
    pub due: bool,
    _awake: Option<KeepAwake>,
    /// The window it made full screen, to restore when it ends.
    made_fullscreen: Option<glib::WeakRef<gtk::Window>>,
}

impl Slideshow {
    /// Puts `window` full screen and keeps the screen awake.
    pub fn start(window: Option<&gtk::Window>, alone: bool) -> Self {
        let made_fullscreen = window
            .filter(|window| !window.is_fullscreen())
            .map(|window| {
                window.fullscreen();
                window.downgrade()
            });
        Self {
            alone,
            paused: false,
            timer: None,
            due: false,
            _awake: window.and_then(KeepAwake::new),
            made_fullscreen,
        }
    }
}

impl Drop for Slideshow {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        if let Some(window) = self.made_fullscreen.take().and_then(|weak| weak.upgrade()) {
            window.unfullscreen();
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many requests to keep the screen awake are held, refused or
    /// not: the test bus has no session manager, so GTK refuses them all.
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many slideshows keep the screen awake, for tests.
#[cfg(test)]
pub fn keeping_awake() -> usize {
    HELD.get()
}

/// Keeps the screen from blanking or locking while it lives.
struct KeepAwake {
    application: gtk::Application,
    /// 0 when the desktop refused or cannot.
    cookie: u32,
}

impl KeepAwake {
    fn new(window: &gtk::Window) -> Option<Self> {
        let application = window.application()?;
        let cookie = application.inhibit(
            Some(window),
            gtk::ApplicationInhibitFlags::IDLE,
            Some("Slideshow"),
        );
        #[cfg(test)]
        HELD.set(HELD.get() + 1);
        Some(Self {
            application,
            cookie,
        })
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if self.cookie != 0 {
            self.application.uninhibit(self.cookie);
        }
        #[cfg(test)]
        HELD.set(HELD.get() - 1);
    }
}

/// The controls over the bottom of a slideshow.
pub struct Controls {
    pub widget: gtk::Box,
    pub previous: gtk::Button,
    pub pause: gtk::Button,
    pub next: gtk::Button,
    pub close: gtk::Button,
}

fn control(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    set_icon_label(&button, tooltip);
    button.add_css_class("flat");
    button.add_css_class("circular");
    // The picture keeps the focus, and with it Space and the arrows.
    button.set_focus_on_click(false);
    button.set_can_focus(false);
    button
}

impl Default for Controls {
    fn default() -> Self {
        let previous = control("media-skip-backward-symbolic", "Previous (←)");
        let pause = control("media-playback-pause-symbolic", "Pause (Space)");
        let next = control("media-skip-forward-symbolic", "Next (→)");
        let close = control("window-close-symbolic", "End slideshow (Esc)");
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        widget.add_css_class("slideshow-controls");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::End);
        widget.set_margin_bottom(24);
        widget.set_visible(false);
        for button in [&previous, &pause, &next, &close] {
            widget.append(button);
        }
        Self {
            widget,
            previous,
            pause,
            next,
            close,
        }
    }
}

impl Controls {
    /// The pause button offers to play while `paused`.
    pub fn set_paused(&self, paused: bool) {
        let (icon, tooltip) = if paused {
            ("media-playback-start-symbolic", "Play (Space)")
        } else {
            ("media-playback-pause-symbolic", "Pause (Space)")
        };
        self.pause.set_icon_name(icon);
        set_icon_label(&self.pause, tooltip);
    }
}
