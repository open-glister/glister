// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! GTK4 user interface.
//!
//! The interface reads the library through [`source::LibrarySource`], so
//! it does not depend on the library store, the media pipeline or the
//! domain model; [`demo::DemoSource`] stands in for them under
//! `glister --demo`.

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
mod map_view;
mod missing_original;
mod motion_photo;
mod name_chooser;
mod nearby;
mod notifications;
mod people_pages;
pub mod people_source;
mod photo_map;
mod picture_view;
mod place_dialog;
mod print;
mod red_eye_mode;
mod rescaling_settings;
mod screen_copy;
mod scrubber;
mod search_field;
mod selection;
mod selection_actions;
mod settings_window;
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
mod trim_strip;
mod undo;
mod video_player;
mod video_rescaling_settings;
mod viewer;
#[cfg(test)]
mod widget_tests;
mod window_card;
mod world_map;

use std::rc::Rc;

use gtk::{gio, glib, prelude::*};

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

/// For a launch that found the library open in another process: brings
/// up that Glister's window, as any second launch does. When no window
/// answers (the library is open in a command such as `--people-scan`, or
/// a Glister still closing), says why and fails.
pub fn activate_running() -> glib::ExitCode {
    // A launcher only: it never becomes the primary instance, so it cannot
    // take the activation of a Glister whose window is still to come.
    let launcher = gtk::Application::builder()
        .application_id(APPLICATION_ID)
        .flags(gio::ApplicationFlags::IS_LAUNCHER)
        .build();
    // Fails when no instance is registered to answer.
    if launcher.register(None::<&gio::Cancellable>).is_ok() {
        return launcher.run_with_args::<&str>(&[]);
    }
    eprintln!("glister: another Glister has this library open");
    alert(
        "This library is in use",
        "Another Glister has it open, without a window. Try again once it has finished.",
    );
    glib::ExitCode::FAILURE
}

/// Shows `message` and `detail` in an alert of their own, without a
/// window, until dismissed: for a launch that cannot open the library.
pub fn alert(message: &str, detail: &str) {
    // Never the primary instance: the Glister that is is left alone.
    let app = gtk::Application::builder()
        .application_id(APPLICATION_ID)
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let (message, detail) = (message.to_owned(), detail.to_owned());
    app.connect_activate(move |app| {
        let hold = app.hold();
        gtk::AlertDialog::builder()
            .message(message.as_str())
            .detail(detail.as_str())
            .build()
            .choose(None::<&gtk::Window>, None::<&gio::Cancellable>, move |_| {
                drop(hold);
            });
    });
    app.run_with_args::<&str>(&[]);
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
