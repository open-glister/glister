// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The Settings window, over the main window, one tab at a time, as
//! Sustain's: its tabs, icon above name, are its title bar.
//!
//! - **Library**: the library folder and whether its files are kept
//!   organised (`library_settings`); how many processors background work
//!   uses (`background_settings`).
//! - **Browsing**: whether videos play on hover; the viewer's blurred
//!   fill; how much of the world the map of a picture's place shows.
//! - **Export**: whether shared copies leave without their location,
//!   whether exported copies carry no metadata, and whether they list
//!   tags.
//! - **Heavy files**: how heavy pictures are shrunk (`rescaling_settings`)
//!   and heavy videos re-encoded (`video_rescaling_settings`).
//! - **Recognition**: tag suggestions on or off; People on or off, the
//!   scan's progress, and deleting every face data.
//! - **About**: Glister's version and licence, and the credit the licences
//!   of the data it ships ask for (`docs/places.md`).
//!
//! The window is made once, with the main window, and only hidden when
//! closed: its settings tell the main window their values as soon as they
//! are read.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::{gio, glib, prelude::*};

use crate::{
    APPLICATION_ID,
    background_settings::background_card,
    library_settings::LibrarySettings,
    notifications::Notifications,
    people_pages::{PeopleContext, scan_text},
    people_source::ScanStatus,
    rescaling_settings::{RescalingCard, rescaling_card},
    source::{LibrarySource, LocalFuture, PlaceMap},
    video_rescaling_settings::video_rescaling_card,
};

/// The window's width, in pixels: every tab is laid out for it.
const WIDTH: i32 = 600;

/// The size of the icon above each tab's name.
const TAB_ICON_SIZE: i32 = 32;

/// The size of Glister's icon in About.
const APP_ICON_SIZE: i32 = 96;

const WEBSITE: &str = "https://open-glister.github.io/glister/";
const ISSUES: &str = "https://github.com/open-glister/glister/issues";

/// Glister's licence notice, then the credit of the place names, which
/// CC BY 4.0 asks for wherever the place index is distributed.
const WARRANTY: &str = "Glister is free software: you can redistribute it and/or modify it \
under the terms of the GNU General Public License as published by the Free Software \
Foundation, either version 3 of the License, or (at your option) any later version. It is \
distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the \
implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.";
const PLACES_CREDIT: &str = "Place names: <a href=\"https://www.geonames.org/\">GeoNames</a>, \
licensed under <a href=\"https://creativecommons.org/licenses/by/4.0/\">CC BY 4.0</a>. \
Reduced to names, regions and countries and converted to Glister's index.";

/// A tab of the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Library,
    Browsing,
    Export,
    HeavyFiles,
    Recognition,
    About,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Library,
        Tab::Browsing,
        Tab::Export,
        Tab::HeavyFiles,
        Tab::Recognition,
        Tab::About,
    ];

    fn name(self) -> &'static str {
        match self {
            Tab::Library => "library",
            Tab::Browsing => "browsing",
            Tab::Export => "export",
            Tab::HeavyFiles => "heavy-files",
            Tab::Recognition => "recognition",
            Tab::About => "about",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Library => "Library",
            Tab::Browsing => "Browsing",
            Tab::Export => "Export",
            Tab::HeavyFiles => "Heavy files",
            Tab::Recognition => "Recognition",
            Tab::About => "About",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::Library => "folder-pictures-symbolic",
            Tab::Browsing => "view-grid-symbolic",
            Tab::Export => crate::share::SHARE_ICON,
            Tab::HeavyFiles => "drive-harddisk-symbolic",
            Tab::Recognition => "auth-face-symbolic",
            Tab::About => "help-about-symbolic",
        }
    }
}

