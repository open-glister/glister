// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The frosted header floating over the top of the window: the sidebar
//! toggle, a back button, the view's title, the view's own controls (the
//! thumbnail style and size for timelines), changes waiting to be stored,
//! the main menu, and the desktop's own window buttons. It is also the
//! handle that moves the window.

use gtk::prelude::*;

use crate::{layout::TileStyle, timeline_view::DEFAULT_TILE_SIZE};

/// The header's height.
pub const HEADER_HEIGHT: i32 = 50;

/// The tile sizes the slider spans, and its steps.
const TILE_SIZE_MIN: f64 = 72.0;
const TILE_SIZE_MAX: f64 = 360.0;
const TILE_SIZE_STEP: f64 = 24.0;

/// The style the timeline opens with, as in mockup A.
pub const DEFAULT_STYLE: TileStyle = TileStyle::Mosaic;

pub struct Header {
    pub widget: gtk::WindowHandle,
    pub sidebar_toggle: gtk::ToggleButton,
    pub back: gtk::Button,
    pub title: gtk::Label,
    /// The page's own controls.
    pub actions: gtk::Box,
    /// The style and size of timeline thumbnails.
    pub timeline_controls: gtk::Box,
    /// Spins while changes wait to be stored.
    pub pending: gtk::Spinner,
    pub menu: gtk::MenuButton,
    /// The style buttons, one per style.
    pub styles: Vec<(TileStyle, gtk::ToggleButton)>,
    pub tile_size: gtk::Scale,
}

/// The desktop's window buttons for one side of the header, following
/// its decoration layout; hidden when that side has none.
pub fn window_controls(side: gtk::PackType) -> gtk::WindowControls {
    let controls = gtk::WindowControls::new(side);
    controls.set_valign(gtk::Align::Center);
    controls
        .bind_property("empty", &controls, "visible")
        .invert_boolean()
        .sync_create()
        .build();
    controls
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(tooltip));
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);
    button
}

/// A flat button showing the generic picture icon at `pixel_size`.
fn picture_button(pixel_size: i32, tooltip: &str) -> gtk::Button {
    let image = gtk::Image::from_icon_name("image-x-generic-symbolic");
    image.set_pixel_size(pixel_size);
    let button = icon_button("image-x-generic-symbolic", tooltip);
    button.set_child(Some(&image));
    button
}

impl Header {
    pub fn new(title: &str) -> Self {
        let sidebar_toggle = gtk::ToggleButton::new();
        sidebar_toggle.set_icon_name("sidebar-show-symbolic");
        sidebar_toggle.set_tooltip_text(Some("Sidebar"));
        sidebar_toggle.set_active(true);
        sidebar_toggle.add_css_class("flat");
        sidebar_toggle.set_valign(gtk::Align::Center);

        let back = icon_button("go-previous-symbolic", "Back");
        back.set_visible(false);

        let title = gtk::Label::new(Some(title));
        title.add_css_class("header-title");
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let switch = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        switch.add_css_class("linked");
        switch.add_css_class("style-switch");
        switch.set_valign(gtk::Align::Center);
        let mut styles: Vec<(TileStyle, gtk::ToggleButton)> = Vec::new();
        for (style, label, tooltip) in [
            (TileStyle::Square, "Square", "Square crop"),
            (TileStyle::Whole, "Whole", "Whole picture"),
            (TileStyle::Mosaic, "Mosaic", "Mosaic"),
        ] {
            let button = gtk::ToggleButton::with_label(label);
            button.set_tooltip_text(Some(tooltip));
            if let Some((_, first)) = styles.first() {
                button.set_group(Some(first));
            }
            button.set_active(style == DEFAULT_STYLE);
            switch.append(&button);
            styles.push((style, button));
        }

        let tile_size = gtk::Scale::with_range(
            gtk::Orientation::Horizontal,
            TILE_SIZE_MIN,
            TILE_SIZE_MAX,
            TILE_SIZE_STEP,
        );
        tile_size.set_value(f64::from(DEFAULT_TILE_SIZE));
        tile_size.set_draw_value(false);
        tile_size.set_size_request(140, -1);
        tile_size.set_valign(gtk::Align::Center);
        tile_size.set_tooltip_text(Some("Thumbnail size"));
        // A small and a large picture, as in other photo apps, frame the slider.
        let smaller = picture_button(12, "Smaller thumbnails");
        let larger = picture_button(18, "Larger thumbnails");
        for (button, step) in [(&smaller, -TILE_SIZE_STEP), (&larger, TILE_SIZE_STEP)] {
            let scale = tile_size.clone();
            button.connect_clicked(move |_| scale.set_value(scale.value() + step));
        }
        let size = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        size.append(&smaller);
        size.append(&tile_size);
        size.append(&larger);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let timeline_controls = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        timeline_controls.append(&switch);
        timeline_controls.append(&size);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let pending = gtk::Spinner::new();
        pending.set_tooltip_text(Some("Storing changes"));
        pending.set_visible(false);

        let menu_model = gtk::gio::Menu::new();
        menu_model.append(Some("Settings"), Some("win.settings"));
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("open-menu-symbolic");
        menu.set_tooltip_text(Some("Main menu"));
        menu.set_menu_model(Some(&menu_model));
        menu.add_css_class("flat");
        menu.set_valign(gtk::Align::Center);

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bar.add_css_class("glass-header");
        bar.set_height_request(HEADER_HEIGHT);
        bar.append(&window_controls(gtk::PackType::Start));
        bar.append(&sidebar_toggle);
        bar.append(&back);
        bar.append(&title);
        bar.append(&spacer);
        bar.append(&pending);
        bar.append(&actions);
        bar.append(&timeline_controls);
        bar.append(&menu);
        bar.append(&window_controls(gtk::PackType::End));

        let widget = gtk::WindowHandle::new();
        widget.set_child(Some(&bar));
        widget.set_valign(gtk::Align::Start);
        Self {
            widget,
            sidebar_toggle,
            back,
            title,
            actions,
            timeline_controls,
            pending,
            menu,
            styles,
            tile_size,
        }
    }
}
