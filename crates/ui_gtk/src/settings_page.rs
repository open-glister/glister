// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Settings: the library folder and whether its files are kept organised
//! (`library_settings`); whether videos play on hover; the viewer's
//! blurred fill; whether shared copies leave without their location,
//! whether exported copies carry no metadata, and whether they list tags; how heavy pictures are
//! shrunk (`rescaling_settings`) and heavy videos re-encoded
//! (`video_rescaling_settings`); how many processors background work
//! uses (`background_settings`); tag suggestions on or off; People on or off, the scan's progress,
//! and deleting every face data.

use std::{cell::RefCell, rc::Rc};

use gtk::{glib, prelude::*};

use crate::{
    background_settings::background_card,
    column::Column,
    library_settings::LibrarySettings,
    notifications::Notifications,
    people_pages::{PeopleContext, scan_text},
    people_source::ScanStatus,
    rescaling_settings::{RescalingCard, rescaling_card},
    source::{LibrarySource, LocalFuture},
    video_rescaling_settings::video_rescaling_card,
};

/// The widest the page is laid out, its margins included, in pixels.
const WIDTH: i32 = 640;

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

/// A warning in a card: an icon and `text`, in the theme's warning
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

fn heading(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("people-heading");
    label.set_xalign(0.0);
    label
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
    card.add_css_class("settings-card");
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
        "Suggest photos for tags",
        "Glister describes each photo locally, on this computer, in the background, so \
         that a tag can find the photos that look like its own. The first pass over a \
         large library takes a while. Turned off, what it described is kept.",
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
         application, leave without their GPS position and place names. Videos \
         are then left out of emails: Glister cannot remove their location. \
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

pub struct SettingsPage {
    pub widget: gtk::ScrolledWindow,
    switch: gtk::Switch,
    handler: RefCell<Option<glib::SignalHandlerId>>,
    status: gtk::Label,
    delete: gtk::Button,
    _library: Rc<LibrarySettings>,
    _rescaling: [RescalingCard; 2],
}

impl SettingsPage {
    /// `play` is told whether videos play on hover and `blurred` whether
    /// the viewer's fill is blurred, once read and on each change;
    /// `enabled` when People is turned on or off, or deleted; `rescaled`
    /// once how heavy pictures or videos are shrunk changed; `location`
    /// whether shared copies leave without their location, and
    /// `all_metadata` whether exported copies carry no metadata, once read
    /// and on each change; `suggestions` whether tag suggestions are on,
    /// likewise. Without `people`, the page has no People section.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        source: Rc<dyn LibrarySource>,
        people: Option<&Rc<PeopleContext>>,
        notifications: &Notifications,
        top_inset: i32,
        play: impl Fn(bool) + 'static,
        blurred: impl Fn(bool) + 'static,
        enabled: impl Fn(bool) + 'static,
        rescaled: impl Fn() + 'static,
        location: impl Fn(bool) + 'static,
        all_metadata: impl Fn(bool) + 'static,
        suggestions: impl Fn(bool) + 'static,
    ) -> Rc<Self> {
        let (row, switch) = switch_row("Recognise people");
        let status = gtk::Label::new(None);
        status.add_css_class("scan-status");
        status.set_xalign(0.0);
        status.set_wrap(true);
        let delete = gtk::Button::with_label("Delete all face data…");
        delete.add_css_class("destructive-action");
        delete.set_halign(gtk::Align::Start);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.add_css_class("settings-card");
        card.append(&row);
        card.append(&explanation(
            "Glister finds and groups faces locally, on this computer: no photo or face \
             ever leaves it.",
        ));
        card.append(&status);
        card.append(&delete);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.add_css_class("settings-page");
        content.set_margin_top(top_inset);
        content.set_size_request(560, -1);
        let library = LibrarySettings::new(Rc::clone(&source), notifications, heading("Library"));
        content.append(&library.widget);
        content.append(&heading("Browsing"));
        content.append(&browsing_card(&source, notifications, play));
        content.append(&heading("Viewer"));
        content.append(&viewer_card(&source, notifications, blurred));
        content.append(&heading("Export"));
        content.append(&location_card(&source, notifications, location));
        content.append(&metadata_card(&source, notifications, all_metadata));
        content.append(&export_card(&source, notifications));
        content.append(&heading("Rescaling"));
        let rescaled = Rc::new(rescaled);
        let rescaling = [
            rescaling_card(&source, notifications, {
                let rescaled = Rc::clone(&rescaled);
                move || rescaled()
            }),
            video_rescaling_card(&source, notifications, move || rescaled()),
        ];
        for card in &rescaling {
            content.append(&card.widget);
        }
        content.append(&heading("Background work"));
        content.append(&background_card(&source, notifications));
        content.append(&heading("Tag suggestions"));
        content.append(&suggestions_card(&source, notifications, suggestions));
        if people.is_some() {
            content.append(&heading("People"));
            content.append(&card);
        }
        let widget = gtk::ScrolledWindow::new();
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_child(Some(&Column::new(&content, WIDTH)));
        widget.add_css_class("people-view");

        let page = Rc::new(Self {
            widget,
            switch,
            handler: RefCell::default(),
            status,
            delete,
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