/// A card's row: a title and its switch.
fn switch_row(title: &str) -> (gtk::Box, gtk::Switch) {
    let label = gtk::Label::new(Some(title));
    label.add_css_class("settings-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    switch.update_property(&[gtk::accessible::Property::Label(title)]);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&label);
    row.append(&switch);
    (row, switch)
}

/// A warning in a setting: an icon and `text`, in the theme's warning
/// colour.
pub(crate) fn warning(text: &str) -> gtk::Box {
    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    icon.set_valign(gtk::Align::Start);
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_hexpand(true);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("settings-warning");
    row.append(&icon);
    row.append(&label);
    row
}

fn explanation(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("card-subtitle");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

/// A section of a tab: its heading `title` above `settings`, laid flat
/// on the window as Sustain's are, with no card around them.
pub(crate) fn section(title: &str, settings: &[&gtk::Widget]) -> gtk::Box {
    let heading = gtk::Label::new(Some(title));
    heading.add_css_class("people-heading");
    heading.set_xalign(0.0);
    let section = gtk::Box::new(gtk::Orientation::Vertical, 16);
    section.append(&heading);
    for setting in settings {
        section.append(*setting);
    }
    section
}

/// `told`, shared between the tabs: see [`forward`].
fn shared(told: impl Fn(bool) + 'static) -> Rc<dyn Fn(bool)> {
    Rc::new(told)
}

/// A closure telling `told`, for a card.
fn forward(told: &Rc<dyn Fn(bool)>) -> impl Fn(bool) + 'static {
    let told = Rc::clone(told);
    move |on| told(on)
}

/// The window's title bar: a button per tab, icon above name, one shown
/// at a time, and a button that closes the window. Empty room in it
/// moves the window.
fn tab_strip(
    stack: &gtk::Stack,
    window: &gtk::Window,
) -> (gtk::Widget, Vec<(Tab, gtk::ToggleButton)>) {
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    buttons.set_halign(gtk::Align::Center);
    let mut tabs: Vec<(Tab, gtk::ToggleButton)> = Vec::new();
    for tab in Tab::ALL {
        let icon = gtk::Image::from_icon_name(tab.icon());
        icon.set_pixel_size(TAB_ICON_SIZE);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.set_halign(gtk::Align::Center);
        // Centred in the tab, so its room is as much above as below.
        content.set_valign(gtk::Align::Center);
        content.append(&icon);
        content.append(&gtk::Label::new(Some(tab.label())));
        let button = gtk::ToggleButton::new();
        button.add_css_class("flat");
        button.add_css_class("settings-tab");
        button.set_focus_on_click(false);
        button.set_child(Some(&content));
        if let Some((_, first)) = tabs.first() {
            button.set_group(Some(first));
        }
        let stack = stack.downgrade();
        button.connect_toggled(move |button| {
            if button.is_active()
                && let Some(stack) = stack.upgrade()
            {
                stack.set_visible_child_name(tab.name());
            }
        });
        buttons.append(&button);
        tabs.push((tab, button));
    }
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    crate::header::set_icon_label(&close, "Close");
    close.add_css_class("flat");
    close.add_css_class("circular");
    close.set_valign(gtk::Align::Center);
    close.set_margin_end(8);
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    let strip = gtk::CenterBox::new();
    strip.add_css_class("titlebar");
    strip.add_css_class("settings-tabs");
    strip.set_center_widget(Some(&buttons));
    strip.set_end_widget(Some(&close));
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&strip));
    (handle.upcast(), tabs)
}

/// A centred, wrapped line of About, dimmed unless `plain`.
fn about_line(text: &str, plain: bool) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_justify(gtk::Justification::Center);
    label.set_wrap(true);
    label.set_max_width_chars(60);
    if !plain {
        label.add_css_class("card-subtitle");
    }
    label
}

/// Opens `url` in the default browser, over the window `button` is in.
fn open_url(button: &gtk::Button, url: &'static str) {
    let parent = button.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(parent.as_ref(), None::<&gio::Cancellable>, |_| {});
}

