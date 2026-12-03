// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! GTK4 user interface.
//!
//! The interface reads the library through [`source::LibrarySource`], so
//! it does not depend on the library store, the media pipeline or the
//! domain model; [`demo::DemoSource`] stands in for them under
//! `glister --demo`.

pub mod demo;
mod format;
mod frame_profile;
mod glass;
mod header;
mod hover_card;
pub mod layout;
mod main_window;
mod scrubber;
mod sidebar;
pub mod source;
mod style;
mod thumbnails;
mod tile;
mod timeline_view;
#[cfg(test)]
mod widget_tests;

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::source::LibrarySource;

/// The application id, which the desktop entry and icon are named after.
pub const APPLICATION_ID: &str = "io.github.open_glister.glister";

/// Run the application over `source` until its window closes. `origin`
/// is the profiling clock started when `main` was entered.
pub fn run(
    source: Rc<dyn LibrarySource>,
    origin: Option<glister_profiler::ProfileScope>,
) -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id(APPLICATION_ID)
        .build();
    glister_profiler::profile_mark!(origin, "GTK application built");
    app.connect_startup(move |_| {
        style::install();
        glister_profiler::profile_mark!(origin, "startup: stylesheet installed");
    });
    app.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        glister_profiler::profile_mark!(origin, "activate: entered");
        let window = main_window::build(app, source.clone(), origin);
        glister_profiler::profile_mark!(origin, "activate: window built");
        frame_profile::install(&window);
        window.present();
        glister_profiler::profile_mark!(origin, "activate: window.present() returned");
        // Runs once the main loop has finished its current dispatch:
        // roughly when the window has had its first chance to draw. The
        // startup budget gate.
        glib::idle_add_local_once(move || {
            if let Some(origin) = origin {
                glister_profiler::profile!(
                    "activate: first idle reached at {:.1}ms since main() entered",
                    origin.elapsed_ms()
                );
            }
        });
    });
    // GTK parses no options of its own: the binary has taken its own.
    app.run_with_args::<&str>(&[])
}
