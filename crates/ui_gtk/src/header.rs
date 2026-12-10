// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The frosted header floating over the top of the window. At the left,
//! the sidebar toggle, a back button and the view's title; centred, the
//! view's actions ([`HeaderActions`]: the selection count, a person's or a
//! group's corrections); at the right, the view's controls (Photos or
//! Faces, the thumbnail style and size, the viewer's ⓘ toggle), the search
//! field ([`SearchField`]), changes waiting to be stored, the main menu
//! and the desktop's window buttons. It is also the handle that
//! moves the window.
//!
//! Two of a timeline's controls are options, off until the user turns
//! them on, and remembered: the pictures' tags and their places, shown
//! over the thumbnails.
//!
//! The view's controls and actions are as tall as the toggle groups; only
//! the elements at the left and the menu and window buttons keep their own
//! size. When the window narrows, the view's controls stay in sight: the
//! actions fold into their "More actions" menu first, then the title
//! shortens; at the narrowest, the search field leaves a button or nothing.

use gtk::prelude::*;

use crate::{
    header_actions::HeaderActions,
    layout::TileStyle,
    search_field::SearchField,
    shortcuts::{self, Command},
    source::Turn,
    timeline_view::DEFAULT_TILE_SIZE,
};

/// The header's height.
pub const HEADER_HEIGHT: i32 = 56;

/// The tile sizes the slider spans, and its steps.
pub const TILE_SIZE_MIN: f64 = 72.0;
const TILE_SIZE_MAX: f64 = 360.0;
pub(crate) const TILE_SIZE_STEP: f64 = 24.0;

/// The style the timeline opens with, as in mockup A.
pub const DEFAULT_STYLE: TileStyle = TileStyle::Mosaic;

pub struct Header {
    pub widget: gtk::WindowHandle,
    pub sidebar_toggle: gtk::ToggleButton,
    pub back: gtk::Button,
    pub title: gtk::Label,
    /// The page's actions, centred.
    pub actions: HeaderActions,
    /// The page's controls, at the right ([`set_view_controls`]).
    pub view_controls: gtk::Box,
    /// The style and size of timeline thumbnails; the size alone sizes
    /// the faces of a grid of faces.
    pub timeline_controls: gtk::Box,
    /// The style switch and the two options after it, shown with a
    /// timeline.
    pub style_switch: gtk::Box,
    /// Shows the pictures' tags over their thumbnails.
    pub show_tags: gtk::ToggleButton,
    /// Shows the pictures' places over their thumbnails.
    pub show_places: gtk::ToggleButton,
    /// Searches the library (Ctrl+F); its results show as a page.
    pub search: SearchField,
    /// Spins while changes wait to be stored.
    pub pending: gtk::Spinner,
    /// The style buttons, one per style.
    pub styles: Vec<(TileStyle, gtk::ToggleButton)>,
    pub tile_size: gtk::Scale,
    /// The main menu, which F10 opens.
    pub menu: gtk::MenuButton,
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

/// The right-hand slot for a view's controls, as tall as the toggle
/// groups. It goes first in [`bar`]'s `end`.
pub fn view_controls() -> gtk::Box {
    let slot = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    slot.add_css_class("view-controls");
    slot.set_valign(gtk::Align::Center);
    slot
}

/// Shows `controls`, in order, in `slot` in place of the previous ones.
pub fn set_view_controls(slot: &gtk::Box, controls: &[gtk::Widget]) {
    while let Some(child) = slot.first_child() {
        slot.remove(&child);
    }
    for control in controls {
        slot.append(control);
    }
}

/// A header: `start` at the left, `center` centred while there is room,
/// `end` at the right. The centre gives way first, then the start side (the
/// title shortens); `end` holds what must stay in sight.
pub fn bar(
    start: &[&gtk::Widget],
    center: &HeaderActions,
    end: &[&gtk::Widget],
) -> gtk::WindowHandle {
    let side = |widgets: &[&gtk::Widget]| {
        let side = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        for widget in widgets {
            side.append(*widget);
        }
        side
    };
    let bar = gtk::CenterBox::new();
    bar.add_css_class("glass-header");
    bar.set_height_request(HEADER_HEIGHT);
    bar.set_shrink_center_last(false);
    bar.set_start_widget(Some(&side(start)));
    center.set_margin_start(10);
    center.set_margin_end(10);
    bar.set_center_widget(Some(center));
    bar.set_end_widget(Some(&side(end)));
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&bar));
    handle.set_valign(gtk::Align::Start);
    handle
}

/// Names an icon-only control: `text` is both the tooltip the pointer
/// shows and the label a screen reader reads, so the two cannot drift.
pub fn set_icon_label(control: &impl IsA<gtk::Widget>, text: &str) {
    let control = control.as_ref();
    control.set_tooltip_text(Some(text));
    control.update_property(&[gtk::accessible::Property::Label(text)]);
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon);
    set_icon_label(&button, tooltip);
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);
    button
}