/// The About tab: Glister's icon, name, version and licence, the way to its
/// website and to report a problem, then, in a card, the licence notice and
/// the credit of the place names.
fn about() -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(16);
    let icon = gtk::Image::from_icon_name(APPLICATION_ID);
    icon.set_pixel_size(APP_ICON_SIZE);
    content.append(&icon);
    let name = gtk::Label::new(Some("Glister"));
    name.add_css_class("about-name");
    content.append(&name);
    content.append(&about_line("A photo and video library for Linux.", true));
    let details = gtk::Box::new(gtk::Orientation::Vertical, 2);
    details.set_margin_top(8);
    for line in [
        format!("Version {}", env!("CARGO_PKG_VERSION")),
        "Licensed under GPL-3.0-or-later".to_owned(),
        "© 2026 AnnoyingTechnology".to_owned(),
    ] {
        details.append(&about_line(&line, false));
    }
    content.append(&details);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    actions.set_halign(gtk::Align::Center);
    actions.set_homogeneous(true);
    actions.set_margin_top(12);
    for (label, url) in [("Website", WEBSITE), ("Report a problem", ISSUES)] {
        let button = gtk::Button::with_label(label);
        button.set_tooltip_text(Some(url));
        button.connect_clicked(move |button| open_url(button, url));
        actions.append(&button);
    }
    content.append(&actions);
    // The legal text, apart in its own card.
    let legal = gtk::Box::new(gtk::Orientation::Vertical, 8);
    legal.add_css_class("settings-card");
    legal.set_margin_top(16);
    legal.append(&about_line(WARRANTY, false));
    let credit = about_line(PLACES_CREDIT, false);
    credit.set_use_markup(true);
    legal.append(&credit);
    content.append(&legal);
    content
}

/// A card with one switch for a setting the library keeps: `read` gives
/// its value (`unread` while it cannot be read), `store` stores a new one,
/// and `changed` is told the value once read and each time it changes.
/// The switch moves once the value is stored.
fn setting_card(
    title: &str,
    text: &str,
    read: LocalFuture<Result<bool, String>>,
    unread: bool,
    store: impl Fn(bool) -> LocalFuture<Result<(), String>> + 'static,
    notifications: &Notifications,
    changed: impl Fn(bool) + 'static,
) -> gtk::Box {
    let (row, switch) = switch_row(title);
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.append(&row);
    card.append(&explanation(text));
    let changed = Rc::new(changed);
    let handler = Rc::new(RefCell::new(None::<glib::SignalHandlerId>));
    let show = {
        let (switch, handler) = (switch.clone(), Rc::clone(&handler));
        move |on: bool| {
            if let Some(handler) = handler.borrow().as_ref() {
                switch.block_signal(handler);
                switch.set_active(on);
                switch.set_state(on);
                switch.unblock_signal(handler);
            }
        }
    };
    let notifications = notifications.clone();
    let on_change = Rc::clone(&changed);
    let show_stored = show.clone();
    handler.replace(Some(switch.connect_state_set(move |switch, on| {
        let stored = store(on);
        let (switch, changed, show, notifications) = (
            switch.clone(),
            Rc::clone(&on_change),
            show_stored.clone(),
            notifications.clone(),
        );
        switch.set_sensitive(false);
        glib::spawn_future_local(async move {
            let result = stored.await;
            switch.set_sensitive(true);
            match result {
                Ok(()) => {
                    show(on);
                    changed(on);
                }
                Err(error) => {
                    show(!on);
                    notifications.show(&error);
                }
            }
        });
        // The switch moves once the setting is stored.
        glib::Propagation::Stop
    })));
    glib::spawn_future_local(async move {
        let on = read.await.unwrap_or(unread);
        show(on);
        changed(on);
    });
    card
}

/// The tag suggestions card; `suggestions` is told whether they are on,
/// once read and each time it changes.
fn suggestions_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    suggestions: impl Fn(bool) + 'static,
) -> gtk::Box {
    let store = Rc::clone(source);
    setting_card(
        "Suggest photos and videos for tags",
        "Glister describes each photo and video locally, on this computer, in the \
         background, so that a tag can find those that look like its own. The first pass \
         over a large library takes a while. Turned off, what it described is kept.",
        source.tag_suggestions_enabled(),
        false,
        move |on| store.set_tag_suggestions_enabled(on),
        notifications,
        suggestions,
    )
}

