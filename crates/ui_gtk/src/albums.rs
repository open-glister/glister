// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the album and tag actions ask and say: a name for a new or renamed
//! album or tag, the confirmation before one is deleted, and what a change
//! applied to.
//! The main window does the changes (`main_window`).

use std::rc::Rc;

use gtk::{glib, prelude::*};

use crate::{
    format,
    source::{LocalFuture, MediaKind, TimelineItem},
};

/// Asks for a name in a popover under `anchor`, starting from `name`, the
/// field showing `placeholder` while empty. `confirm` labels the button;
/// `on_name` gets the name, trimmed, once confirmed with the button or
/// Enter.
pub fn ask_name(
    anchor: &impl IsA<gtk::Widget>,
    name: &str,
    placeholder: &str,
    confirm: &str,
    on_name: impl Fn(String) + 'static,
) {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.set_text(name);
    entry.set_hexpand(true);
    let button = gtk::Button::with_label(confirm);
    button.add_css_class("suggested-action");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.set_size_request(280, -1);
    content.append(&entry);
    content.append(&button);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&content));
    popover.set_parent(anchor);
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        // After GTK is done closing it.
        glib::idle_add_local_once(move || popover.unparent());
    });

    let named = |entry: &gtk::Entry| entry.text().trim().to_owned();
    button.set_sensitive(!named(&entry).is_empty());
    let sensitive = button.clone();
    entry.connect_changed(move |entry| sensitive.set_sensitive(!named(entry).is_empty()));
    let on_name = Rc::new(on_name);
    let confirmed = {
        let (entry, popover) = (entry.clone(), popover.clone());
        move || {
            let name = named(&entry);
            if name.is_empty() {
                return;
            }
            popover.popdown();
            on_name(name);
        }
    };
    let confirmed = Rc::new(confirmed);
    let on_click = Rc::clone(&confirmed);
    button.connect_clicked(move |_| on_click());
    entry.connect_activate(move |_| confirmed());
    popover.popup();
    entry.grab_focus();
}

/// Asks whether to delete the album `name`, over `parent`; completes with
/// the answer. Its pictures stay in the library, and the question says so,
/// and that the album itself is lost.
pub fn confirm_delete(parent: Option<gtk::Window>, name: &str) -> LocalFuture<bool> {
    let dialog = gtk::AlertDialog::builder()
        .message(format!("Delete the album “{name}”?"))
        .detail(
            "No photo or video is deleted: they stay in your library and in their other \
             albums. Only the album itself is lost.",
        )
        .buttons(["Cancel", "Delete"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// Asks whether to delete the tag `name` and the tags under it, which
/// `count` items have, over `parent`; completes with the answer. The
/// question says the pictures stay, and that the tags themselves are lost.
pub fn confirm_delete_tag(
    parent: Option<gtk::Window>,
    name: &str,
    count: u32,
) -> LocalFuture<bool> {
    let dialog = gtk::AlertDialog::builder()
        .message(format!("Delete the tag “{name}”?"))
        .detail(format!(
            "No photo or video is deleted: only the tag itself is lost, and the tags under \
             it. Photos and videos with it, or with a tag under it: {count}."
        ))
        .buttons(["Cancel", "Delete"])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();
    Box::pin(async move { dialog.choose_future(parent.as_ref()).await == Ok(1) })
}

/// What `items` are, in a sentence: "3 photos", "2 photos and 1 video".
pub fn items_text(items: &[TimelineItem]) -> String {
    let videos = items
        .iter()
        .filter(|item| matches!(item.kind, MediaKind::Video { .. }))
        .count();
    format::photos_and_videos((items.len() - videos) as u32, videos as u32)
}
