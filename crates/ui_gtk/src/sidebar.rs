// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The sidebar: the library's views, devices, people, albums and tags.
//! Photos, Events, Favourites, On this day, Recently imported, No date,
//! Hidden, the Trash, the devices connected, People, the albums and the tags
//! work; the other rows are placeholders for what the plan puts there. The
//! tags show as a tree, always open, each indented under the tag it sits
//! in, as Shotwell's and digiKam's. People shows only while it is on, and No date
//! only while some item has no date: it is a list of work to do, which is
//! done when it is empty, as Shotwell's "No Event". On this day shows only
//! on days with something from earlier years: an empty row would invite a
//! click to nothing every other day. Hidden shows only while something is
//! hidden. A folder shows under Recently imported while it is read or
//! imported: the way back to its page.
//! Smart albums, which save a search, sit among the albums by name, with an
//! icon of their own.
//! Files dragged from another application may be dropped on an album or a
//! tag: the window imports them into it. A smart album takes none.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use gtk::{gdk, prelude::*};

use crate::{
    device_source::{Device, DeviceId, DeviceKind},
    source::{Album, AlbumId, Tag, TagId},
};

/// The sidebar's width.
pub const SIDEBAR_WIDTH: i32 = 210;

/// How far a tag is indented under the one it sits in.
const TAG_INDENT: i32 = 14;

/// A row of the sidebar: a name, and a count once known.
struct Row {
    row: gtk::ListBoxRow,
    name: gtk::Label,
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
    Row { row, name, count }
}

/// The green badge that turns on a row while its files are copied, as in
/// Sustain while a CD is ripped.
fn transfer_badge() -> gtk::Image {
    let badge = gtk::Image::from_icon_name("view-refresh-symbolic");
    badge.set_pixel_size(12);
    badge.add_css_class("sidebar-transfer-badge");
    badge.set_tooltip_text(Some("Importing"));
    badge.set_valign(gtk::Align::Center);
    badge
}

/// Told the device whose eject button is clicked.
type Ejected = Box<dyn Fn(DeviceId)>;

/// Told the album or the tag files were dropped on, and the files.
type Dropped = Box<dyn Fn(Destination, &gdk::FileList)>;

/// The rows that lead somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Photos,
    /// Every event, and each event's photos.
    Events,
    Favourites,
    /// Every video.
    Videos,
    /// The items captured on today's month and day in earlier years.
    OnThisDay,
    RecentlyImported,
    /// The folder being read or imported.
    FolderImport,
    NoDate,
    /// The photos worth shrinking, largest first.
    HeavyPictures,
    /// The videos worth re-encoding, largest first.
    HeavyVideos,
    /// The items whose original is missing.
    Missing,
    /// The groups of copies of one picture.
    Duplicates,
    /// The items the user hid.
    Hidden,
    Trash,
    Album(AlbumId),
    /// "New album": not a page, but what makes one.
    NewAlbum,
    Tag(TagId),
    People,
    /// A device connected, to import from.
    Device(DeviceId),
}

/// The sidebar, and the labels counting what the library holds.
pub struct Sidebar {
    pub widget: gtk::ScrolledWindow,
    list: gtk::ListBox,
    photos: Row,
    events: Row,
    videos: Row,
    favourites: Row,
    on_this_day: Row,
    recently_imported: Row,
    /// The folder being read or imported, under Recently imported: shows
    /// only then, as the way back to it.
    folder_import: Row,
    no_date: Row,
    heavy_pictures: Row,
    heavy_videos: Row,
    missing: Row,
    duplicates: Row,
    hidden: Row,
    trash: Row,
    /// One row per device connected, above "No device connected", which
    /// shows only without them, with its badge while it is imported.
    devices: RefCell<Vec<(DeviceId, gtk::ListBoxRow, gtk::Image)>>,
    no_device: Row,
    /// The device imported from, if any.
    importing: Cell<Option<DeviceId>>,
    /// Told the device whose eject button is clicked.
    eject: Rc<RefCell<Option<Ejected>>>,
    /// Told the album or the tag files were dropped on.
    dropped: Rc<RefCell<Option<Dropped>>>,
    /// One row per album, by name, above "New album".
    albums: RefCell<Vec<(AlbumId, gtk::ListBoxRow)>>,
    new_album: Row,
    /// One row per tag, as a tree, at the end.
    tags: RefCell<Vec<(TagId, gtk::ListBoxRow)>>,
    /// Says there are none, while there are none.
    no_tags: gtk::ListBoxRow,
    people_heading: gtk::ListBoxRow,
    people: Row,
}