/// The browsing card: whether a video plays in its tile while the pointer
/// rests on it; `play` is told its value once read, and each time it
/// changes.
fn browsing_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    play: impl Fn(bool) + 'static,
) -> gtk::Box {
    let source = Rc::clone(source);
    setting_card(
        "Play videos on hover",
        "A video plays in its thumbnail, without sound, once the pointer rests \
         on it. Off, thumbnails stay still.",
        source.play_videos_on_hover(),
        // Unread, videos play, as in a new library.
        true,
        move |on| {
            glister_profiler::profile!(
                "settings: videos on hover {}",
                if on { "on" } else { "off" }
            );
            source.set_play_videos_on_hover(on)
        },
        notifications,
        play,
    )
}

/// The viewer's card: the blurred fill around pictures; `blurred` is told
/// its value once read, and each time it changes.
fn viewer_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    blurred: impl Fn(bool) + 'static,
) -> gtk::Box {
    let source = Rc::clone(source);
    setting_card(
        "Blurred background around pictures",
        "Fills the space around a picture with the picture itself, blurred. \
         Off, the space is plain.",
        source.viewer_blurred_fill(),
        // Unread, the fill stays on, as in a new library.
        true,
        move |on| source.set_viewer_blurred_fill(on),
        notifications,
        blurred,
    )
}

/// What Settings calls the choices of [`PlaceMap::ALL`], in that order.
const PLACE_MAPS: [&str; 4] = [
    "The whole world",
    "3,000 km across",
    "2,000 km across",
    "1,000 km across",
];

/// The places card: how much of the world the map among a picture's
/// facts shows, in a list; `shown` is told the choice once read, and each
/// time it changes. A choice shows at once, and the list goes back to
/// the one before if it cannot be stored.
fn place_map_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    shown: impl Fn(PlaceMap) + 'static,
) -> gtk::Box {
    const TITLE: &str = "Map of a picture's place";
    let position = |map: PlaceMap| {
        PlaceMap::ALL
            .iter()
            .position(|choice| *choice == map)
            .unwrap_or(0) as u32
    };
    let label = gtk::Label::new(Some(TITLE));
    label.add_css_class("settings-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let choices = gtk::DropDown::from_strings(&PLACE_MAPS);
    choices.set_valign(gtk::Align::Center);
    choices.update_property(&[gtk::accessible::Property::Label(TITLE)]);
    choices.set_sensitive(false);
    let card = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    card.append(&label);
    card.append(&choices);

    let read = source.place_map();
    let (source, notifications) = (Rc::clone(source), notifications.clone());
    glib::spawn_future_local(async move {
        // Unread, the whole world, as in a new library.
        let map = read.await.unwrap_or_default();
        choices.set_selected(position(map));
        choices.set_sensitive(true);
        shown(map);
        let (stored, shown) = (Rc::new(Cell::new(map)), Rc::new(shown));
        choices.connect_selected_notify(move |choices| {
            let Some(&map) = PlaceMap::ALL.get(choices.selected() as usize) else {
                return;
            };
            if map == stored.get() {
                return;
            }
            glister_profiler::profile!("settings: map of a place {map:?}");
            let previous = stored.replace(map);
            shown(map);
            let write = source.set_place_map(map);
            let (choices, stored) = (choices.downgrade(), Rc::clone(&stored));
            let (shown, notifications) = (Rc::clone(&shown), notifications.clone());
            glib::spawn_future_local(async move {
                if let Err(error) = write.await {
                    notifications.show(&error);
                    // Back to what the library holds.
                    stored.set(previous);
                    shown(previous);
                    if let Some(choices) = choices.upgrade() {
                        choices.set_selected(position(previous));
                    }
                }
            });
        });
    });
    card
}

/// The location card: whether exported copies, and those sent by e-mail
/// or opened in another application, leave without their location;
/// `changed` is told its value once read, and each time it changes.
fn location_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    changed: impl Fn(bool) + 'static,
) -> gtk::Box {
    let source = Rc::clone(source);
    setting_card(
        "Remove location",
        "Exported copies, and pictures sent by email or opened in another \
         application, leave without their GPS position and place names. \
         Copying, dragging and the wallpaper keep it.",
        source.remove_location(),
        // Unread, the location stays out, as in a new library.
        true,
        move |on| {
            glister_profiler::profile!(
                "settings: remove location {}",
                if on { "on" } else { "off" }
            );
            source.set_remove_location(on)
        },
        notifications,
        changed,
    )
}

