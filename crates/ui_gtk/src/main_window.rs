// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The main window: the sidebar and the timeline, with the frosted header
//! floating over their top.

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::{
    glass::{GlassFrame, Pane},
    header::{DEFAULT_STYLE, HEADER_HEIGHT, Header},
    scrubber::YearScrubber,
    sidebar::Sidebar,
    source::{LibrarySource, MediaKind},
    timeline_view::TimelineView,
};

/// Space between the header and the first row beneath it.
const HEADER_CLEARANCE: f32 = 8.0;

/// The date bubble's corner radius, as its CSS draws it.
const BUBBLE_RADIUS: f32 = 8.0;

const DEFAULT_WIDTH: i32 = 1400;
const DEFAULT_HEIGHT: i32 = 900;

pub fn build(
    app: &gtk::Application,
    source: Rc<dyn LibrarySource>,
    origin: Option<glister_profiler::ProfileScope>,
) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::new(app);
    window.set_title(Some("Glister"));
    window.set_default_size(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    // The frosted header inside the content is the title bar. An empty,
    // hidden titlebar widget keeps GTK's client-side frame (shadow,
    // rounded corners, resize edges) without a title bar of its own.
    let no_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_titlebar.set_visible(false);
    window.set_titlebar(Some(&no_titlebar));

    let top_inset = HEADER_HEIGHT as f32 + HEADER_CLEARANCE;
    let view = TimelineView::new(source.clone(), top_inset, origin);
    view.set_style(DEFAULT_STYLE);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_child(Some(&view));
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    // The year scrubber stands in for the scrollbar.
    scroller.set_vscrollbar_policy(gtk::PolicyType::External);
    scroller.set_hexpand(true);

    let bubble = gtk::Label::new(None);
    bubble.add_css_class("date-bubble");
    let scrubber = YearScrubber::new(&view, &scroller.vadjustment(), &bubble, top_inset);
    let sidebar = Sidebar::new(HEADER_HEIGHT + HEADER_CLEARANCE as i32);

    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    content.append(&sidebar.widget);
    content.append(&scroller);
    content.append(&scrubber);

    let header = Header::new("Photos");
    let frame = GlassFrame::new(&content);
    frame.add_pane(&header.widget, Pane::Frosted { corner_radius: 0.0 });
    frame.add_pane(
        &bubble,
        Pane::Frosted {
            corner_radius: BUBBLE_RADIUS,
        },
    );
    window.set_child(Some(&frame));

    for (style, button) in &header.styles {
        let view = view.clone();
        let style = *style;
        button.connect_toggled(move |button| {
            if button.is_active() {
                view.set_style(style);
            }
        });
    }
    let view_for_size = view.clone();
    header.tile_size.connect_value_changed(move |scale| {
        view_for_size.set_tile_size(scale.value() as f32);
    });
    let sidebar_widget = sidebar.widget.clone();
    header.sidebar_toggle.connect_toggled(move |toggle| {
        sidebar_widget.set_visible(toggle.is_active());
    });

    // The timeline arrives from the source's own threads; the window is
    // up meanwhile. It arrives again whenever it changes.
    glib::spawn_future_local(async move {
        loop {
            let items = match source.timeline().await {
                Ok(items) => items,
                Err(error) => {
                    let message = gtk::Label::new(Some(&error));
                    message.set_wrap(true);
                    message.set_margin_top(top_inset as i32);
                    scroller.set_child(Some(&message));
                    scrubber.set_visible(false);
                    break;
                }
            };
            let videos = items
                .iter()
                .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
                .count();
            sidebar.set_counts(items.len() - videos, videos);
            let count = items.len();
            view.set_items(items);
            glister_profiler::profile_mark!(origin, "timeline: {count} items received");
        }
    });
    window
}