impl Sidebar {
    /// A sidebar whose top `top_inset` pixels lie under the frosted
    /// header.
    pub fn new(top_inset: i32) -> Self {
        let list = gtk::ListBox::new();
        list.add_css_class("sidebar-list");
        list.update_property(&[gtk::accessible::Property::Label("Sidebar")]);
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_margin_top(top_inset);

        heading(&list, "Library", None);
        let photos = row(&list, "image-x-generic-symbolic", "Photos", true);
        let events = row(&list, "x-office-calendar-symbolic", "Events", true);
        let favourites = row(&list, "glister-heart-filled-symbolic", "Favourites", true);
        let on_this_day = row(
            &list,
            "preferences-system-time-symbolic",
            "On this day",
            true,
        );
        on_this_day.row.set_visible(false);
        let videos = row(&list, "camera-video-symbolic", "Videos", true);
        let heavy_pictures = row(&list, "drive-harddisk-symbolic", "Heavy pictures", true);
        heavy_pictures.row.set_visible(false);
        let heavy_videos = row(&list, "drive-harddisk-symbolic", "Heavy videos", true);
        heavy_videos.row.set_visible(false);
        let recently_imported = row(
            &list,
            "document-open-recent-symbolic",
            "Recently imported",
            true,
        );
        let folder_import = row(&list, "folder-symbolic", "", true);
        if let Some(content) = folder_import.row.child().and_downcast::<gtk::Box>() {
            content.append(&transfer_badge());
        }
        folder_import.row.set_visible(false);
        let no_date = row(&list, "appointment-missed-symbolic", "No date", true);
        no_date.row.set_visible(false);
        let missing = row(&list, "image-missing-symbolic", "Missing files", true);
        missing.row.set_visible(false);
        let duplicates = row(&list, "edit-copy-symbolic", "Duplicates", true);
        duplicates.row.set_visible(false);
        let hidden = row(&list, "view-conceal-symbolic", "Hidden", true);
        hidden.row.set_visible(false);
        let trash = row(&list, "user-trash-symbolic", "Trash", true);
        heading(&list, "Devices", None);
        let no_device = row(&list, "phone-symbolic", "No device connected", false);
        let people_heading = heading(&list, "People", None);
        let people = row(&list, "avatar-default-symbolic", "People", true);
        people_heading.set_visible(false);
        people.row.set_visible(false);
        heading(&list, "Albums", None);
        let new_album = row(&list, "list-add-symbolic", "New album", true);
        heading(&list, "Tags", None);
        let no_tags = row(&list, "user-bookmarks-symbolic", "No tags yet", false).row;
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
            events,
            videos,
            favourites,
            on_this_day,
            recently_imported,
            folder_import,
            no_date,
            heavy_pictures,
            heavy_videos,
            missing,
            duplicates,
            hidden,
            trash,
            devices: RefCell::default(),
            no_device,
            importing: Cell::default(),
            eject: Rc::default(),
            dropped: Rc::default(),
            albums: RefCell::default(),
            new_album,
            tags: RefCell::default(),
            no_tags,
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
            let icon = if album.query.is_some() {
                "folder-saved-search-symbolic"
            } else {
                "folder-pictures-symbolic"
            };
            let row = new_row(icon, &album.name, true).row;
            // A smart album takes nothing by hand.
            if album.query.is_none() {
                self.take_files(&row, Destination::Album(album.id));
            }
            self.list.insert(&row, self.new_album.row.index());
            rows.push((album.id, row));
        }
        self.albums.replace(rows);
    }

    /// Lists `devices`, in their order, in place of those listed. The
    /// window then marks where it is again ([`Self::select`]).
    pub fn set_devices(&self, devices: &[Device]) {
        for (_, row, _) in self.devices.take() {
            self.list.remove(&row);
        }
        let mut rows = Vec::with_capacity(devices.len());
        for device in devices {
            let icon = match device.kind {
                DeviceKind::Phone => "phone-symbolic",
                DeviceKind::Camera => "camera-photo-symbolic",
                DeviceKind::Drive => "drive-removable-media-symbolic",
            };
            let row = new_row(icon, &device.name, true).row;
            row.set_tooltip_text(Some(&format!("Import from {}", device.name)));
            let badge = transfer_badge();
            badge.set_visible(self.importing.get() == Some(device.id));
            // A button of its own: a click ejects, without opening the
            // device as a click on its row does.
            let eject = gtk::Button::from_icon_name("media-eject-symbolic");
            eject.add_css_class("flat");
            eject.add_css_class("sidebar-eject");
            eject.set_tooltip_text(Some(&format!("Eject {}", device.name)));
            eject.set_valign(gtk::Align::Center);
            let (ejected, id) = (Rc::clone(&self.eject), device.id);
            eject.connect_clicked(move |_| {
                if let Some(ejected) = ejected.borrow().as_ref() {
                    ejected(id);
                }
            });
            if let Some(content) = row.child().and_downcast::<gtk::Box>() {
                content.append(&badge);
                content.append(&eject);
            }
            self.list.insert(&row, self.no_device.row.index());
            rows.push((device.id, row, badge));
        }
        self.no_device.row.set_visible(rows.is_empty());
        self.devices.replace(rows);
    }

    /// Shows the badge of `device` while it is imported, and none without.
    pub fn set_importing(&self, device: Option<DeviceId>) {
        self.importing.set(device);
        for (id, _, badge) in self.devices.borrow().iter() {
            badge.set_visible(Some(*id) == device);
        }
    }

    /// Shows the row of the folder named `name` while it is read or
    /// imported, and none without.
    pub fn set_folder_import(&self, name: Option<&str>) {
        let row = &self.folder_import;
        row.row.set_visible(name.is_some());
        if let Some(name) = name {
            row.name.set_label(name);
            row.row.set_tooltip_text(Some(&format!("Importing {name}")));
        }
    }

    /// Lets files dragged from another application be dropped on `row`,
    /// which leads to `destination`. A drag that started in Glister holds
    /// library originals or copies of them: refused, as on the window.
    fn take_files(&self, row: &gtk::ListBoxRow, destination: Destination) {
        let files = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        files.connect_accept(|_, drop| {
            drop.drag().is_none() && drop.formats().contains_type(gdk::FileList::static_type())
        });
        let dropped = Rc::clone(&self.dropped);
        files.connect_drop(move |_, files, _, _| {
            match (dropped.borrow().as_ref(), files.get::<gdk::FileList>()) {
                (Some(dropped), Ok(files)) => {
                    dropped(destination, &files);
                    true
                }
                _ => false,
            }
        });
        row.add_controller(files);
    }

    /// `dropped` is told the album or the tag files from another
    /// application were dropped on, and the files.
    pub fn connect_files_dropped(&self, dropped: impl Fn(Destination, &gdk::FileList) + 'static) {
        self.dropped.replace(Some(Box::new(dropped)));
    }

    /// `ejected` is told the device whose eject button is clicked.
    pub fn connect_eject(&self, ejected: impl Fn(DeviceId) + 'static) {
        self.eject.replace(Some(Box::new(ejected)));
    }

    /// Lists `tags`, a tree with each after its parent, in place of those
    /// listed: each indented under its parent, with how many items have
    /// it. The window then marks where it is again ([`Self::select`]).
    pub fn set_tags(&self, tags: &[Tag]) {
        for (_, row) in self.tags.take() {
            self.list.remove(&row);
        }
        let mut depths: HashMap<TagId, i32> = HashMap::new();
        let mut rows = Vec::with_capacity(tags.len());
        for tag in tags {
            let depth = tag
                .parent
                .and_then(|parent| depths.get(&parent))
                .map_or(0, |depth| depth + 1);
            depths.insert(tag.id, depth);
            let row = new_row("user-bookmarks-symbolic", &tag.name, true);
            row.row.add_css_class("sidebar-tag");
            if let Some(content) = row.row.child() {
                content.set_margin_start(depth * TAG_INDENT);
            }
            if tag.count > 0 {
                row.count.set_label(&thousands(tag.count as usize));
            }
            self.take_files(&row.row, Destination::Tag(tag.id));
            self.list.append(&row.row);
            rows.push((tag.id, row.row));
        }
        self.no_tags.set_visible(tags.is_empty());
        self.tags.replace(rows);
    }

    /// The row of `tag`, if listed.
    fn tag_row(&self, tag: TagId) -> Option<gtk::ListBoxRow> {
        self.tags
            .borrow()
            .iter()
            .find(|(id, _)| *id == tag)
            .map(|(_, row)| row.clone())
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
        self.videos.count.set_label(&thousands(videos));
    }

    /// Shows how many events the library lists, if any.
    pub fn set_events_count(&self, count: usize) {
        self.events.count.set_label(&if count > 0 {
            thousands(count)
        } else {
            String::new()
        });
    }

    /// Shows how many items are in the Trash, if any.
    pub fn set_trash_count(&self, count: usize) {
        self.trash.count.set_label(&if count > 0 {
            thousands(count)
        } else {
            String::new()
        });
    }

    /// Shows how many items were captured on this day in earlier years, or
    /// hides On this day if none.
    pub fn set_on_this_day_count(&self, count: usize) {
        self.on_this_day.row.set_visible(count > 0);
        self.on_this_day.count.set_label(&thousands(count));
    }

    /// Shows how many items have no date, or hides No date if none.
    pub fn set_no_date_count(&self, count: usize) {
        self.no_date.row.set_visible(count > 0);
        self.no_date.count.set_label(&thousands(count));
    }

    /// Shows how many photos are worth shrinking, or hides Heavy pictures
    /// if none.
    pub fn set_heavy_pictures_count(&self, count: usize) {
        self.heavy_pictures.row.set_visible(count > 0);
        self.heavy_pictures.count.set_label(&thousands(count));
    }

    /// Shows how many videos are worth re-encoding, or hides Heavy videos
    /// if none.
    pub fn set_heavy_videos_count(&self, count: usize) {
        self.heavy_videos.row.set_visible(count > 0);
        self.heavy_videos.count.set_label(&thousands(count));
    }

    /// Shows how many items have lost their original, or hides Missing
    /// files if none.
    pub fn set_missing_count(&self, count: usize) {
        self.missing.row.set_visible(count > 0);
        self.missing.count.set_label(&thousands(count));
    }

    /// Shows how many groups of copies there are, or hides Duplicates if
    /// none.
    pub fn set_duplicates_count(&self, count: usize) {
        self.duplicates.row.set_visible(count > 0);
        self.duplicates.count.set_label(&thousands(count));
    }

    /// Shows how many items are hidden, or hides Hidden if none.
    pub fn set_hidden_count(&self, count: usize) {
        self.hidden.row.set_visible(count > 0);
        self.hidden.count.set_label(&thousands(count));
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
            let device = sidebar
                .devices
                .borrow()
                .iter()
                .find(|(_, device_row, _)| device_row == row)
                .map(|(id, _, _)| *id);
            let tag = sidebar
                .tags
                .borrow()
                .iter()
                .find(|(_, tag_row)| tag_row == row)
                .map(|(id, _)| *id);
            let destination = if *row == sidebar.photos.row {
                Destination::Photos
            } else if *row == sidebar.events.row {
                Destination::Events
            } else if *row == sidebar.favourites.row {
                Destination::Favourites
            } else if *row == sidebar.videos.row {
                Destination::Videos
            } else if *row == sidebar.on_this_day.row {
                Destination::OnThisDay
            } else if *row == sidebar.recently_imported.row {
                Destination::RecentlyImported
            } else if *row == sidebar.folder_import.row {
                Destination::FolderImport
            } else if *row == sidebar.no_date.row {
                Destination::NoDate
            } else if *row == sidebar.heavy_pictures.row {
                Destination::HeavyPictures
            } else if *row == sidebar.heavy_videos.row {
                Destination::HeavyVideos
            } else if *row == sidebar.missing.row {
                Destination::Missing
            } else if *row == sidebar.duplicates.row {
                Destination::Duplicates
            } else if *row == sidebar.hidden.row {
                Destination::Hidden
            } else if *row == sidebar.trash.row {
                Destination::Trash
            } else if let Some(album) = album {
                Destination::Album(album)
            } else if *row == sidebar.new_album.row {
                Destination::NewAlbum
            } else if let Some(tag) = tag {
                Destination::Tag(tag)
            } else if *row == sidebar.people.row {
                Destination::People
            } else if let Some(device) = device {
                Destination::Device(device)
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
            Some(Destination::Events) => Some(self.events.row.clone()),
            Some(Destination::Favourites) => Some(self.favourites.row.clone()),
            Some(Destination::Videos) => Some(self.videos.row.clone()),
            Some(Destination::OnThisDay) => Some(self.on_this_day.row.clone()),
            Some(Destination::RecentlyImported) => Some(self.recently_imported.row.clone()),
            Some(Destination::FolderImport) => self
                .folder_import
                .row
                .get_visible()
                .then(|| self.folder_import.row.clone()),
            Some(Destination::NoDate) => Some(self.no_date.row.clone()),
            Some(Destination::HeavyPictures) => Some(self.heavy_pictures.row.clone()),
            Some(Destination::HeavyVideos) => Some(self.heavy_videos.row.clone()),
            Some(Destination::Missing) => Some(self.missing.row.clone()),
            Some(Destination::Duplicates) => Some(self.duplicates.row.clone()),
            Some(Destination::Hidden) => Some(self.hidden.row.clone()),
            Some(Destination::Trash) => Some(self.trash.row.clone()),
            Some(Destination::Album(album)) => self.album_row(album),
            Some(Destination::Tag(tag)) => self.tag_row(tag),
            Some(Destination::People) => Some(self.people.row.clone()),
            Some(Destination::Device(device)) => self
                .devices
                .borrow()
                .iter()
                .find(|(id, _, _)| *id == device)
                .map(|(_, row, _)| row.clone()),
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
    use std::cell::Cell;

    use super::*;

    /// The names of the shown rows that lead somewhere, under "Devices".
    fn device_rows(sidebar: &Sidebar) -> Vec<String> {
        let mut names = Vec::new();
        let mut child = sidebar.list.first_child();
        let mut in_devices = false;
        while let Some(widget) = child {
            child = widget.next_sibling();
            let Ok(row) = widget.downcast::<gtk::ListBoxRow>() else {
                continue;
            };
            let labels: Vec<String> = {
                let mut labels = Vec::new();
                let mut stack = vec![row.clone().upcast::<gtk::Widget>()];
                while let Some(widget) = stack.pop() {
                    if let Ok(label) = widget.clone().downcast::<gtk::Label>() {
                        labels.push(label.label().to_string());
                    }
                    let mut inner = widget.first_child();
                    while let Some(current) = inner {
                        inner = current.next_sibling();
                        stack.push(current);
                    }
                }
                labels
            };
            if !row.is_activatable() {
                in_devices = labels.iter().any(|label| label == "Devices");
                continue;
            }
            if in_devices && row.is_visible() {
                let name = labels.into_iter().find(|label| !label.is_empty());
                names.push(format!(
                    "{}{}",
                    name.unwrap_or_default(),
                    if row.is_sensitive() { "" } else { " (off)" }
                ));
            }
        }
        names
    }

    fn device(id: u64, name: &str, kind: DeviceKind) -> Device {
        Device {
            id: DeviceId(id),
            name: name.to_owned(),
            kind,
        }
    }

    #[gtk::test]
    fn people_sits_between_the_devices_and_the_albums_and_tags_close_the_list() {
        let sidebar = Sidebar::new(0);
        sidebar.set_people(Some(2));
        sidebar.set_tags(&[Tag {
            id: TagId(1),
            parent: None,
            name: "Holidays".to_owned(),
            count: 3,
        }]);
        let tag = sidebar.tag_row(TagId(1)).expect("the tag is listed");
        assert!(sidebar.no_device.row.index() < sidebar.people.row.index());
        assert!(sidebar.people.row.index() < sidebar.new_album.row.index());
        assert!(sidebar.new_album.row.index() < tag.index());
        assert_eq!(sidebar.list.last_child(), Some(tag.upcast()));
    }

    #[gtk::test]
    fn devices_come_and_go_as_rows_that_open_them() {
        let sidebar = Rc::new(Sidebar::new(0));
        assert_eq!(device_rows(&sidebar), ["No device connected (off)"]);
        let activated = Rc::new(Cell::new(None));
        sidebar.connect_activated({
            let activated = Rc::clone(&activated);
            move |destination| activated.set(Some(destination))
        });

        sidebar.set_devices(&[
            device(1, "Pixel 9 Pro", DeviceKind::Phone),
            device(2, "EOS_DIGITAL", DeviceKind::Drive),
        ]);
        assert_eq!(device_rows(&sidebar), ["Pixel 9 Pro", "EOS_DIGITAL"]);
        let card = sidebar.devices.borrow()[1].1.clone();
        sidebar.list.emit_by_name::<()>("row-activated", &[&card]);
        assert_eq!(activated.get(), Some(Destination::Device(DeviceId(2))));
        sidebar.select(Some(Destination::Device(DeviceId(2))));
        assert_eq!(sidebar.list.selected_row(), Some(card.clone()));

        // Each row ejects its device, without opening it; the one imported
        // from shows its badge.
        let ejected = Rc::new(Cell::new(None));
        sidebar.connect_eject({
            let ejected = Rc::clone(&ejected);
            move |device| ejected.set(Some(device))
        });
        activated.set(None);
        let eject = |row: &gtk::ListBoxRow| {
            let mut child = row.first_child();
            let mut buttons = Vec::new();
            while let Some(widget) = child {
                child = widget.first_child().or_else(|| widget.next_sibling());
                if let Ok(button) = widget.clone().downcast::<gtk::Button>() {
                    buttons.push(button);
                }
            }
            buttons.pop().expect("the eject button")
        };
        let eject_card = eject(&card);
        assert_eq!(
            eject_card.tooltip_text().as_deref(),
            Some("Eject EOS_DIGITAL")
        );
        eject_card.emit_clicked();
        assert_eq!(ejected.get(), Some(DeviceId(2)));
        assert_eq!(activated.get(), None);
        let badges = || -> Vec<bool> {
            sidebar
                .devices
                .borrow()
                .iter()
                .map(|(_, _, badge)| badge.is_visible())
                .collect()
        };
        assert_eq!(badges(), [false, false]);
        sidebar.set_importing(Some(DeviceId(1)));
        assert_eq!(badges(), [true, false]);
        sidebar.set_importing(None);
        assert_eq!(badges(), [false, false]);

        // The phone is unplugged: its row goes, the card's stays.
        sidebar.set_devices(&[device(2, "EOS_DIGITAL", DeviceKind::Drive)]);
        assert_eq!(device_rows(&sidebar), ["EOS_DIGITAL"]);
        sidebar.set_devices(&[]);
        assert_eq!(device_rows(&sidebar), ["No device connected (off)"]);
        sidebar.select(Some(Destination::Device(DeviceId(2))));
        assert_eq!(sidebar.list.selected_row(), None);
    }

    #[gtk::test]
    fn on_this_day_shows_only_with_items_and_opens_them() {
        let sidebar = Rc::new(Sidebar::new(0));
        let row = sidebar.on_this_day.row.clone();
        assert!(!row.is_visible());
        let activated = Rc::new(Cell::new(None));
        sidebar.connect_activated({
            let activated = Rc::clone(&activated);
            move |destination| activated.set(Some(destination))
        });

        sidebar.set_on_this_day_count(1_204);
        assert!(row.is_visible());
        assert_eq!(sidebar.on_this_day.count.label(), "1,204");
        sidebar.list.emit_by_name::<()>("row-activated", &[&row]);
        assert_eq!(activated.get(), Some(Destination::OnThisDay));
        sidebar.select(Some(Destination::OnThisDay));
        assert_eq!(sidebar.list.selected_row(), Some(row.clone()));

        sidebar.set_on_this_day_count(0);
        assert!(!row.is_visible());
    }

    #[test]
    fn counts_group_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(49_718), "49,718");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