/// The metadata card: whether exported copies carry no metadata at all;
/// `changed` is told its value once read, and each time it changes.
fn metadata_card(
    source: &Rc<dyn LibrarySource>,
    notifications: &Notifications,
    changed: impl Fn(bool) + 'static,
) -> gtk::Box {
    let source = Rc::clone(source);
    setting_card(
        "Remove all metadata from exported copies",
        "Exported copies carry no location, date, camera, title, comment nor tags. \
         Off, they keep them, the location as set above.",
        source.remove_all_metadata(),
        // Unread, copies keep their metadata, as in a new library.
        false,
        move |on| {
            glister_profiler::profile!(
                "settings: remove all metadata {}",
                if on { "on" } else { "off" }
            );
            source.set_remove_all_metadata(on)
        },
        notifications,
        changed,
    )
}

/// The export card: whether exported copies list their pictures' tags.
fn export_card(source: &Rc<dyn LibrarySource>, notifications: &Notifications) -> gtk::Box {
    let source = Rc::clone(source);
    setting_card(
        "Include tags in exported copies",
        "Copies list their picture's tags as keywords, which other applications \
         and sites can read. Off, copies carry no tags.",
        source.export_tags(),
        // Unread, tags stay out, as in a new library.
        false,
        move |on| {
            glister_profiler::profile!(
                "settings: tags in exported copies {}",
                if on { "on" } else { "off" }
            );
            source.set_export_tags(on)
        },
        notifications,
        |_| {},
    )
}

pub struct SettingsWindow {
    window: gtk::Window,
    /// Each tab's button, which shows it.
    tabs: Vec<(Tab, gtk::ToggleButton)>,
    switch: gtk::Switch,
    handler: RefCell<Option<glib::SignalHandlerId>>,
    status: gtk::Label,
    delete: gtk::Button,
    /// Each tab's scroller: a tab shows whole up to the main window's
    /// height, and scrolls beyond.
    scrollers: Vec<gtk::ScrolledWindow>,
    _library: Rc<LibrarySettings>,
    _rescaling: [RescalingCard; 2],
}

