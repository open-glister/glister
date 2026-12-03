// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The sidebar: the library's views, devices, albums, tags, and people.
//! Only Photos works yet; the other rows are placeholders for what the
//! plan puts there.

use gtk::prelude::*;

/// The sidebar's width.
pub const SIDEBAR_WIDTH: i32 = 210;

/// A row of the sidebar: a name, and a count once known.
struct Row {
    row: gtk::ListBoxRow,
    count: gtk::Label,
}

fn heading(list: &gtk::ListBox, title: &str, note: Option<&str>) {
    let label = gtk::Label::new(Some(title));
    label.add_css_class("sidebar-heading");
    label.set_xalign(0.0);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&label);
    if let Some(note) = note {
        let note = gtk::Label::new(Some(note));
        note.add_css_class("sidebar-heading-note");
        content.append(&note);
    }
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row.set_activatable(false);
    row.set_selectable(false);
    row.set_can_focus(false);
    list.append(&row);
}

fn row(list: &gtk::ListBox, icon: &str, name: &str, enabled: bool) -> Row {
    let image = gtk::Image::from_icon_name(icon);
    let name = gtk::Label::new(Some(name));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    let count = gtk::Label::new(None);
    count.add_css_class("sidebar-count");
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&image);
    content.append(&name);
    content.append(&count);
    let row = gtk::ListBoxRow::new();
    row.add_css_class("sidebar-row");
    row.set_child(Some(&content));
    // Rows of views that do not exist yet show what will be there, but
    // cannot be chosen.
    row.set_sensitive(enabled);
    list.append(&row);
    Row { row, count }
}

/// The sidebar, and the labels counting what the library holds.
pub struct Sidebar {
    pub widget: gtk::ScrolledWindow,
    photos: gtk::Label,
    videos: gtk::Label,
}

impl Sidebar {
    /// A sidebar whose top `top_inset` pixels lie under the frosted
    /// header.
    pub fn new(top_inset: i32) -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("sidebar-list");
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_margin_top(top_inset);

        heading(&list, "Library", None);
        let photos = row(&list, "image-x-generic-symbolic", "Photos", true);
        row(&list, "x-office-calendar-symbolic", "Events", false);
        row(&list, "starred-symbolic", "Favourites", false);
        let videos = row(&list, "camera-video-symbolic", "Videos", false);
        row(&list, "drive-harddisk-symbolic", "Heavy videos", false);
        row(
            &list,
            "document-open-recent-symbolic",
            "Recently imported",
            false,
        );
        row(&list, "user-trash-symbolic", "Trash", false);
        heading(&list, "Devices", None);
        row(&list, "phone-symbolic", "No device connected", false);
        heading(&list, "Albums", None);
        row(&list, "list-add-symbolic", "New album", false);
        heading(&list, "Tags", None);
        row(&list, "user-bookmarks-symbolic", "No tags yet", false);
        heading(&list, "People", Some("later"));
        row(&list, "avatar-default-symbolic", "Faces", false);
        list.select_row(Some(&photos.row));

        let widget = gtk::ScrolledWindow::new();
        widget.add_css_class("sidebar");
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_size_request(SIDEBAR_WIDTH, -1);
        widget.set_child(Some(&list));
        Self {
            widget,
            photos: photos.count,
            videos: videos.count,
        }
    }

    /// Show how many photos and videos the library holds.
    pub fn set_counts(&self, photos: usize, videos: usize) {
        self.photos.set_label(&thousands(photos));
        self.videos.set_label(&thousands(videos));
    }
}

/// `value` with thousands separated by commas, as the mockups show.
fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::thousands;

    #[test]
    fn counts_group_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(49_718), "49,718");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
