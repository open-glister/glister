// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! GTK4 user interface.
//!
//! The interface reads the library through [`source::LibrarySource`], so
//! it does not depend on the library store, the media pipeline or the
//! domain model; [`demo::DemoSource`] stands in for them under
//! `glister --demo`.

mod about;
mod albums;
mod background_settings;
mod collection_page;
mod column;
mod crop_mode;
mod date_dialog;
mod days;
pub mod demo;
pub mod device_source;
mod duplicates_page;
mod edit_card;
mod events_page;
mod export_dialog;
mod face_avatar;
mod faces_mode;
mod folder_import_page;
mod format;
mod frame_profile;
mod glass;
mod header;
mod header_actions;
mod hover_card;
mod hover_preview;
mod import_page;
mod item_facts;
pub mod layout;
mod library_settings;
mod main_window;
mod missing_original;
mod motion_photo;
mod name_chooser;
mod notifications;
mod people_pages;
pub mod people_source;
mod picture_view;
mod print;
mod red_eye_mode;
mod rescaling_settings;
mod screen_copy;
mod scrubber;
mod search_field;
mod selection;
mod selection_actions;
mod settings_page;
mod share;
mod shortcuts;
mod sidebar;
mod slideshow;
mod small_dialog;
pub mod source;
mod style;
pub mod thumbnails;
mod tile;
mod timeline_view;
mod trash;
mod undo;
mod video_player;
mod video_rescaling_settings;
mod viewer;
#[cfg(test)]
mod widget_tests;

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::{device_source::DeviceSource, people_source::PeopleSource, source::LibrarySource};

/// The application id, which the desktop entry and icon are named after.
pub const APPLICATION_ID: &str = "io.github.open_glister.glister";

/// The main window over `source`, with People when `people` is given and
/// the devices of `devices` in the sidebar, as [`run`] builds it, without
/// the stylesheet: for tests of the whole window over a real source.
pub fn build_window(
    app: &gtk::Application,
    source: Rc<dyn LibrarySource>,
    people: Option<Rc<dyn PeopleSource>>,
    devices: Option<Rc<dyn DeviceSource>>,
) -> gtk::ApplicationWindow {
    main_window::build(app, source, people, devices, None)
}

/// Run the application over `source` until its window closes, with
/// People when `people` is given and the devices `devices` makes
/// importable. `origin` is the profiling clock started when `main` was
/// entered.
pub fn run(
    source: Rc<dyn LibrarySource>,
    people: Option<Rc<dyn PeopleSource>>,
    devices: Option<Rc<dyn DeviceSource>>,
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
        let window =
            main_window::build(app, source.clone(), people.clone(), devices.clone(), origin);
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
