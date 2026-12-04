// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! What the viewer shows in place of a picture whose original is missing,
//! moved or deleted outside Glister: a centred message with the file's
//! name and the folder it was expected in, both selectable to copy. The
//! item stays in the library; nothing here changes it.

use std::path::Path;

use gtk::prelude::*;

pub struct MissingOriginal {
    /// The message, to lay over the picture; hidden unless shown.
    pub widget: gtk::Box,
    name: gtk::Label,
    folder: gtk::Label,
}

/// A line of the message that can be selected and copied, without taking
/// the focus: the viewer's arrow keys keep moving through the items.
fn selectable_line(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.add_css_class(class);
    label.set_selectable(true);
    label.set_focusable(false);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_max_width_chars(60);
    label.set_justify(gtk::Justification::Center);
    label
}

impl Default for MissingOriginal {
    fn default() -> Self {
        let icon = gtk::Image::from_icon_name("image-missing-symbolic");
        let title = gtk::Label::new(Some("Original file not found"));
        title.add_css_class("viewer-message-title");
        let name = selectable_line("viewer-message-name");
        let folder = selectable_line("viewer-message-folder");
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.add_css_class("viewer-message");
        widget.set_halign(gtk::Align::Center);
        widget.set_valign(gtk::Align::Center);
        widget.set_margin_start(24);
        widget.set_margin_end(24);
        widget.append(&icon);
        widget.append(&title);
        widget.append(&name);
        widget.append(&folder);
        widget.set_visible(false);
        Self {
            widget,
            name,
            folder,
        }
    }
}

impl MissingOriginal {
    /// Says the original expected at `path` is missing, or hides the
    /// message for `None`.
    pub fn show(&self, path: Option<&Path>) {
        if let Some(path) = path {
            let text = |part: Option<&std::ffi::OsStr>| {
                part.map(|part| part.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            self.name.set_label(&text(path.file_name()));
            self.folder
                .set_label(&text(path.parent().map(Path::as_os_str)));
        }
        self.widget.set_visible(path.is_some());
    }
}
