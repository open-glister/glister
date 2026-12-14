// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The frame of a small dialog, as GNOME's own: no title bar, the title
//! heading the content, and the buttons, side by side and equally wide,
//! ending it. The whole window moves it, as a title bar would.

use gtk::prelude::*;

/// Takes `window`'s title bar away, while it keeps its frame and shadow:
/// a hidden widget stands in its place.
pub fn no_title_bar(window: &gtk::Window) {
    let no_title_bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_title_bar.set_visible(false);
    window.set_titlebar(Some(&no_title_bar));
}

/// `window`'s title, to head its content.
pub fn heading(window: &gtk::Window) -> gtk::Label {
    let heading = gtk::Label::new(window.title().as_deref());
    heading.add_css_class("dialog-title");
    heading
}

/// A dialog's buttons in their row, the first on the left, side by side
/// and equally wide. Buttons hidden at first can be shown later: the row
/// shares its width among those shown.
pub fn buttons(buttons: &[&gtk::Button]) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_homogeneous(true);
    row.add_css_class("dialog-buttons");
    for button in buttons {
        row.append(*button);
    }
    row
}

/// Puts `body` in `window` between its title and `buttons`, the first on
/// the left ([`buttons`]).
pub fn frame(window: &gtk::Window, body: &impl IsA<gtk::Widget>, buttons: &[&gtk::Button]) {
    no_title_bar(window);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(24);
    content.set_margin_end(24);
    content.append(&heading(window));
    content.append(body);
    content.append(&self::buttons(buttons));
    content.add_css_class("small-dialog");
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&content));
    window.set_child(Some(&handle));
}
