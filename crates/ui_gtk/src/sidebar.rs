// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The sidebar: the library's views, devices, albums, tags, and people.
//! Photos, Favourites, Recently imported, No date, the Trash, the albums
//! and People work; the other rows are placeholders for what the plan puts
//! there. People shows only while it is on, and No date only while some
//! item has no date: it is a list of work to do, which is done when it is
//! empty, as Shotwell's "No Event".

use std::{cell::RefCell, rc::Rc};

use gtk::prelude::*;

use crate::source::{Album, AlbumId};

/// The sidebar's width.
pub const SIDEBAR_WIDTH: i32 = 210;

/// A row of the sidebar: a name, and a count once known.
struct Row {
    row: gtk::ListBoxRow,
    count: gtk::Label,
}

fn heading(list: &gtk::ListBox, title: &str, note: Option<&str>) -> gtk::ListBoxRow {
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
    row
}

/// A row named `name`, appended to `list`.
fn row(list: &gtk::ListBox, icon: &str, name: &str, enabled: bool) -> Row {
    let row = new_row(icon, name, enabled);
    list.append(&row.row);
    row
}

fn new_row(icon: &str, name: &str, enabled: bool) -> Row {
    let image = gtk::Image::from_icon_name(icon);
    let name = gtk::Label::new(Some(name));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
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
    Row { row, count }
}

/// The rows that lead somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Photos,
    Favourites,
    RecentlyImported,
    NoDate,
    Trash,
    Album(AlbumId),
    /// "New album": not a page, but what makes one.
    NewAlbum,
    People,
}

/// The sidebar, and the labels counting what the library holds.
pub struct Sidebar {
    pub widget: gtk::ScrolledWindow,
    list: gtk::ListBox,
    photos: Row,
    videos: gtk::Label,
    favourites: Row,
    recently_imported: Row,
    no_date: Row,
    trash: Row,
    /// One row per album, by name, above "New album".
    albums: RefCell<Vec<(AlbumId, gtk::ListBoxRow)>>,
    new_album: Row,
    people_heading: gtk::ListBoxRow,
    people: Row,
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
        let favourites = row(&list, "glister-heart-filled-symbolic", "Favourites", true);
        let videos = row(&list, "camera-video-symbolic", "Videos", false);
        row(&list, "drive-harddisk-symbolic", "Heavy videos", false);
        let recently_imported = row(
            &list,
            "document-open-recent-symbolic",
            "Recently imported",
            true,
        );
        let no_date = row(&list, "appointment-missed-symbolic", "No date", true);
        no_date.row.set_visible(false);
        let trash = row(&list, "user-trash-symbolic", "Trash", true);
        heading(&list, "Devices", None);
        row(&list, "phone-symbolic", "No device connected", false);
        heading(&list, "Albums", None);
        let new_album = row(&list, "list-add-symbolic", "New album", true);
        heading(&list, "Tags", None);
        row(&list, "user-bookmarks-symbolic", "No tags yet", false);
        let people_heading = heading(&list, "People", None);
        let people = row(&list, "avatar-default-symbolic", "People", true);
        people_heading.set_visible(false);
        people.row.set_visible(false);
        list.select_row(Some(&photos.row));

        let widget = gtk::ScrolledWindow::new();
        widget.add_css_class("sidebar");
        widget.set_hscrollbar_policy(gtk::PolicyType::Never);
        widget.set_size_request(SIDEBAR_WIDTH, -1);
        widget.set_child(Some(&list));
        Self {
            widget,
            list,
            photos,
            videos: videos.count,
            favourites,
            recently_imported,
            no_date,
            trash,
            albums: RefCell::default(),
            new_album,
            people_heading,
            people,
        }
    }

    /// Lists `albums`, in their order, in place of those listed. The
    /// window then marks where it is again ([`Self::select`]).
    pub fn set_albums(&self, albums: &[Album]) {
        for (_, row) in self.albums.take() {
            self.list.remove(&row);
        }
        let mut rows = Vec::with_capacity(albums.len());
        for album in albums {
            let row = new_row("folder-pictures-symbolic", &album.name, true).row;
            self.list.insert(&row, self.new_album.row.index());
            rows.push((album.id, row));
        }
        self.albums.replace(rows);
    }

    /// The row of `album`, if listed.
    fn album_row(&self, album: AlbumId) -> Option<gtk::ListBoxRow> {
        self.albums
            .borrow()
            .iter()
            .find(|(id, _)| *id == album)
            .map(|(_, row)| row.clone())
    }

    /// The "New album" row, which its popover points at.
    pub fn new_album_row(&self) -> gtk::Widget {
        self.new_album.row.clone().upcast()
    }

    /// Show how many photos and videos the library holds.
    pub fn set_counts(&self, photos: usize, videos: usize) {
        self.photos.count.set_label(&thousands(photos));
        self.videos.set_label(&thousands(videos));
    }

    /// Shows how many items are in the Trash, if any.
    pub fn set_trash_count(&self, count: usize) {
        self.trash.count.set_label(&if count > 0 {
            thousands(count)
        } else {
            String::new()
        });
    }

    /// Shows how many items have no date, or hides No date if none.
    pub fn set_no_date_count(&self, count: usize) {
        self.no_date.row.set_visible(count > 0);
        self.no_date.count.set_label(&thousands(count));
    }

    /// Shows People, with how many people are named, or hides it.
    pub fn set_people(&self, people: Option<usize>) {
        self.people_heading.set_visible(people.is_some());
        self.people.row.set_visible(people.is_some());
        // No count until someone is named.
        self.people.count.set_label(
            &people
                .filter(|&count| count > 0)
                .map(thousands)
                .unwrap_or_default(),
        );
    }

    /// Calls `activated` when a row that leads somewhere is chosen.
    pub fn connect_activated(self: &Rc<Self>, activated: impl Fn(Destination) + 'static) {
        let sidebar = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            let Some(sidebar) = sidebar.upgrade() else {
                return;
            };
            let album = sidebar
                .albums
                .borrow()
                .iter()
                .find(|(_, album_row)| album_row == row)
                .map(|(id, _)| *id);
            let destination = if *row == sidebar.photos.row {
                Destination::Photos
            } else if *row == sidebar.favourites.row {
                Destination::Favourites
            } else if *row == sidebar.recently_imported.row {
                Destination::RecentlyImported
            } else if *row == sidebar.no_date.row {
                Destination::NoDate
            } else if *row == sidebar.trash.row {
                Destination::Trash
            } else if let Some(album) = album {
                Destination::Album(album)
            } else if *row == sidebar.new_album.row {
                Destination::NewAlbum
            } else if *row == sidebar.people.row {
                Destination::People
            } else {
                return;
            };
            activated(destination);
        });
    }

    /// Marks where the window is.
    pub fn select(&self, destination: Option<Destination>) {
        let row = match destination {
            Some(Destination::Photos) => Some(self.photos.row.clone()),
            Some(Destination::Favourites) => Some(self.favourites.row.clone()),
            Some(Destination::RecentlyImported) => Some(self.recently_imported.row.clone()),
            Some(Destination::NoDate) => Some(self.no_date.row.clone()),
            Some(Destination::Trash) => Some(self.trash.row.clone()),
            Some(Destination::Album(album)) => self.album_row(album),
            Some(Destination::People) => Some(self.people.row.clone()),
            Some(Destination::NewAlbum) | None => None,
        };
        match row {
            Some(row) => self.list.select_row(Some(&row)),
            None => self.list.unselect_all(),
        }
    }
}

/// `value` with thousands separated by commas, as the mockups show.
pub(crate) fn thousands(value: usize) -> String {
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