/// The two buttons that rotate photos a quarter turn, left then right,
/// and the one that crops and straightens a photo, centred just before
/// the faces and the heart: the selection's act on the selected photos
/// ([`crate::selection_actions`]), the viewer's on the picture shown. They
/// never take the focus from the pictures.
#[derive(Clone)]
pub struct RotateButtons {
    pub widget: gtk::Box,
    pub left: gtk::Button,
    pub right: gtk::Button,
    /// Opens the crop mode on one photo.
    pub crop: gtk::Button,
}

impl Default for RotateButtons {
    fn default() -> Self {
        let button = |icon: &str, text: &str, command: Command| {
            let button = icon_button(icon, &shortcuts::with_key(text, command));
            button.set_focus_on_click(false);
            button
        };
        let left = button(
            "object-rotate-left-symbolic",
            "Rotate left",
            Command::RotateLeft,
        );
        let right = button(
            "object-rotate-right-symbolic",
            "Rotate right",
            Command::RotateRight,
        );
        let crop = icon_button("glister-crop-symbolic", "Crop and straighten");
        crop.set_focus_on_click(false);
        let widget = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        widget.set_valign(gtk::Align::Center);
        widget.append(&left);
        widget.append(&right);
        widget.append(&crop);
        Self {
            widget,
            left,
            right,
            crop,
        }
    }
}

impl RotateButtons {
    /// Whether there is something to rotate.
    pub fn set_sensitive(&self, sensitive: bool) {
        self.left.set_sensitive(sensitive);
        self.right.set_sensitive(sensitive);
    }

    /// Calls `crop` when the crop button is clicked.
    pub fn connect_crop(&self, crop: impl Fn() + 'static) {
        self.crop.connect_clicked(move |_| crop());
    }

    /// Calls `rotate` with the way a button clicked turns.
    pub fn connect_clicked(&self, rotate: impl Fn(Turn) + 'static) {
        let rotate = std::rc::Rc::new(rotate);
        for (button, turn) in [(&self.left, Turn::Left), (&self.right, Turn::Right)] {
            let rotate = std::rc::Rc::clone(&rotate);
            button.connect_clicked(move |_| rotate(turn));
        }
    }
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
        set_icon_label(&sidebar_toggle, "Sidebar");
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
        tile_size.set_size_request(100, -1);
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

        let option = |icon: &str, tooltip: &str| {
            let toggle = gtk::ToggleButton::new();
            toggle.set_icon_name(icon);
            set_icon_label(&toggle, tooltip);
            toggle.add_css_class("flat");
            toggle.set_valign(gtk::Align::Center);
            toggle
        };
        // The icons the info card gives a picture's tags and its place.
        let show_tags = option("user-bookmarks-symbolic", "Show tags on the pictures");
        let show_places = option("mark-location-symbolic", "Show places on the pictures");
        let options = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        options.append(&show_tags);
        options.append(&show_places);
        let style_switch = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        style_switch.append(&switch);
        style_switch.append(&options);

        let timeline_controls = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        timeline_controls.append(&style_switch);
        timeline_controls.append(&size);
        let actions = HeaderActions::default();
        let view_controls = view_controls();
        set_view_controls(&view_controls, &[timeline_controls.clone().upcast()]);
        // The search field brings its own space before it, so it sits with
        // the view's controls: it leaves no space when it gives way.
        let search = SearchField::default();
        let controls_and_search = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        controls_and_search.append(&view_controls);
        controls_and_search.append(&search);
        let pending = gtk::Spinner::new();
        pending.set_tooltip_text(Some("Storing changes"));
        pending.set_visible(false);

        let menu_model = gtk::gio::Menu::new();
        for (label, action, command) in [
            (
                "Import from Folder…",
                "win.import-folder",
                Some(Command::ImportFolder),
            ),
            ("Import from Shotwell…", "win.import-shotwell", None),
            ("Settings", "win.settings", Some(Command::Settings)),
            (
                "Keyboard Shortcuts",
                "win.shortcuts",
                Some(Command::ShowShortcuts),
            ),
            ("About Glister", "win.about", None),
        ] {
            let item = gtk::gio::MenuItem::new(Some(label), Some(action));
            if let Some(accel) = command.and_then(shortcuts::accel) {
                item.set_attribute_value("accel", Some(&accel.to_variant()));
            }
            menu_model.append_item(&item);
        }
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("open-menu-symbolic");
        set_icon_label(&menu, "Main menu");
        menu.set_menu_model(Some(&menu_model));
        menu.add_css_class("flat");
        menu.set_valign(gtk::Align::Center);

        let widget = bar(
            &[
                window_controls(gtk::PackType::Start).upcast_ref(),
                sidebar_toggle.upcast_ref(),
                back.upcast_ref(),
                title.upcast_ref(),
            ],
            &actions,
            &[
                controls_and_search.upcast_ref(),
                pending.upcast_ref(),
                menu.upcast_ref(),
                window_controls(gtk::PackType::End).upcast_ref(),
            ],
        );
        Self {
            widget,
            sidebar_toggle,
            back,
            title,
            actions,
            view_controls,
            timeline_controls,
            style_switch,
            show_tags,
            show_places,
            search,
            pending,
            styles,
            tile_size,
            menu,
        }
    }
}