impl SettingsWindow {
    /// The window, over `parent`, hidden until [`Self::present`]. `play` is told whether videos play on hover and `blurred` whether
    /// the viewer's fill is blurred, once read and on each change;
    /// `enabled` when People is turned on or off, or deleted; `rescaled`
    /// once how heavy pictures or videos are shrunk changed; `location`
    /// whether shared copies leave without their location, and
    /// `all_metadata` whether exported copies carry no metadata, once read
    /// and on each change; `suggestions` whether tag suggestions are on,
    /// likewise; `place_map` how much of the world the map of a picture's
    /// place shows, likewise. Without `people`, Recognition has no People
    /// card.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        parent: &gtk::Window,
        source: Rc<dyn LibrarySource>,
        people: Option<&Rc<PeopleContext>>,
        notifications: &Notifications,
        play: impl Fn(bool) + 'static,
        blurred: impl Fn(bool) + 'static,
        enabled: impl Fn(bool) + 'static,
        rescaled: impl Fn() + 'static,
        location: impl Fn(bool) + 'static,
        all_metadata: impl Fn(bool) + 'static,
        suggestions: impl Fn(bool) + 'static,
        place_map: impl Fn(PlaceMap) + 'static,
    ) -> Rc<Self> {
        // Each told once, from its tab: shared so that the loop over the
        // tabs can hand them over.
        let (play, blurred, location, all_metadata, suggestions) = (
            shared(play),
            shared(blurred),
            shared(location),
            shared(all_metadata),
            shared(suggestions),
        );
        // Told from the one tab that has its card.
        let mut place_map = Some(place_map);
        let (row, switch) = switch_row("Recognise people");
        let status = gtk::Label::new(None);
        status.add_css_class("scan-status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        let delete = gtk::Button::with_label("Delete all face data…");
        delete.add_css_class("destructive-action");
        delete.set_halign(gtk::Align::Start);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.append(&row);
        card.append(&explanation(
            "Glister finds and groups faces locally, on this computer: no photo or face \
             ever leaves it.",
        ));
        card.append(&status);
        card.append(&delete);

        let library = LibrarySettings::new(Rc::clone(&source), notifications);
        let rescaled = Rc::new(rescaled);
        let rescaling = [
            rescaling_card(&source, notifications, {
                let rescaled = Rc::clone(&rescaled);
                move || rescaled()
            }),
            video_rescaling_card(&source, notifications, move || rescaled()),
        ];
        let stack = gtk::Stack::new();
        // Each tab as tall as its content, the width the window's own.
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        let mut scrollers = Vec::new();
        for tab in Tab::ALL {
            let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
            content.add_css_class("settings-page");
            match tab {
                Tab::Library => {
                    content.append(&library.widget);
                    content.append(&section(
                        "Background work",
                        &[background_card(&source, notifications).upcast_ref()],
                    ));
                }
                Tab::Browsing => {
                    content.append(&section(
                        "Thumbnails",
                        &[browsing_card(&source, notifications, forward(&play)).upcast_ref()],
                    ));
                    content.append(&section(
                        "Viewer",
                        &[viewer_card(&source, notifications, forward(&blurred)).upcast_ref()],
                    ));
                    if let Some(place_map) = place_map.take() {
                        content.append(&section(
                            "Places",
                            &[place_map_card(&source, notifications, place_map).upcast_ref()],
                        ));
                    }
                }
                Tab::Export => {
                    content.append(&section(
                        "Export",
                        &[
                            location_card(&source, notifications, forward(&location)).upcast_ref(),
                            metadata_card(&source, notifications, forward(&all_metadata))
                                .upcast_ref(),
                            export_card(&source, notifications).upcast_ref(),
                        ],
                    ));
                }
                Tab::HeavyFiles => {
                    let cards: Vec<&gtk::Widget> = rescaling
                        .iter()
                        .map(|card| card.widget.upcast_ref())
                        .collect();
                    content.append(&section("Rescaling", &cards));
                }
                Tab::Recognition => {
                    content.append(&section(
                        "Tag suggestions",
                        &[
                            suggestions_card(&source, notifications, forward(&suggestions))
                                .upcast_ref(),
                        ],
                    ));
                    if people.is_some() {
                        content.append(&section("People", &[card.upcast_ref()]));
                    }
                }
                Tab::About => content.append(&about()),
            }
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
            scroller.set_propagate_natural_height(true);
            scroller.set_child(Some(&content));
            stack.add_named(&scroller, Some(tab.name()));
            scrollers.push(scroller);
        }
        let window = gtk::Window::builder()
            .title("Settings")
            .transient_for(parent)
            .modal(true)
            .resizable(false)
            .hide_on_close(true)
            .destroy_with_parent(true)
            .build();
        window.add_css_class("settings-window");
        let (strip, tabs) = tab_strip(&stack, &window);
        window.set_titlebar(Some(&strip));
        // The width is the window's, whichever tab shows.
        stack.set_size_request(WIDTH, -1);
        window.set_child(Some(&stack));
        let keys = gtk::ShortcutController::new();
        keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("Escape"),
            Some(gtk::NamedAction::new("window.close")),
        ));
        window.add_controller(keys);

        let page = Rc::new(Self {
            window,
            tabs,
            switch,
            handler: RefCell::default(),
            status,
            delete,
            scrollers,
            _library: library,
            _rescaling: rescaling,
        });
        let Some(context) = people else {
            return page;
        };
        let enabled = Rc::new(enabled);
        let weak_context = Rc::downgrade(context);
        let weak_page = Rc::downgrade(&page);
        let on_switch = Rc::clone(&enabled);
        let handler = page.switch.connect_state_set(move |switch, on| {
            let (Some(context), Some(page)) = (weak_context.upgrade(), weak_page.upgrade()) else {
                return glib::Propagation::Stop;
            };
            glister_profiler::profile!("people: turned {}", if on { "on" } else { "off" });
            let stored = context.source.set_enabled(on);
            let switch = switch.clone();
            let enabled = Rc::clone(&on_switch);
            switch.set_sensitive(false);
            glib::spawn_future_local(async move {
                let result = stored.await;
                switch.set_sensitive(true);
                match result {
                    Ok(()) => {
                        page.set_enabled(on);
                        context.notifications.show(if on {
                            "People is on. Glister looks for faces on this computer."
                        } else {
                            "People is off. What it found is kept until deleted."
                        });
                        enabled(on);
                    }
                    Err(error) => {
                        page.set_enabled(!on);
                        context.notifications.show(&error);
                    }
                }
            });
            // The switch moves once the setting is stored.
            glib::Propagation::Stop
        });
        page.handler.replace(Some(handler));

        let weak_context = Rc::downgrade(context);
        let weak_page = Rc::downgrade(&page);
        page.delete.connect_clicked(move |button| {
            let (Some(context), Some(page)) = (weak_context.upgrade(), weak_page.upgrade()) else {
                return;
            };
            let dialog = gtk::AlertDialog::builder()
                .message("Delete all face data?")
                .detail(
                    "Every face, name and correction is deleted from this computer, and \
                     People is turned off. This cannot be undone.",
                )
                .buttons(["Cancel", "Delete"])
                .cancel_button(0)
                .default_button(0)
                .modal(true)
                .build();
            let parent = button.root().and_downcast::<gtk::Window>();
            let enabled = Rc::clone(&enabled);
            glib::spawn_future_local(async move {
                if dialog.choose_future(parent.as_ref()).await != Ok(1) {
                    return;
                }
                glister_profiler::profile!("people: delete all requested");
                page.delete.set_sensitive(false);
                let result = context.source.delete_all().await;
                page.delete.set_sensitive(true);
                match result {
                    Ok(()) => {
                        page.set_enabled(false);
                        context
                            .notifications
                            .show("All face data deleted. People is off.");
                        enabled(false);
                    }
                    Err(error) => {
                        context.notifications.show(&error);
                        // Part of it may be done: People off, as the
                        // library says.
                        if let Ok(on) = context.source.enabled().await {
                            page.set_enabled(on);
                            enabled(on);
                        }
                    }
                }
            });
        });
        page
    }

    /// Shows the window on `tab`.
    pub fn present(&self, tab: Tab) {
        glister_profiler::profile!("settings: shown on {}", tab.name());
        if let Some((_, button)) = self.tabs.iter().find(|(known, _)| *known == tab) {
            button.set_active(true);
        }
        // As tall as the tab's content, up to the main window's height.
        if let (Some(parent), Some(strip)) = (self.window.transient_for(), self.window.titlebar()) {
            let (_, strip_height, _, _) = strip.measure(gtk::Orientation::Vertical, -1);
            let tallest = parent.height() - strip_height;
            if tallest > 0 {
                for scroller in &self.scrollers {
                    scroller.set_max_content_height(tallest);
                }
            }
        }
        self.window.present();
    }

    /// Shows People as on or off, without turning it on or off.
    pub fn set_enabled(&self, on: bool) {
        if let Some(handler) = self.handler.borrow().as_ref() {
            self.switch.block_signal(handler);
            self.switch.set_active(on);
            self.switch.set_state(on);
            self.switch.unblock_signal(handler);
        }
        self.status.set_visible(on);
    }

    pub fn set_status(&self, context: &PeopleContext) {
        let status = context.source.scan_status();
        let text = scan_text(&status).unwrap_or_else(|| {
            if status == ScanStatus::Off {
                "The face scan has not started yet.".to_owned()
            } else {
                "Every photo is scanned, locally: nothing leaves this computer.".to_owned()
            }
        });
        self.status.set_label(&text);
    }
}
